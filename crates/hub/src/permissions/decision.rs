use super::WritePolicy;
use super::policy::is_edit_tool;
use super::rules::{
    agy_native, check_rule_opts, is_dangerous, literal_compound, rules_of, shell_inner,
    to_agy_rule, wildcard_covers_risky,
};
#[cfg(test)]
use super::tests;
use super::{
    EVENT_COMMAND_CHARS, PERMISSION_SETTLE_SECS, PromptOutcome, REQUEST_TTL_SECS,
    RoomPermissionMode, notify_decision, one_line, rules_text,
};
use crate::agents::Provider;
use crate::hub::{Hub, insert_event};
use anyhow::{Context, Result, anyhow, bail};
use rusqlite::{Connection, OptionalExtension, params};

/// The user's answer to a permission request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    Once,
    Always,
    AlwaysRole,
    Deny,
}

impl Decision {
    fn parse(s: &str) -> Result<Self> {
        match s {
            "once" => Ok(Self::Once),
            "always" => Ok(Self::Always),
            "always_role" => Ok(Self::AlwaysRole),
            "deny" => Ok(Self::Deny),
            _ => bail!("Decision must be once, always, always_role, or deny"),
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
    role_id: Option<i64>,
    role: Option<String>,
    wake_after: Option<i64>,
    provider_approval: bool,
    tool_name: String,
    permission_mode: Option<RoomPermissionMode>,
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
    if !hub.prompt_waits.has_live_waiter(id)
        || !matches!(decision, Decision::Once | Decision::Deny)
        || rule.is_some_and(|r| !r.trim().is_empty())
    {
        bail!("Provider approvals only apply to the pending action in its current turn");
    }
    // Keep the edit body on the permission card and out of room messages.
    let action = if is_edit_tool(&request.tool_name) {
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
        if let WritePolicy::StrixOnly { reason } =
            hub.write_policy(conn, request.room_id, request.member_id)?
        {
            bail!("{reason}");
        }
        (
            RequestStatus::ApprovedOnce,
            PromptOutcome::Allow,
            format!("Allowed once `{action}` during the active turn."),
        )
    };
    conn.execute(
        "UPDATE permission_requests SET status=?2, decided_note=?3, decided_at=unixepoch(),
            delivery=CASE WHEN provider='codex' AND ?2='approved_once' THEN 'sending' END WHERE id=?1",
        params![id, status.as_str(), note],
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

impl Hub {
    /// The user decides a request: `once`, `always`, `always_role` or `deny`.
    ///
    /// `always_role` is similar to `always` but the rule applies only to agents holding the roles of
    /// The authorization agent (only Claude: Antigravity writes the rules into the file that the machine uses).
    /// `rule` is the default rule of thumb; users can fix but not expand
    /// Dangerous orders are not always, and with Antigravity only `deny`.
    /// Decide, wake up the right agent.
    pub fn decide_permission(
        &self,
        id: i64,
        decision: &str,
        rule: Option<&str>,
        note: Option<&str>,
    ) -> Result<()> {
        let decision = Decision::parse(decision)?;
        let for_role = decision == Decision::AlwaysRole;
        let always = decision == Decision::Always || for_role;
        let note = note.map(str::trim).filter(|n| !n.is_empty());
        // Claude Code is waiting for a mid-range answer (`ask_permission_in_turn`): pay straight for
        // that turn, not wake up the agent calling the new turn.
        // Just look at the waiter to select the branch; take it (`claim`) after commit,
        // so commit the error and the waiter remains and the card remains open.
        let mut answer: Option<InTurnAnswer> = None;
        let member = {
            let conn = self.conn();
            let tx = conn.unchecked_transaction()?;
            let r = tx
                .query_row(
                    "SELECT pr.room_id, pr.member_id, pr.provider, pr.command, pr.rule, pr.dangerous, pr.status,
                            pr.created_at < unixepoch() - ?2, rm.project_id, m.role_id, ro.name, m.wake_after,
                            json_extract(pr.input_json, '$.provider_approval') IS 1,
                            pr.tool_name, rm.permission_mode, pr.task_id
                     FROM permission_requests pr JOIN rooms rm ON rm.id = pr.room_id
                     JOIN members m ON m.id = pr.member_id LEFT JOIN roles ro ON ro.id = m.role_id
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
                            role_id: r.get(9)?,
                            role: r.get(10)?,
                            wake_after: r.get(11)?,
                            provider_approval: r.get(12)?,
                            tool_name: r.get(13)?,
                            permission_mode: r.get(14)?,
                            task_id: r.get(15)?,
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
            if r.stale {
                tx.execute(
                    "UPDATE permission_requests SET status='expired', decided_at=unixepoch() WHERE id=?1",
                    [id],
                )?;
                tx.commit()?;
                bail!(
                    "Permission request #{id} expired after 24 hours. Ask the agent to request permission again"
                );
            }
            // The waiters can only register when they keep the connection (we're keeping it), so
            // seeing as what's left can only disappear (slip end), no new ones entering.
            let waiting = self.prompt_waits.has_live_waiter(id);
            if decision != Decision::Deny
                && !waiting
                && !r.provider_approval
                && r.provider == Provider::Claude.app()
                && r.permission_mode == Some(RoomPermissionMode::Manual)
                && is_edit_tool(&r.tool_name)
            {
                tx.execute(
                    "UPDATE permission_requests SET status='expired', decided_at=unixepoch() WHERE id=?1",
                    [id],
                )?;
                tx.commit()?;
                bail!(
                    "Claude Code Manual edit approvals require a fresh request from an active turn"
                );
            }
            if r.provider_approval {
                answer = Some(decide_provider_action(
                    self, &tx, id, &r, decision, rule, note,
                )?);
            } else if decision == Decision::Deny {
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
                    body.push_str(" Stop this operation. Do not retry or request another approval. Report the outcome.");
                }
                if waiting {
                    let reason = match note {
                        Some(n) => format!("User denied permission: {n}"),
                        None => "The user denied this permission.".into(),
                    };
                    answer = Some(InTurnAnswer {
                        outcome: PromptOutcome::Deny(reason),
                        mark_answered: false,
                        event: body.clone(),
                        fallback: InTurnFallback::Notify {
                            body,
                            reset_once: false,
                        },
                    });
                } else {
                    notify_decision(&tx, id, r.room_id, r.member_id, &body)?;
                }
            } else {
                // Many rules (split-in commands) lie on multiple lines;
                // the user chooses or modifies each one.
                let rules = rules_of(rule.unwrap_or(&r.rule));
                let agy = r.provider == Provider::Antigravity.app();
                // The multi-line command (no matching rules) that Claude Code is waiting for right now
                // in turn: Allow once directly returns "allow" for that correct run, without saving the rule.
                if rules.is_empty()
                    && r.rule.trim().is_empty()
                    && decision == Decision::Once
                    && !agy
                {
                    if r.dangerous {
                        bail!(
                            "No permission rule can match this unsafe command. Run it yourself if necessary"
                        );
                    }
                    const ENDED: &str = "The turn that requested permission has ended. Multiline commands can only be approved while the agent is waiting";
                    if !waiting {
                        bail!(ENDED);
                    }
                    // Write first, pick up the waitress after commit: write the error if the waitress is still, click again.
                    tx.execute(
                        "UPDATE permission_requests SET status='approved_once', decided_note=?2, decided_at=unixepoch() WHERE id=?1",
                        params![id, note],
                    )?;
                    answer = Some(InTurnAnswer {
                        outcome: PromptOutcome::Allow,
                        mark_answered: false,
                        event: format!(
                            "Allowed once `{}` during the active turn.",
                            one_line(&r.command, EVENT_COMMAND_CHARS)
                        ),
                        fallback: InTurnFallback::Expire {
                            error: ENDED.into(),
                        },
                    });
                } else {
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
                    if for_role && agy {
                        bail!(
                            "Antigravity stores rules in a machine-wide configuration and cannot scope rules to a role. Choose Always for the project or Allow once"
                        );
                    }
                    let role_id = if for_role {
                        Some(r.role_id.ok_or_else(|| {
                        anyhow!("The agent has no role assigned. Assign a role before granting Always for a role or choose Always for the project")
                    })?)
                    } else {
                        None
                    };
                    if dangerous && agy {
                        bail!(
                            "Unsafe commands cannot be saved in Antigravity's machine-wide configuration. Choose Deny and run the command yourself if necessary"
                        );
                    }
                    let mut stored: Vec<String> = vec![];
                    for rule in &rules {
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
                    let project = r.project_id.ok_or_else(|| {
                        anyhow!("Select a project folder before saving a permission rule")
                    })?;
                    let once = decision == Decision::Once;
                    let scope = if once { "once" } else { "always" };
                    let role_suffix = match (&r.role, for_role) {
                        (Some(name), true) => format!(" (always allowed for role {name})"),
                        _ => String::new(),
                    };
                    for s in &stored {
                        // There's the same rule for the whole project, or for this role: no more lines.
                        // The rule of thumb doesn't change the whole project.
                        let existing: Option<i64> = if once {
                            None
                        } else {
                            tx.query_row(
                            "SELECT id FROM permission_rules WHERE project_id=?1 AND provider=?2 AND rule=?3 AND scope='always'
                               AND (role_id IS NULL OR role_id = ?4)",
                            params![project, r.provider, s, role_id],
                            |x| x.get(0),
                        )
                        .optional()?
                        };
                        if existing.is_none() {
                            tx.execute(
                            "INSERT INTO permission_rules(project_id, provider, rule, scope, member_id, role_id, created_from_request)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                            params![project, r.provider, s, scope, once.then_some(r.member_id), role_id, id],
                        )?;
                        }
                    }
                    tx.execute(
                    "UPDATE permission_requests SET status=?2, rule=?3, decided_note=?4, decided_at=unixepoch() WHERE id=?1",
                    params![id, if once { RequestStatus::ApprovedOnce } else { RequestStatus::ApprovedAlways }.as_str(), rules.join("\n"), note],
                )?;
                    let retry = if agy {
                        "verify the operation has not already completed before retrying. For GitHub issues, search open and closed issues first. If the outcome is uncertain, stop"
                    } else {
                        "retry the blocked step"
                    };
                    let grant_body = format!(
                        "Granted permission for `{}`{role_suffix}, {retry}. This permission takes effect on a turn that starts after the grant. If you see this during an active turn, call hub_status(done) and stop before retrying. Strix will wake you again.",
                        rules_text(&stored)
                    );
                    let comma = rules.iter().find(|x| x.contains(',')).cloned();
                    if waiting {
                        // The running time is waiting to use the Always power this time; the
                        // Always power the next turn brings as usual, no need to call back.
                        tx.execute(
                        "UPDATE permission_rules SET used=1 WHERE created_from_request=?1 AND scope='once'",
                        [id],
                    )?;
                        let fallback = match comma {
                            // The punctuation rule is only used for pending runs (see `check_rule_opts`).
                            Some(bad) => InTurnFallback::Revert {
                                error: format!(
                                    "Permission rule \"{bad}\" cannot contain commas because the Hub uses commas to separate rules"
                                ),
                            },
                            None => InTurnFallback::Notify {
                                body: grant_body,
                                reset_once: once,
                            },
                        };
                        answer = Some(InTurnAnswer {
                            outcome: PromptOutcome::Allow,
                            mark_answered: !once,
                            event: format!(
                                "Granted permission for `{}`{} during the active turn.",
                                rules_text(&stored),
                                role_suffix
                            ),
                            fallback,
                        });
                    } else {
                        if let Some(bad) = comma {
                            bail!(
                                "Permission rule \"{bad}\" cannot contain commas because the Hub uses commas to separate rules"
                            );
                        }
                        notify_decision(&tx, id, r.room_id, r.member_id, &grant_body)?;
                    }
                }
            }
            // And the other card of this agent is waiting: back the next one a little bit
            // so that the user can approve through the node, and that's when they get the rules.
            let more: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM permission_requests WHERE member_id=?1 AND status='pending'
                   AND created_at >= unixepoch() - ?2)",
                params![r.member_id, REQUEST_TTL_SECS],
                |x| x.get(0),
            )?;
            if more {
                tx.execute(
                    "UPDATE members SET wake_after = max(COALESCE(wake_after, 0), unixepoch() + ?2) WHERE id=?1",
                    params![r.member_id, PERMISSION_SETTLE_SECS],
                )?;
            } else {
                tx.execute(
                    "UPDATE members SET wake_after = NULL WHERE id=?1 AND wake_after <= unixepoch() + ?2",
                    params![r.member_id, PERMISSION_SETTLE_SECS],
                )?;
            }
            tx.commit()?;
            tracing::info!(target: super::LOG_TARGET,
                room = r.room_id,
                member = r.member_id,
                task = r.task_id,
                request_id = id,
                ?decision,
                "Hub recorded permission decision"
            );
            // Committed to pick up the waiters, the mid-way finisher decided
            // to go without the waiters, so the agent wouldn't lose it.
            if let Some(a) = answer {
                #[cfg(test)]
                tests::before_claim();
                let delivered = self.prompt_waits.claim(id).is_some_and(|w| {
                    #[cfg(test)]
                    tests::after_claim();
                    w.send(Some(a.outcome)).is_ok()
                });
                if delivered {
                    if a.mark_answered {
                        self.answered_in_turn
                            .lock()
                            .expect("answered_in_turn")
                            .insert(id);
                    }
                    // Sign in to the room after the decision is sent.
                    if let Err(e) = insert_event(&conn, r.room_id, &a.event) {
                        tracing::warn!(target: super::LOG_TARGET,
                            "Could not post the decision for permission request #{id}: {e}"
                        );
                    }
                    return Ok(());
                }
                a.fallback.apply(&conn, id, &r)?;
            }
            r.member_id
        };
        self.wake(&[member]);
        Ok(())
    }
}
