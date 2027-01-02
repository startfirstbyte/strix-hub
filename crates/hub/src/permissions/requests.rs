use super::grants::always_rules;
use super::policy::{WritePolicy, edit_path, in_strix_dir, is_edit_tool, member_folder};
use super::rules::{
    command_of, is_dangerous, literal_compound, rule_covered, rules_of, suggest_rules, to_agy_rule,
    wildcard_covers_risky,
};
use super::{
    Denial, EVENT_COMMAND_CHARS, MAX_COMMAND_CHARS, MAX_INPUT_JSON_BYTES, MAX_LISTED,
    PermissionRequestView, REQUEST_TTL_SECS, RoomPermissionMode, RuleOption, one_line, provider_of,
    recorded_input,
};
use crate::agents::Provider;
use crate::hub::{Hub, insert_event, member_by_id, next_id, room_id};
use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, named_params, params};
use serde_json::{Value, json};

/// A member that handed on the Master role cannot act on an answer to a request of its Master
/// work, so those end. A request of its task stays with the task.
pub(crate) fn expire_room_permissions(conn: &Connection, member: i64) -> Result<()> {
    super::denial::expire_requests(
        conn,
        "UPDATE permission_requests SET status = 'expired', decided_at = unixepoch()
         WHERE member_id = ?1 AND task_id IS NULL AND status = 'pending'",
        params![member],
    )?;
    Ok(())
}

/// Only a pending request from this task can delay its automatic completion.
pub(crate) fn expire_task_permissions(conn: &Connection, task: i64, member: i64) -> Result<()> {
    super::denial::expire_requests(
        conn,
        "UPDATE permission_requests SET status = 'expired', decided_at = unixepoch()
         WHERE task_id = ?1 AND member_id = ?2 AND status = 'pending'",
        params![task, member],
    )?;
    Ok(())
}

pub(crate) fn has_pending_for_task(conn: &Connection, task_id: i64) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM permission_requests
            WHERE task_id = ?1 AND status = 'pending' AND created_at >= unixepoch() - ?2
         )",
        params![task_id, REQUEST_TTL_SECS],
        |r| r.get(0),
    )?)
}

/// Whether the member ended a turn to wait for the user's decision, which wakes it again. An
/// approval inside a turn does not count, because it ends with the turn.
pub(crate) fn awaits_decision(conn: &Connection, member_id: i64) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM permission_requests
            WHERE member_id = ?1 AND status = 'pending' AND created_at >= unixepoch() - ?2
              AND json_extract(input_json, '$.provider_approval') IS NOT 1
         )",
        params![member_id, REQUEST_TTL_SECS],
        |r| r.get(0),
    )?)
}

// Shared by the standalone count and the room summary projection.
pub(crate) const PENDING_REQUEST_FILTER: &str =
    "status = 'pending' AND created_at >= unixepoch() - :request_ttl";

/// Number of unexpired permission requests awaiting approval in the room.
pub(crate) fn pending_count(conn: &Connection, room_id: i64) -> Result<i64> {
    let sql = format!(
        "SELECT count(*) FROM permission_requests WHERE room_id = :room_id AND {PENDING_REQUEST_FILTER}"
    );
    Ok(conn.query_row(
        &sql,
        named_params! {":room_id": room_id, ":request_ttl": REQUEST_TTL_SECS},
        |r| r.get(0),
    )?)
}

/// Antigravity is the name of Claude's Bash.
fn normalize_tool(tool: &str, provider: &str) -> String {
    let t = tool.trim();
    let low = t.to_ascii_lowercase();
    let shell = matches!(
        low.as_str(),
        "bash"
            | "shell"
            | "sh"
            | "command"
            | "run_command"
            | "run_shell_command"
            | "terminal"
            | "exec"
    ) || (provider == Provider::Antigravity.app()
        && matches!(low.as_str(), "powershell" | "cmd"));
    if t.is_empty() || shell {
        "Bash".into()
    } else {
        t.to_string()
    }
}

struct RequestCandidate<'a> {
    tool: &'a str,
    command: &'a str,
    rule: &'a str,
    input_json: &'a str,
    dangerous: bool,
}

fn suggested_rule_text(provider: &str, allowed: &[String], tool: &str, input: &Value) -> String {
    let mut rules = suggest_rules(tool, input);
    if rules.len() > 1 {
        let agy = provider == Provider::Antigravity.app();
        let fresh: Vec<String> = rules
            .iter()
            .filter(|r| {
                let have = if agy {
                    to_agy_rule(r)
                } else {
                    Some(r.to_string())
                };
                !have.is_some_and(|h| rule_covered(allowed, &h))
            })
            .cloned()
            .collect();
        // All of the clips are allowed but still blocked: keep enough for the user to see.
        if !fresh.is_empty() {
            rules = fresh;
        }
    }
    rules.join("\n")
}

fn find_or_merge_same_rule(
    tx: &Connection,
    member_id: i64,
    task_id: Option<i64>,
    candidate: &RequestCandidate<'_>,
) -> Result<Option<i64>> {
    if candidate.rule.is_empty() {
        return Ok(None);
    }
    // The other command is that the same rule (`git add a` then
    // `git add -- a` ): one card is enough, approve it and both run together.
    let same_rule: Option<(i64, bool)> = tx
        .query_row(
            "SELECT id, dangerous FROM permission_requests
             WHERE member_id=?1 AND tool_name=?2 AND rule=?3 AND status='pending' AND task_id IS ?5
               AND created_at >= unixepoch() - ?4
             ORDER BY id LIMIT 1",
            params![
                member_id,
                candidate.tool,
                candidate.rule,
                REQUEST_TTL_SECS,
                task_id
            ],
            |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0)),
        )
        .optional()?;
    let Some((id, was_dangerous)) = same_rule else {
        return Ok(None);
    };
    // A hazard command is added to the regular card: the card must carry that command
    // and a red warning, otherwise the user approves Always without knowing which command will run.
    if candidate.dangerous && !was_dangerous {
        tx.execute(
            "UPDATE permission_requests SET dangerous=1, command=?1, input_json=?2
             WHERE id=?3",
            params![candidate.command, candidate.input_json, id],
        )?;
    }
    Ok(Some(id))
}

/// The recording part of `Hub::add_requests`, running on a connection due to the call place holding: `ask_permission_in_turn`
/// keep connected through the waiting list registration step (see `PromptWaits`).
pub(super) fn add_requests_in(
    hub: &Hub,
    conn: &Connection,
    member_id: i64,
    denials: &[Denial],
) -> Result<Vec<(i64, bool)>> {
    if denials.is_empty() {
        return Ok(vec![]);
    }
    let tx = conn.unchecked_transaction()?;
    let m = member_by_id(&tx, member_id)?;
    if crate::hub::is_general(&tx, m.room_id)? {
        for denial in denials {
            hub.log_blocked_action(
                super::DenialSource::NotReviewable,
                &denial.tool_name,
                m.id,
                m.room_id,
            );
        }
        return Ok(vec![]);
    }
    let task_id = hub.exec_task(member_id);
    let provider = provider_of(&m.app).to_string();
    // Always rules of the project: the authorized portion of the order is not recommended.
    let allowed = always_rules(&tx, m.room_id, &provider)?;
    // No project file editing permission: the blocked file editing is not a
    // tag (browser is also useless); the agent has been notified of the reason.
    let strix_only = matches!(
        hub.write_policy(&tx, member_id)?,
        WritePolicy::StrixOnly { .. }
    );
    let folder = member_folder(&tx, member_id)?;
    let mut ids = vec![];
    for d in denials {
        let tool = d.tool_name.trim();
        if tool.is_empty() {
            continue;
        }
        if strix_only
            && is_edit_tool(tool)
            && (hub.active_turn_access(member_id) == Some(crate::agents::TurnAccess::Read)
                || !in_strix_dir(folder.as_deref(), edit_path(&d.input)))
        {
            continue;
        }
        let input = recorded_input(tool, &d.input);
        let command: String = command_of(tool, &input)
            .chars()
            .take(MAX_COMMAND_CHARS)
            .collect();
        let dup: Option<i64> = tx
            .query_row(
                "SELECT id FROM permission_requests
                 WHERE member_id=?1 AND tool_name=?2 AND command=?3 AND status='pending'
                   AND created_at >= unixepoch() - ?4
                 ORDER BY id LIMIT 1",
                params![member_id, tool, command, REQUEST_TTL_SECS],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = dup {
            ids.push((id, false));
            continue;
        }
        let rule = suggested_rule_text(&provider, &allowed, tool, &input);
        let dangerous = is_dangerous(tool, &command);
        let mut input_json = serde_json::to_string(&input)?;
        if input_json.len() > MAX_INPUT_JSON_BYTES {
            input_json = json!({"truncated": true}).to_string();
        }
        let candidate = RequestCandidate {
            tool,
            command: &command,
            rule: &rule,
            input_json: &input_json,
            dangerous,
        };
        if let Some(id) = find_or_merge_same_rule(&tx, member_id, task_id, &candidate)? {
            ids.push((id, false));
            continue;
        }
        tx.execute(
            "INSERT INTO permission_requests(id, room_id, member_id, provider, tool_name, input_json, command, rule, dangerous, task_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![next_id(&tx, "permission_requests")?, m.room_id, member_id, provider, tool, input_json, command, rule, dangerous as i64, task_id],
        )?;
        ids.push((tx.last_insert_rowid(), true));
        insert_event(
            &tx,
            m.room_id,
            &format!(
                "{} requested permission: {}",
                m.label,
                one_line(&command, EVENT_COMMAND_CHARS)
            ),
        )?;
    }
    tx.commit()?;
    Ok(ids)
}

impl Hub {
    /// Request permission for blocking times of an agent.
    /// Each new request has a short line of events.
    /// In the room, no agent wakes up, ID the newly created requests.
    pub(crate) fn add_permission_requests(
        &self,
        member_id: i64,
        denials: &[Denial],
    ) -> Result<Vec<i64>> {
        Ok(self
            .add_requests(member_id, denials)?
            .into_iter()
            .filter(|(_, new)| *new)
            .map(|(id, _)| id)
            .collect())
    }

    /// Mark the turn for settlement and return whether its first denial still needs logging.
    pub(super) fn record_claude_denial(&self, member_id: i64) -> bool {
        if let Some(turn) =
            crate::lock_or_recover(&self.active_turns, "active_turns").get_mut(&member_id)
        {
            turn.claude_denied = true;
            return !std::mem::replace(&mut turn.claude_denial_logged, true);
        }
        false
    }

    /// Time blocked from reading from turn result (`permission_denials`).
    /// In this turn (decline immediately when Claude Code asks, or click after the question has expired)
    /// Claude Code still writes that it's blocked: don't reopen the card for it.
    pub(crate) fn add_turn_denials(
        &self,
        member_id: i64,
        denials: &[Denial],
        turn_started: i64,
    ) -> Result<Vec<i64>> {
        let mode = self.active_permission_mode(member_id);
        if mode == Some(RoomPermissionMode::Auto) {
            // The final report usually echoes live denials. Only report a
            // provider-side block when the turn has not already recorded one.
            if !denials.is_empty() && self.record_claude_denial(member_id) {
                let room = member_by_id(&self.conn(), member_id)
                    .ok()
                    .map(|m| m.room_id);
                for d in denials {
                    super::log_denial(
                        super::DenialSource::ProviderExit,
                        &d.tool_name,
                        Some(member_id),
                        room,
                        self.exec_task(member_id),
                        None,
                    );
                }
            }
            return Ok(Vec::new());
        }
        let fresh: Vec<Denial> = {
            let conn = self.conn();
            let mut stmt = conn.prepare(
                "SELECT EXISTS(SELECT 1 FROM permission_requests
                 WHERE member_id=?1 AND tool_name=?2 AND command=?3 AND status != 'pending'
                   AND decided_at >= ?4)",
            )?;
            let mut out = vec![];
            for d in denials {
                let tool = d.tool_name.trim();
                let command: String = command_of(tool, &recorded_input(tool, &d.input))
                    .chars()
                    .take(MAX_COMMAND_CHARS)
                    .collect();
                let decided: bool = stmt
                    .query_row(params![member_id, tool, command, turn_started], |r| {
                        r.get(0)
                    })?;
                if !decided {
                    out.push(d.clone());
                }
            }
            out
        };
        self.add_permission_requests(member_id, &fresh)
    }

    /// Like `add_permission_requests`, but pay as the card is waiting to collect this blocked time
    /// For each matching command or rule, return `(card ID, is new)` in `denials` order.
    fn add_requests(&self, member_id: i64, denials: &[Denial]) -> Result<Vec<(i64, bool)>> {
        add_requests_in(self, &self.conn(), member_id, denials)
    }

    /// MCP tool `hub_permission_request`: agent automatically requests permission for an order or file.
    pub(crate) fn request_permission(
        &self,
        key: &str,
        tool: &str,
        command: &str,
        reason: Option<&str>,
    ) -> Result<String> {
        let m = self.member(key)?;
        if crate::hub::is_general(&self.conn(), m.room_id)? {
            self.log_blocked_action(super::DenialSource::NotReviewable, tool, m.id, m.room_id);
            bail!(
                "This general chat cannot open permission cards. Stop the blocked operation and tell the user; they can enable Full access."
            );
        }
        let command = command.trim();
        if m.app == Provider::Codex.app() {
            self.log_blocked_action(super::DenialSource::NotReviewable, tool, m.id, m.room_id);
            bail!(
                "Strix permission cards cannot override the Codex sandbox. Stop the blocked operation and let the user know they can run it outside the agent turn."
            );
        }
        if m.app == Provider::Claude.app()
            && self.active_permission_mode(m.id) == Some(RoomPermissionMode::Auto)
        {
            self.log_blocked_action(super::DenialSource::NotReviewable, tool, m.id, m.room_id);
            bail!("In Auto mode, use the tool to request approval for the active action.");
        }
        if command.is_empty() {
            bail!("Specify the command or path that requires permission in the command parameter");
        }
        let tool = normalize_tool(tool, provider_of(&m.app));
        let reason = reason.map(str::trim).filter(|r| !r.is_empty());
        let mut input = if is_edit_tool(&tool) {
            json!({"file_path": command})
        } else {
            json!({"command": command})
        };
        if let Some(r) = reason {
            input["reason"] = json!(r);
        }
        if is_edit_tool(&tool) {
            let conn = self.conn();
            if let WritePolicy::StrixOnly { reason } = self.write_policy(&conn, m.id)? {
                let folder = member_folder(&conn, m.id)?;
                if self.active_turn_access(m.id) == Some(crate::agents::TurnAccess::Read)
                    || !in_strix_dir(folder.as_deref(), command)
                {
                    self.log_blocked_action(
                        super::DenialSource::WritePolicy,
                        &tool,
                        m.id,
                        m.room_id,
                    );
                    bail!("{reason}");
                }
            }
        }
        let denial = Denial {
            tool_name: tool.clone(),
            input,
        };
        let ids = self.add_permission_requests(m.id, &[denial])?;
        if m.app == Provider::Antigravity.app() {
            tracing::info!(target: super::LOG_TARGET, member_id = m.id, request_id = ?ids.first(), "Antigravity requested Hub approval");
        }
        match ids.first() {
            Some(id) => Ok(format!(
                "Created permission request #{id}. Call hub_status(done) or end this turn while waiting for approval. The Hub will wake you if approved."
            )),
            None => Ok(
                "A request already exists and is awaiting approval. Call hub_status(done) or end this turn."
                    .into(),
            ),
        }
    }
}

struct AlwaysRuleSnapshot {
    rule: String,
    created_at: i64,
}

struct RoomAlwaysRules {
    claude: Vec<AlwaysRuleSnapshot>,
    agy: Vec<AlwaysRuleSnapshot>,
}

impl RoomAlwaysRules {
    fn load(conn: &Connection, rid: i64) -> Result<Self> {
        Ok(Self {
            claude: load_provider_always_rules(conn, rid, Provider::Claude)?,
            agy: load_provider_always_rules(conn, rid, Provider::Antigravity)?,
        })
    }

    fn covered_before(&self, rules: &[RuleOption], agy: bool, created_at: i64) -> Vec<String> {
        let active: Vec<String> = if agy { &self.agy } else { &self.claude }
            .iter()
            .filter(|entry| entry.created_at < created_at)
            .map(|entry| entry.rule.clone())
            .collect();
        rules
            .iter()
            .filter(|o| {
                if agy {
                    o.agy_rule
                        .as_deref()
                        .is_some_and(|a| rule_covered(&active, a))
                } else {
                    rule_covered(&active, &o.rule)
                }
            })
            .map(|o| o.rule.clone())
            .collect()
    }
}

fn load_provider_always_rules(
    conn: &Connection,
    rid: i64,
    provider: Provider,
) -> Result<Vec<AlwaysRuleSnapshot>> {
    // Always rule comes with the creation: only the rule that precedes the card is a "yes but no" sign.
    Ok(conn
        .prepare(
            "SELECT pr.rule, pr.created_at FROM permission_rules pr JOIN rooms rm ON rm.project_id = pr.project_id
             WHERE rm.id = ?1 AND pr.provider = ?2 AND pr.scope = 'always'",
        )?
        .query_map(params![rid, provider.app()], |r| {
            Ok(AlwaysRuleSnapshot {
                rule: r.get(0)?,
                created_at: r.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn request_view_from_row(
    r: &rusqlite::Row<'_>,
    prompt_waits: &super::PromptWaits,
    always: &RoomAlwaysRules,
) -> rusqlite::Result<PermissionRequestView> {
    let provider: String = r.get(3)?;
    let rule: String = r.get(6)?;
    let input_json: String = r.get(12)?;
    let input = serde_json::from_str::<Value>(&input_json).unwrap_or_default();
    let provider_approval = input["provider_approval"].as_bool() == Some(true);
    let reason = input
        .get("reason")
        .or_else(|| input.get("description"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let agy = provider == Provider::Antigravity.app();
    let rules: Vec<RuleOption> = rules_of(&rule)
        .into_iter()
        .map(|x| RuleOption {
            agy_rule: if agy { to_agy_rule(&x) } else { None },
            rule: x,
        })
        .collect();
    let agy_list: Vec<&str> = rules.iter().filter_map(|o| o.agy_rule.as_deref()).collect();
    let agy_rule = (!agy_list.is_empty()).then(|| agy_list.join(", "));
    let once_only = rules.iter().any(|o| literal_compound(&o.rule))
        || agy_list.iter().any(|rule| wildcard_covers_risky(rule));
    let status: String = r.get(8)?;
    let created_at: i64 = r.get(10)?;
    let already_allowed = if status == "pending" {
        always.covered_before(&rules, agy, created_at)
    } else {
        vec![]
    };
    let id: i64 = r.get(0)?;
    Ok(PermissionRequestView {
        id,
        in_turn: status == "pending" && prompt_waits.has_live_waiter(id),
        member_id: r.get(1)?,
        from: r.get(2)?,
        provider,
        tool_name: r.get(4)?,
        command: r.get(5)?,
        reason,
        rule,
        agy_rule,
        rules,
        dangerous: r.get::<_, i64>(7)? != 0,
        once_only,
        provider_approval,
        script_trust: false,
        delivery: r.get(13)?,
        already_allowed,
        status,
        note: r.get(9)?,
        created_at,
        decided_at: r.get(11)?,
    })
}

struct OverdueRequest {
    id: i64,
    room: i64,
    member: i64,
    task: Option<i64>,
    action: String,
}

fn overdue_requests(conn: &Connection, room: Option<i64>) -> Result<Vec<OverdueRequest>> {
    Ok(conn
        .prepare_cached(
            "SELECT id, room_id, member_id, task_id, command FROM permission_requests
             WHERE status = 'pending' AND created_at < unixepoch() - ?1
               AND (?2 IS NULL OR room_id = ?2)
             ORDER BY id",
        )?
        .query_map(params![REQUEST_TTL_SECS, room], |r| {
            // Only the first line: the body of an edit stays on the card.
            let command: String = r.get(4)?;
            let first = command.lines().next().unwrap_or_default();
            Ok(OverdueRequest {
                id: r.get(0)?,
                room: r.get(1)?,
                member: r.get(2)?,
                task: r.get(3)?,
                action: one_line(first, EVENT_COMMAND_CHARS),
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

impl Hub {
    /// Expire unanswered requests in every room, without waiting for someone to list them.
    pub(crate) fn expire_overdue_permissions(&self) -> Result<()> {
        let woken = self.expire_overdue_in(&self.conn(), None)?;
        self.wake(&woken);
        Ok(())
    }

    /// Expire requests older than [`REQUEST_TTL_SECS`], tell the room, and block the task that
    /// was waiting for the answer. Returns the members to wake after the lock is released.
    pub(super) fn expire_overdue_in(
        &self,
        conn: &Connection,
        room: Option<i64>,
    ) -> Result<Vec<i64>> {
        let overdue = overdue_requests(conn, room)?;
        if overdue.is_empty() {
            return Ok(Vec::new());
        }
        let tx = conn.unchecked_transaction()?;
        for request in &overdue {
            super::denial::expire_requests(
                &tx,
                "UPDATE permission_requests SET status = 'expired', decided_at = unixepoch()
                 WHERE id = ?1 AND status = 'pending'",
                [request.id],
            )?;
            insert_event(
                &tx,
                request.room,
                &format!(
                    "Permission request #{} for `{}` expired after 24 hours without an answer. Ask the agent to request it again if it is still needed.",
                    request.id, request.action
                ),
            )?;
        }
        let mut woken = Vec::new();
        for request in &overdue {
            // A turn that executes the task now decides its outcome when it ends.
            let Some(task) = request
                .task
                .filter(|t| self.exec_task(request.member) != Some(*t))
            else {
                continue;
            };
            let note = format!(
                "Needs permission for `{}`. Request #{} expired without an answer.",
                request.action, request.id
            );
            woken.extend(crate::tasks::block_after_expired_permission(
                &tx,
                request.room,
                task,
                request.member,
                &note,
            )?);
        }
        tx.commit()?;
        Ok(woken)
    }

    /// The room's permission requirements, id increasing gradually (maximum 200 nearest).
    /// 24 hours marked as expiry before payment.
    pub(crate) fn permission_requests(&self, code: &str) -> Result<Vec<PermissionRequestView>> {
        let conn = self.conn();
        let rid = room_id(&conn, code)?;
        self.wake(&self.expire_overdue_in(&conn, Some(rid))?);
        let always = RoomAlwaysRules::load(&conn, rid)?;
        let mut stmt = conn.prepare(
            "SELECT * FROM (
               SELECT pr.id, pr.member_id, m.label, pr.provider, pr.tool_name, pr.command, pr.rule,
                      pr.dangerous, pr.status, pr.decided_note, pr.created_at, pr.decided_at, pr.input_json, pr.delivery
               FROM permission_requests pr JOIN members m ON m.id = pr.member_id
               WHERE pr.room_id = ?1 ORDER BY pr.id DESC LIMIT ?2
             ) ORDER BY id",
        )?;
        let mut rows: Vec<PermissionRequestView> = stmt
            .query_map(params![rid, MAX_LISTED], |r| {
                request_view_from_row(r, &self.prompt_waits, &always)
            })?
            .collect::<Result<_, _>>()?;
        let has_project: bool = conn.query_row(
            "SELECT project_id IS NOT NULL FROM rooms WHERE id = ?1",
            [rid],
            |r| r.get(0),
        )?;
        for view in &mut rows {
            view.script_trust = view.in_turn
                && view.provider_approval
                && !view.dangerous
                && self.offers_script_trust(&view.tool_name, has_project, view.member_id);
        }
        Ok(rows)
    }

    /// The license plate number is pending approval from the room.
    #[cfg(test)]
    pub(crate) fn pending_permission_count(&self, room_id: i64) -> Result<i64> {
        super::pending_count(&self.conn(), room_id)
    }
}
