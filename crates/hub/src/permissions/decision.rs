use super::WritePolicy;
use super::policy::is_edit_tool;
use super::rules::{
    agy_native, check_rule_opts, is_dangerous, literal_compound, rules_of, shell_inner,
    to_agy_rule, wildcard_covers_risky,
};
#[cfg(test)]
use super::tests;
use super::{DenialSource, is_hub_data_action, log_denial};
use super::{
    EVENT_COMMAND_CHARS, PERMISSION_SETTLE_SECS, PromptOutcome, REQUEST_TTL_SECS, notify_decision,
    one_line, rules_text,
};
use crate::agents::Provider;
use crate::hub::{Hub, insert_event};
use crate::skills::SKILL_SCRIPT_TOOL;
use anyhow::{Context, Result, anyhow, bail};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

/// The user's answer to a permission request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    Once,
    Always,
    Deny,
}

impl Decision {
    fn parse(s: &str) -> Result<Self> {
        match s {
            "once" => Ok(Self::Once),
            "always" => Ok(Self::Always),
            "deny" => Ok(Self::Deny),
            _ => bail!("Decision must be once, always, or deny"),
        }
    }
}

/// Stored status of a permission request (`permission_requests.status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RequestStatus {
    Pending,
    ApprovedOnce,
    ApprovedAlways,
    Denied,
    Expired,
}

impl RequestStatus {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::ApprovedOnce => "approved_once",
            Self::ApprovedAlways => "approved_always",
            Self::Denied => "denied",
            Self::Expired => "expired",
        }
    }

    pub(super) const ALL: [Self; 5] = [
        Self::Pending,
        Self::ApprovedOnce,
        Self::ApprovedAlways,
        Self::Denied,
        Self::Expired,
    ];
}

impl rusqlite::types::FromSql for RequestStatus {
    fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        let value = value.as_str()?;
        Self::ALL
            .into_iter()
            .find(|status| status.as_str() == value)
            .ok_or_else(|| {
                rusqlite::types::FromSqlError::Other(
                    anyhow::anyhow!("Invalid permission request status").into(),
                )
            })
    }
}

/// `decide_permission`'s decision to pay back the pending order.
/// set the turn to wait; if after the commit turn has disappeared run `fallback`.
struct InTurnAnswer {
    outcome: PromptOutcome,
    /// Always return direct: remember not to return calls (`answered_in_turn`).
    mark_answered: bool,
    /// The line in the room, only recording when it's given to the waiting turn: the turn is gone.
    /// The air defense "allowed in turn" for a decision no one could reach.
    event: String,
    fallback: InTurnFallback,
}

enum InTurnFallback {
    /// The decision is still applicable to the next turn: alerting the agent.
    /// `reset_once`: Once marked use, return unused.
    Notify { body: String, reset_once: bool },
    /// Close a decision that could only apply to the waiting turn.
    Expire { error: String },
    /// The rule of thumb is: use only for pending runs.
    /// (`pending` card, original rule, dropping the newly created rule), like when there's no one waiting.
    Revert { error: String },
}

struct RequestRow {
    room_id: i64,
    task_id: Option<i64>,
    member_id: i64,
    provider: String,
    command: String,
    rule: String,
    dangerous: bool,
    status: RequestStatus,
    stale: bool,
    project_id: Option<i64>,
    wake_after: Option<i64>,
    provider_approval: bool,
    tool_name: String,
}

impl RequestRow {
    fn log_denial(&self, id: i64, source: DenialSource) {
        log_denial(
            source,
            &self.tool_name,
            Some(self.member_id),
            Some(self.room_id),
            self.task_id,
            Some(id),
        );
    }
}

/// Whether the user answered request `id` with "always".
pub(crate) fn was_approved_always(conn: &Connection, id: i64) -> Result<bool> {
    let status: RequestStatus = conn.query_row(
        "SELECT status FROM permission_requests WHERE id = ?1",
        [id],
        |row| row.get(0),
    )?;
    Ok(status == RequestStatus::ApprovedAlways)
}

impl Hub {
    /// Whether a waiting `tool` card may be answered with "always". Only a skill script run of a
    /// project, in a mode that honors the trust, may. The card view and the decision share this.
    pub(super) fn offers_script_trust(
        &self,
        tool: &str,
        has_project: bool,
        member_id: i64,
    ) -> bool {
        tool == SKILL_SCRIPT_TOOL && has_project && self.active_permission_mode(member_id).is_some()
    }
}

fn decide_provider_action(
    hub: &Hub,
    conn: &Connection,
    id: i64,
    request: &RequestRow,
    decision: Decision,
    rule: Option<&str>,
    note: Option<&str>,
) -> Result<InTurnAnswer> {
    let answerable = match decision {
        Decision::Once | Decision::Deny => true,
        Decision::Always => hub.offers_script_trust(
            &request.tool_name,
            request.project_id.is_some(),
            request.member_id,
        ),
    };
    if !hub.prompt_waits.has_live_waiter(id)
        || !answerable
        || rule.is_some_and(|r| !r.trim().is_empty())
    {
        bail!("Provider approvals only apply to the pending action in its current turn");
    }
    // Keep edit bodies, skill changes and MCP arguments on the permission card and out of room
    // messages.
    let run_by_hub = is_hub_data_action(&request.tool_name);
    let action = if run_by_hub || is_edit_tool(&request.tool_name) {
        request.command.lines().next().unwrap_or_default()
    } else {
        &request.command
    };
    let action = one_line(action, EVENT_COMMAND_CHARS);
    let (status, outcome, event) = if decision == Decision::Deny {
        let reason = note.map_or_else(
            || "The user denied this permission.".into(),
            |note| format!("User denied permission: {note}"),
        );
        let event = note.map_or_else(
            || format!("User denied permission for `{action}`."),
            |note| format!("User denied permission for `{action}`: {note}"),
        );
        (RequestStatus::Denied, PromptOutcome::Deny(reason), event)
    } else {
        if request.dangerous {
            bail!("Strix cannot approve this unsafe provider action");
        }
        // A turn that cannot write may change a skill, which changes no project file, and may
        // call a tool marked read-only; the gate checks the mark.
        if !run_by_hub
            && let WritePolicy::StrixOnly { reason } = hub.write_policy(conn, request.member_id)?
        {
            bail!("{reason}");
        }
        let (status, event) = if decision == Decision::Always {
            (
                RequestStatus::ApprovedAlways,
                format!("Always allowed `{action}` in this project."),
            )
        } else {
            (
                RequestStatus::ApprovedOnce,
                format!("Allowed once `{action}` during the active turn."),
            )
        };
        (status, PromptOutcome::Allow, event)
    };
    // Codex confirms that it received a decision. The Hub runs an MCP call or a skill change itself.
    conn.execute(
        "UPDATE permission_requests SET status=?2, decided_note=?3, decided_at=unixepoch(),
            delivery=CASE WHEN provider='codex' AND ?2='approved_once' AND NOT ?4 THEN 'sending' END
         WHERE id=?1",
        params![id, status.as_str(), note, run_by_hub],
    )?;
    Ok(InTurnAnswer {
        outcome,
        mark_answered: false,
        event,
        fallback: InTurnFallback::Expire {
            error: "The provider turn ended before receiving the decision. Ask the agent to request the action again.".into(),
        },
    })
}

/// Restore the card and wakeup calendar before approval, while still holding the connection key.
fn restore_pending_decision(conn: &Connection, id: i64, r: &RequestRow) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "DELETE FROM permission_rules WHERE created_from_request=?1",
        [id],
    )?;
    tx.execute(
        "UPDATE permission_requests
         SET status='pending', rule=?2, decided_note=NULL, decided_at=NULL WHERE id=?1",
        params![id, r.rule],
    )?;
    tx.execute(
        "UPDATE members SET wake_after=?2 WHERE id=?1 AND wake_after IS NOT ?2",
        params![r.member_id, r.wake_after],
    )?;
    tx.commit()?;
    Ok(())
}

impl InTurnFallback {
    /// Blame the user if the card is no longer browsed in the chosen way.
    fn apply(self, conn: &Connection, id: i64, r: &RequestRow) -> Result<()> {
        match self {
            Self::Notify { body, reset_once } => {
                let result = (|| -> Result<()> {
                    let tx = conn.unchecked_transaction()?;
                    if reset_once {
                        tx.execute(
                            "UPDATE permission_rules SET used=0 WHERE created_from_request=?1 AND scope='once'",
                            [id],
                        )?;
                    }
                    notify_decision(&tx, id, r.room_id, r.member_id, &body)?;
                    // This wake did not exist when `decide_permission` reset the attempt count.
                    crate::tasks::retry::clear_unread(&tx, &[r.member_id])?;
                    tx.commit()?;
                    Ok(())
                })();
                if let Err(e) = result {
                    restore_pending_decision(conn, id, r).with_context(|| {
                        format!("Could not restore permission request #{id} after notifying the agent failed: {e:#}")
                    })?;
                    return Err(e);
                }
                Ok(())
            }
            Self::Expire { error } => {
                if let Err(e) = conn.execute(
                    "UPDATE permission_requests SET status='expired', delivery=NULL, decided_at=unixepoch() WHERE id=?1",
                    [id],
                ) {
                    restore_pending_decision(conn, id, r).with_context(|| {
                        format!("Could not restore permission request #{id} after closing the card failed: {e}")
                    })?;
                    return Err(e.into());
                }
                r.log_denial(id, DenialSource::Expired);
                if let Err(e) = insert_event(
                    conn,
                    r.room_id,
                    &format!("Permission request #{id} expired. {error}"),
                ) {
                    tracing::warn!(target: super::LOG_TARGET,
                        "Could not post the expiration notice for permission request #{id}: {e}"
                    );
                }
                bail!("{error}");
            }
            Self::Revert { error } => {
                restore_pending_decision(conn, id, r)?;
                bail!("{error}");
            }
        }
    }
}

fn load_pending(tx: &Transaction<'_>, id: i64) -> Result<RequestRow> {
    let r = tx
        .query_row(
            "SELECT pr.room_id, pr.member_id, pr.provider, pr.command, pr.rule, pr.dangerous, pr.status,
                    pr.created_at < unixepoch() - ?2, rm.project_id, m.wake_after,
                    json_extract(pr.input_json, '$.provider_approval') IS 1,
                    pr.tool_name, pr.task_id
             FROM permission_requests pr JOIN rooms rm ON rm.id = pr.room_id
             JOIN members m ON m.id = pr.member_id
             WHERE pr.id = ?1",
            params![id, REQUEST_TTL_SECS],
            |r| {
                Ok(RequestRow {
                    room_id: r.get(0)?,
                    member_id: r.get(1)?,
                    provider: r.get(2)?,
                    command: r.get(3)?,
                    rule: r.get(4)?,
                    dangerous: r.get::<_, i64>(5)? != 0,
                    status: r.get(6)?,
                    stale: r.get::<_, i64>(7)? != 0,
                    project_id: r.get(8)?,
                    wake_after: r.get(9)?,
                    provider_approval: r.get(10)?,
                    tool_name: r.get(11)?,
                    task_id: r.get(12)?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| anyhow!("Permission request #{id} does not exist"))?;
    if r.status != RequestStatus::Pending {
        bail!(
            "Permission request #{id} has already been decided ({})",
            r.status.as_str()
        );
    }

    Ok(r)
}

enum Availability {
    Active { waiting: bool },
    Expired(String),
}

// The connection lock prevents new waiters from registering until after the
// decision. Existing waiters may disconnect before delivery.
fn availability(hub: &Hub, id: i64, r: &RequestRow) -> Availability {
    if r.stale {
        return Availability::Expired(format!(
            "Permission request #{id} expired after 24 hours. Ask the agent to request permission again"
        ));
    }
    let waiting = hub.prompt_waits.has_live_waiter(id);
    Availability::Active { waiting }
}

fn deny(
    tx: &Transaction<'_>,
    id: i64,
    r: &RequestRow,
    note: Option<&str>,
    waiting: bool,
) -> Result<Option<InTurnAnswer>> {
    tx.execute(
        "UPDATE permission_requests SET status='denied', decided_note=?2, decided_at=unixepoch() WHERE id=?1",
        params![id, note],
    )?;
    let what = if r.rule.is_empty() {
        one_line(&r.command, EVENT_COMMAND_CHARS)
    } else {
        rules_text(&rules_of(&r.rule))
    };
    let mut body = match note {
        Some(n) => format!("User denied permission for `{what}`: {n}"),
        None => format!("User denied permission for `{what}`."),
    };
    if r.provider == Provider::Antigravity.app() {
        body.push_str(
            " Stop this operation. Do not retry or request another approval. Report the outcome.",
        );
    }
    if waiting {
        let reason = match note {
            Some(n) => format!("User denied permission: {n}"),
            None => "The user denied this permission.".into(),
        };
        return Ok(Some(InTurnAnswer {
            outcome: PromptOutcome::Deny(reason),
            mark_answered: false,
            event: body.clone(),
            fallback: InTurnFallback::Notify {
                body,
                reset_once: false,
            },
        }));
    }
    notify_decision(tx, id, r.room_id, r.member_id, &body)?;
    Ok(None)
}

// A multiline command without a matching rule can only be approved by
// delivering the decision directly to the active turn.
fn allow_once_without_rule(
    tx: &Transaction<'_>,
    id: i64,
    r: &RequestRow,
    note: Option<&str>,
    waiting: bool,
) -> Result<InTurnAnswer> {
    if r.dangerous {
        bail!("No permission rule can match this unsafe command. Run it yourself if necessary");
    }
    const ENDED: &str = "The turn that requested permission has ended. Multiline commands can only be approved while the agent is waiting";
    if !waiting {
        bail!(ENDED);
    }
    tx.execute(
        "UPDATE permission_requests SET status='approved_once', decided_note=?2, decided_at=unixepoch() WHERE id=?1",
        params![id, note],
    )?;
    Ok(InTurnAnswer {
        outcome: PromptOutcome::Allow,
        mark_answered: false,
        event: format!(
            "Allowed once `{}` during the active turn.",
            one_line(&r.command, EVENT_COMMAND_CHARS)
        ),
        fallback: InTurnFallback::Expire {
            error: ENDED.into(),
        },
    })
}

struct Grant {
    // Keep selected rules on the request and provider-specific rules on the project.
    rules: Vec<String>,
    stored: Vec<String>,
    once: bool,
}

impl Grant {
    fn prepare(
        r: &RequestRow,
        decision: Decision,
        rules: Vec<String>,
        waiting: bool,
    ) -> Result<Self> {
        let always = decision == Decision::Always;
        let agy = r.provider == Provider::Antigravity.app();
        if rules.is_empty() {
            bail!("Select a permission rule");
        }
        let once = decision == Decision::Once;
        let in_turn_once = once && !agy && waiting;
        let mut dangerous = r.dangerous;
        for rule in &rules {
            check_rule_opts(rule, in_turn_once)?;
            if let Some(inner) = shell_inner(rule).or_else(|| agy_native(rule))
                && is_dangerous("Bash", inner)
            {
                dangerous = true;
            }
        }
        if dangerous && always {
            bail!("Unsafe commands can only be approved with Allow once");
        }
        if always {
            if let Some(rule) = rules.iter().find(|x| wildcard_covers_risky(x)) {
                bail!(
                    "Permission rule \"{rule}\" uses a wildcard (`*` or `:*`) on a command with unsafe variants. Use Allow once. Always requires the exact command without `*`"
                );
            }
            if let Some(rule) = rules.iter().find(|x| literal_compound(x)) {
                bail!(
                    "Permission rule \"{rule}\" matches an inseparable compound command, such as a loop or command substitution. Use Allow once"
                );
            }
        }
        if dangerous && agy {
            bail!(
                "Unsafe commands cannot be saved in Antigravity's machine-wide configuration. Choose Deny and run the command yourself if necessary"
            );
        }
        let stored = Self::provider_rules(&rules, agy)?;
        // The stored Antigravity rule names only the command, so it can be broader than the
        // selected rule: `git status` becomes `command(git)`.
        if always && let Some(rule) = stored.iter().find(|x| wildcard_covers_risky(x)) {
            bail!(
                "Antigravity would save \"{rule}\", which also allows unsafe variants of this command. Use Allow once"
            );
        }
        Ok(Self {
            rules,
            stored,
            once,
        })
    }

    fn provider_rules(rules: &[String], agy: bool) -> Result<Vec<String>> {
        let mut stored: Vec<String> = vec![];
        for rule in rules {
            let s = if agy {
                match agy_native(rule) {
                    Some(name) => format!("command({name})"),
                    None => to_agy_rule(rule).ok_or_else(|| {
                        anyhow!("Antigravity does not support the rule \"{rule}\". Deselect the rule or choose Deny")
                    })?,
                }
            } else {
                rule.clone()
            };
            if !stored.contains(&s) {
                stored.push(s);
            }
        }

        Ok(stored)
    }

    fn save(
        &self,
        tx: &Transaction<'_>,
        id: i64,
        r: &RequestRow,
        note: Option<&str>,
    ) -> Result<()> {
        let project = r
            .project_id
            .ok_or_else(|| anyhow!("Select a project folder before saving a permission rule"))?;

        let once = self.once;
        let scope = if once { "once" } else { "always" };
        for s in &self.stored {
            let existing: Option<i64> = if once {
                None
            } else {
                tx.query_row(
                    "SELECT id FROM permission_rules WHERE project_id=?1 AND provider=?2 AND rule=?3 AND scope='always'",
                    params![project, r.provider, s],
                    |x| x.get(0),
                )
                .optional()?
            };
            if existing.is_none() {
                tx.execute(
                    "INSERT INTO permission_rules(project_id, provider, rule, scope, member_id, created_from_request)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![project, r.provider, s, scope, once.then_some(r.member_id), id],
                )?;
            }
        }

        let status = if once {
            RequestStatus::ApprovedOnce
        } else {
            RequestStatus::ApprovedAlways
        };
        tx.execute(
            "UPDATE permission_requests SET status=?2, rule=?3, decided_note=?4, decided_at=unixepoch() WHERE id=?1",
            params![id, status.as_str(), self.rules.join("\n"), note],
        )?;
        Ok(())
    }

    fn notify(
        &self,
        tx: &Transaction<'_>,
        id: i64,
        r: &RequestRow,
        waiting: bool,
    ) -> Result<Option<InTurnAnswer>> {
        let retry = if r.provider == Provider::Antigravity.app() {
            "verify the operation has not already completed before retrying. For GitHub issues, search open and closed issues first. If the outcome is uncertain, stop"
        } else {
            "retry the blocked step"
        };
        let grant_body = format!(
            "Granted permission for `{}`, {retry}. This permission takes effect on a turn that starts after the grant. If you see this during an active turn, call hub_status(done) and stop before retrying. Strix will wake you again.",
            rules_text(&self.stored)
        );
        let comma = self.rules.iter().find(|x| x.contains(',')).cloned();
        if waiting {
            // The pending turn consumes any single-use grant. Restore it if delivery fails.
            tx.execute(
                "UPDATE permission_rules SET used=1 WHERE created_from_request=?1 AND scope='once'",
                [id],
            )?;
            let fallback = match comma {
                // Commas are valid only for the waiting turn (see `check_rule_opts`).
                Some(bad) => InTurnFallback::Revert {
                    error: format!(
                        "Permission rule \"{bad}\" cannot contain commas because the Hub uses commas to separate rules"
                    ),
                },
                None => InTurnFallback::Notify {
                    body: grant_body,
                    reset_once: self.once,
                },
            };
            return Ok(Some(InTurnAnswer {
                outcome: PromptOutcome::Allow,
                mark_answered: !self.once,
                event: format!(
                    "Granted permission for `{}` during the active turn.",
                    rules_text(&self.stored)
                ),
                fallback,
            }));
        }
        if let Some(bad) = comma {
            bail!(
                "Permission rule \"{bad}\" cannot contain commas because the Hub uses commas to separate rules"
            );
        }
        notify_decision(tx, id, r.room_id, r.member_id, &grant_body)?;

        Ok(None)
    }
}

fn approve(
    tx: &Transaction<'_>,
    id: i64,
    r: &RequestRow,
    decision: Decision,
    rule: Option<&str>,
    note: Option<&str>,
    waiting: bool,
) -> Result<Option<InTurnAnswer>> {
    let rules = rules_of(rule.unwrap_or(&r.rule));
    if rules.is_empty()
        && r.rule.trim().is_empty()
        && decision == Decision::Once
        && r.provider != Provider::Antigravity.app()
    {
        return allow_once_without_rule(tx, id, r, note, waiting).map(Some);
    }
    let grant = Grant::prepare(r, decision, rules, waiting)?;
    grant.save(tx, id, r, note)?;
    grant.notify(tx, id, r, waiting)
}

fn schedule_wake(tx: &Transaction<'_>, member_id: i64) -> Result<()> {
    let more: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM permission_requests WHERE member_id=?1 AND status='pending'
           AND created_at >= unixepoch() - ?2)",
        params![member_id, REQUEST_TTL_SECS],
        |x| x.get(0),
    )?;
    if more {
        tx.execute(
            "UPDATE members SET wake_after = max(COALESCE(wake_after, 0), unixepoch() + ?2) WHERE id=?1",
            params![member_id, PERMISSION_SETTLE_SECS],
        )?;
    } else {
        tx.execute(
            "UPDATE members SET wake_after = NULL WHERE id=?1 AND wake_after <= unixepoch() + ?2",
            params![member_id, PERMISSION_SETTLE_SECS],
        )?;
    }

    Ok(())
}

enum Delivery {
    Answered,
    Wake,
}

impl InTurnAnswer {
    fn deliver(self, hub: &Hub, conn: &Connection, id: i64, r: &RequestRow) -> Result<Delivery> {
        #[cfg(test)]
        tests::before_claim();
        let delivered = hub.prompt_waits.claim(id).is_some_and(|w| {
            #[cfg(test)]
            tests::after_claim();
            w.send(Some(self.outcome)).is_ok()
        });
        if delivered {
            if self.mark_answered {
                crate::lock_or_recover(&hub.answered_in_turn, "answered_in_turn").insert(id);
            }
            // Post the room event only after the waiter receives the decision.
            if let Err(e) = insert_event(conn, r.room_id, &self.event) {
                tracing::warn!(target: super::LOG_TARGET,
                    "Could not post the decision for permission request #{id}: {e}"
                );
            }
            return Ok(Delivery::Answered);
        }
        self.fallback.apply(conn, id, r)?;

        Ok(Delivery::Wake)
    }
}

impl Hub {
    /// Record a permission decision and deliver it to the active turn or wake the member.
    /// Returns an error for invalid decisions, expired requests or failed persistence or delivery.
    pub(crate) fn decide_permission(
        &self,
        id: i64,
        decision: &str,
        rule: Option<&str>,
        note: Option<&str>,
    ) -> Result<()> {
        let decision = Decision::parse(decision)?;
        let note = note.map(str::trim).filter(|n| !n.is_empty());
        let member = {
            let conn = self.conn();
            let tx = conn.unchecked_transaction()?;

            let r = load_pending(&tx, id)?;
            let waiting = match availability(self, id, &r) {
                Availability::Active { waiting } => waiting,
                Availability::Expired(message) => {
                    tx.commit()?;
                    let woken = self.expire_overdue_in(&conn, Some(r.room_id))?;
                    drop(conn);
                    self.wake(&woken);
                    bail!(message);
                }
            };
            let answer = if r.provider_approval {
                Some(decide_provider_action(
                    self, &tx, id, &r, decision, rule, note,
                )?)
            } else {
                match decision {
                    Decision::Deny => deny(&tx, id, &r, note, waiting)?,
                    Decision::Once | Decision::Always => {
                        approve(&tx, id, &r, decision, rule, note, waiting)?
                    }
                }
            };
            schedule_wake(&tx, r.member_id)?;
            crate::tasks::retry::clear_unread(&tx, &[r.member_id])?;
            tx.commit()?;
            tracing::info!(target: super::LOG_TARGET,
                room = r.room_id,
                member = r.member_id,
                task = r.task_id,
                request_id = id,
                ?decision,
                "Hub recorded permission decision"
            );

            // Claim only after commit, while holding conn. A failed commit must
            // leave the waiter registered so the user can retry the decision.
            let delivery = answer
                .map(|answer| answer.deliver(self, &conn, id, &r))
                .transpose()?;
            // Failed delivery may restore the card or expire it instead.
            if decision == Decision::Deny {
                r.log_denial(id, DenialSource::User);
            }
            if matches!(delivery, Some(Delivery::Answered)) {
                return Ok(());
            }
            r.member_id
        };
        self.wake_for_user(&[member]);
        Ok(())
    }
}
