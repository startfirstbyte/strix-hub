use super::grants::always_rules;
use super::policy::{
    WritePolicy, edit_path, in_strix_dir, is_edit_tool, member_folder, rel_to_folder,
};
use super::prompt_waits::{Expiry, PromptReceiver};
use super::requests::add_requests_in;
use super::rules::{claude_edit_summary, command_of, is_dangerous, rule_covered, suggest_rules};
use super::{
    Denial, MAX_INPUT_JSON_BYTES, PERMISSION_PROMPT_WAIT, PromptOutcome, RoomPermissionMode,
    provider_of,
};
use super::{DenialSource, denial::expire_requests, log_denial};
use crate::agents::Provider;
use crate::hub::{Hub, Member, insert_event, member_by_id, next_id};
use anyhow::{Result, bail};
use rusqlite::params;
use serde_json::{Value, json};

struct LiveApproval<'a> {
    hub: &'a Hub,
    id: i64,
}

impl Drop for LiveApproval<'_> {
    fn drop(&mut self) {
        self.hub.prompt_waits.claim(self.id);
        if let Err(error) = self.hub.expire_provider_approval(self.id) {
            tracing::warn!(target: super::LOG_TARGET, "Could not expire permission request #{}: {error}", self.id);
        }
    }
}

impl Hub {
    #[cfg(any(windows, target_os = "macos", test))]
    pub(crate) async fn ask_provider_approval(
        &self,
        member_id: i64,
        tool: &str,
        summary: &str,
        reason: Option<&str>,
    ) -> Result<bool> {
        Ok(self
            .provider_approval_id(member_id, tool, summary, reason)
            .await?
            .is_some())
    }

    pub(crate) async fn provider_approval_id(
        &self,
        member_id: i64,
        tool: &str,
        summary: &str,
        reason: Option<&str>,
    ) -> Result<Option<i64>> {
        if summary.len() > MAX_INPUT_JSON_BYTES {
            self.log_provider_block(member_id, tool, DenialSource::NotReviewable);
            bail!(
                "The {tool} approval exceeds Strix's {MAX_INPUT_JSON_BYTES}-byte review limit. Split the action into smaller requests and retry."
            );
        }
        let (outcome, id) = self
            .ask_live_approval(member_id, tool, summary, reason, PERMISSION_PROMPT_WAIT)
            .await
            .inspect_err(|_| self.log_provider_block(member_id, tool, DenialSource::Error))?;
        Ok(id.filter(|_| outcome == PromptOutcome::Allow))
    }

    pub(crate) fn log_provider_block(&self, member: i64, tool: &str, source: DenialSource) {
        let room = member_by_id(&self.conn(), member).ok().map(|m| m.room_id);
        log_denial(
            source,
            tool,
            Some(member),
            room,
            self.exec_task(member),
            None,
        );
    }

    async fn ask_live_approval(
        &self,
        member_id: i64,
        tool: &str,
        summary: &str,
        reason: Option<&str>,
        wait: std::time::Duration,
    ) -> Result<(PromptOutcome, Option<i64>)> {
        if summary.trim().is_empty() || summary.len() > MAX_INPUT_JSON_BYTES {
            self.log_provider_block(member_id, tool, DenialSource::NotReviewable);
            return Ok((
                PromptOutcome::Deny("The action cannot be reviewed.".into()),
                None,
            ));
        }
        let (approval, mut receiver, _pause) = {
            let conn = self.conn();
            let member = member_by_id(&conn, member_id)?;
            let provider = provider_of(&member.app);
            // A skill script card can open in every mode, Full access included, because only the Hub
            // runs it. The runner skips the card for a script the project always allows.
            let eligible = tool == crate::skills::SKILL_SCRIPT_TOOL
                || match self.active_permission_mode(member_id) {
                    Some(RoomPermissionMode::Manual | RoomPermissionMode::AcceptEdits) => true,
                    Some(RoomPermissionMode::Auto) => {
                        [Provider::Claude.app(), Provider::Codex.app()].contains(&provider)
                            || (provider == Provider::Antigravity.app()
                                && tool == "AntigravityCommand")
                    }
                    Some(RoomPermissionMode::FullAccess) | None => false,
                };
            if !eligible {
                self.log_blocked_action(DenialSource::TurnEnded, tool, member_id, member.room_id);
                return Ok((
                    PromptOutcome::Deny("The approval turn has ended.".into()),
                    None,
                ));
            }
            conn.execute(
                "INSERT INTO permission_requests(id, room_id, member_id, provider, tool_name, input_json, command, dangerous, task_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![next_id(&conn, "permission_requests")?, member.room_id, member_id, provider, tool,
                    json!({"provider_approval": true, "reason": reason}).to_string(), summary,
                    is_dangerous(tool, summary),self.exec_task(member_id)],
            )?;
            let id = conn.last_insert_rowid();
            (
                LiveApproval { hub: self, id },
                self.prompt_waits.subscribe(id, member_id),
                self.prompt_waits.pause_turn(member_id),
            )
        };
        let received = tokio::time::timeout(wait, receiver.wait_for(Option::is_some))
            .await
            .map(|result| result.map(|answer| answer.clone()));
        let outcome = match received {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => None,
            Err(_) => match self.prompt_waits.expire(approval.id, receiver) {
                Expiry::Claimed(mut receiver) => receiver
                    .wait_for(Option::is_some)
                    .await
                    .ok()
                    .and_then(|answer| answer.clone()),
                Expiry::Last | Expiry::Others => None,
            },
        };
        Ok((
            outcome.unwrap_or_else(|| {
                PromptOutcome::Deny(
                    "The approval expired. Request the action again if it is still needed.".into(),
                )
            }),
            Some(approval.id),
        ))
    }

    fn expire_provider_approval(&self, id: i64) -> Result<()> {
        expire_requests(
            &self.conn(),
            "UPDATE permission_requests SET status = 'expired', decided_at = unixepoch()
             WHERE id = ?1 AND status = 'pending'",
            [id],
        )?;
        Ok(())
    }

    /// The agent's drop is complete: drop its rightful waits (process has escaped or stopped)
    /// Deciding to come back and then go to phase one, wake up the agent.
    pub(crate) fn drop_prompt_waits(&self, member_id: i64) {
        self.prompt_waits.drop_member(member_id);
    }

    pub(crate) fn finish_delivery(&self, id: i64, delivery: &str) -> Result<()> {
        self.conn().execute(
            "UPDATE permission_requests SET delivery=?2 WHERE id=?1 AND delivery='sending'",
            params![id, delivery],
        )?;
        Ok(())
    }

    pub(crate) fn expire_provider_approvals(&self, member_id: Option<i64>) -> Result<()> {
        self.conn().execute(
            "UPDATE permission_requests SET delivery='unconfirmed'
             WHERE (?1 IS NULL OR member_id=?1) AND delivery='sending'",
            [member_id],
        )?;
        expire_requests(
            &self.conn(),
            "UPDATE permission_requests SET status = 'expired', decided_at = unixepoch()
             WHERE (?1 IS NULL OR member_id = ?1) AND status = 'pending'
               AND json_extract(input_json, '$.provider_approval') IS 1",
            [member_id],
        )?;
        Ok(())
    }

    /// Translate Claude MCP failures to denials here, before serializing the reply.
    pub(crate) async fn claude_permission(
        &self,
        key: Option<&str>,
        tool: &str,
        input: &Value,
    ) -> PromptOutcome {
        match key {
            None => {
                log_denial(DenialSource::Unidentified, tool, None, None, None, None);
                PromptOutcome::Deny(
                    "Strix could not identify the requesting agent. Call hub_permission_request before ending your turn.".into(),
                )
            }
            Some(key) => self
                .ask_permission_in_turn(key, tool, input, PERMISSION_PROMPT_WAIT)
                .await
                .unwrap_or_else(|e| {
                    if let Ok(m) = self.member(key) {
                        self.log_claude_block(DenialSource::Error, tool, m.id, m.room_id);
                    } else {
                        log_denial(DenialSource::Error, tool, None, None, None, None);
                    }
                    PromptOutcome::Deny(e.to_string())
                }),
        }
    }

    fn log_claude_block(&self, source: DenialSource, tool: &str, member: i64, room: i64) {
        if let Some(turn) =
            crate::lock_or_recover(&self.active_turns, "active_turns").get_mut(&member)
        {
            turn.claude_denial_logged = true;
        }
        self.log_blocked_action(source, tool, member, room);
    }

    pub(crate) async fn ask_permission_in_turn(
        &self,
        key: &str,
        tool: &str,
        input: &Value,
        wait: std::time::Duration,
    ) -> Result<PromptOutcome> {
        let m = self.member(key)?;
        let mode = self.active_permission_mode(m.id);
        if provider_of(&m.app) != Provider::Claude.app() {
            bail!("Only Claude Code agents launched by Strix can use hub_permission");
        }
        let tool = tool.trim();
        if tool.is_empty() {
            bail!("Missing tool_name");
        }
        if let Some(outcome) = self.check_in_turn_write_policy(&m, mode, tool, input)? {
            return Ok(outcome);
        }
        if mode == Some(RoomPermissionMode::Auto)
            || (mode == Some(RoomPermissionMode::Manual) && is_edit_tool(tool))
        {
            return self.ask_live_in_turn(&m, tool, input, wait).await;
        }
        if self.is_covered_by_always_rule(&m, tool, input)? {
            return Ok(PromptOutcome::Allow);
        }
        let denial = Denial {
            tool_name: tool.to_string(),
            input: input.clone(),
        };
        // Sign up and wait for the same connection: `decide_permission` also needs to be connected so it
        // shows the card when the waiters already have it (no deciding between the two steps).
        let (id, mut rx, _pause) = {
            let conn = self.conn();
            let Some(&(id, _)) = add_requests_in(self, &conn, m.id, &[denial])?.first() else {
                bail!("Could not save the permission request");
            };
            (
                id,
                self.prompt_waits.subscribe(id, m.id),
                self.prompt_waits.pause_turn(m.id),
            )
        };
        let got = tokio::time::timeout(wait, rx.wait_for(Option::is_some))
            .await
            .map(|r| r.map(|v| v.clone()));
        if let Ok(Ok(Some(v))) = got {
            return Ok(v);
        }
        self.resolve_prompt_timeout(&m, id, tool, wait, got.is_ok(), rx)
            .await
    }

    fn check_in_turn_write_policy(
        &self,
        m: &Member,
        mode: Option<RoomPermissionMode>,
        tool: &str,
        input: &Value,
    ) -> Result<Option<PromptOutcome>> {
        // Not allowed to edit the project file: agents are only edited in `.strix/`, Hub decides.
        if is_edit_tool(tool) {
            let conn = self.conn();
            match self.write_policy(&conn, m.id)? {
                WritePolicy::StrixOnly { reason } => {
                    let folder = member_folder(&conn, m.id)?;
                    return Ok(Some(
                        if self.active_turn_access(m.id) != Some(crate::agents::TurnAccess::Read)
                            && in_strix_dir(folder.as_deref(), edit_path(input))
                        {
                            PromptOutcome::Allow
                        } else {
                            if matches!(
                                mode,
                                Some(RoomPermissionMode::Manual | RoomPermissionMode::Auto)
                            ) {
                                self.record_claude_denial(m.id);
                            }
                            self.log_claude_block(DenialSource::WritePolicy, tool, m.id, m.room_id);
                            PromptOutcome::Deny(reason)
                        },
                    ));
                }
                WritePolicy::Full => {
                    // Just selected as a writer (or code label) when the turn is running
                    // (open while not authorized should be asked to edit every time): edit
                    // in the project directory is always given, as `acceptEdits` in the next turn.
                    if mode.is_none() && self.is_review_writer(&conn, m.room_id, m.id)? {
                        let folder = member_folder(&conn, m.id)?;
                        if rel_to_folder(folder.as_deref(), edit_path(input)).is_some() {
                            return Ok(Some(PromptOutcome::Allow));
                        }
                    }
                }
            }
        }
        if mode == Some(RoomPermissionMode::Auto)
            && !is_edit_tool(tool)
            && let WritePolicy::StrixOnly { reason } = self.write_policy(&self.conn(), m.id)?
        {
            self.log_claude_block(DenialSource::WritePolicy, tool, m.id, m.room_id);
            return Ok(Some(PromptOutcome::Deny(reason)));
        }
        Ok(None)
    }

    async fn ask_live_in_turn(
        &self,
        m: &Member,
        tool: &str,
        input: &Value,
        wait: std::time::Duration,
    ) -> Result<PromptOutcome> {
        let summary = if is_edit_tool(tool) {
            claude_edit_summary(tool, input)
        } else if let Some(command) = input["command"].as_str() {
            Ok(command.to_owned())
        } else {
            Ok(input.to_string())
        };
        let (mut outcome, request) = match summary {
            Ok(summary) => {
                let reason = input
                    .get("reason")
                    .or_else(|| input.get("description"))
                    .and_then(Value::as_str);
                self.ask_live_approval(m.id, tool, &summary, reason, wait)
                    .await?
            }
            Err(error) => {
                self.log_claude_block(DenialSource::Error, tool, m.id, m.room_id);
                (PromptOutcome::Deny(error.to_string()), None)
            }
        };
        if outcome == PromptOutcome::Allow
            && let WritePolicy::StrixOnly { reason } = self.write_policy(&self.conn(), m.id)?
        {
            log_denial(
                DenialSource::WritePolicy,
                tool,
                Some(m.id),
                Some(m.room_id),
                self.exec_task(m.id),
                request,
            );
            outcome = PromptOutcome::Deny(reason);
        }
        if matches!(outcome, PromptOutcome::Deny(_)) {
            self.record_claude_denial(m.id);
        }
        Ok(outcome)
    }

    fn is_covered_by_always_rule(&self, m: &Member, tool: &str, input: &Value) -> Result<bool> {
        let command = command_of(tool, input);
        if is_dangerous(tool, &command) {
            return Ok(false);
        }
        let allowed = always_rules(&self.conn(), m.room_id, Provider::Claude.app())?;
        let rules = suggest_rules(tool, input);
        Ok(!rules.is_empty() && rules.iter().all(|r| rule_covered(&allowed, r)))
    }

    fn pending_timeout_fallback(
        conn: &rusqlite::Connection,
        m: &Member,
        id: i64,
        tool: &str,
        wait: std::time::Duration,
    ) -> PromptOutcome {
        // A stale-card sweep or a concurrent decision may already own
        // this outcome. Log only a timeout that leaves the card pending.
        if let Ok(task) = conn.query_row(
            "SELECT task_id FROM permission_requests WHERE id=?1 AND status='pending'",
            [id],
            |row| row.get(0),
        ) {
            log_denial(
                DenialSource::Expired,
                tool,
                Some(m.id),
                Some(m.room_id),
                task,
                Some(id),
            );
        }
        PromptOutcome::Deny(format!(
            "The user has not approved permission request #{id} within {} minutes. The request is still open. Call hub_status(done) and end this turn before retrying. Strix will wake you if approved.",
            wait.as_secs().div_ceil(60)
        ))
    }

    async fn resolve_prompt_timeout(
        &self,
        m: &Member,
        id: i64,
        tool: &str,
        wait: std::time::Duration,
        waiter_closed: bool,
        rx: PromptReceiver,
    ) -> Result<PromptOutcome> {
        if waiter_closed {
            // The decision received this pending but not sent (write error): treated as overdue.
            return Ok(Self::pending_timeout_fallback(
                &self.conn(),
                m,
                id,
                tool,
                wait,
            ));
        }
        // It's too late to register this wait. The decision has been made where to
        // wait, it's coming: wait for the knot. And the other wait with the card,
        // the card has to be reopened to them: only the last wait is closed.
        match self.prompt_waits.expire(id, rx) {
            Expiry::Claimed(mut rx) => {
                if let Ok(v) = rx.wait_for(Option::is_some).await
                    && let Some(decision) = v.clone()
                {
                    return Ok(decision);
                }
            }
            Expiry::Others => {
                return Ok(Self::pending_timeout_fallback(
                    &self.conn(),
                    m,
                    id,
                    tool,
                    wait,
                ));
            }
            Expiry::Last => {}
        }
        // The rule-free card is only approved while the user is waiting: close the card and tell the agent
        // the truth, instead of promising "Strix will call you back" to a card that no one else will approve.
        let no_rule = {
            let conn = self.conn();
            // The next time you ask about this card is after the unlocking above
            // (connection is required so we're waiting to release): the card is waiting, unlocked.
            if self.prompt_waits.has_live_waiter(id) {
                return Ok(Self::pending_timeout_fallback(&conn, m, id, tool, wait));
            }
            let n = expire_requests(
                &conn,
                "UPDATE permission_requests SET status='expired', decided_at=unixepoch()
                 WHERE id=?1 AND status='pending' AND trim(rule) = ''",
                [id],
            )?;
            if n > 0 {
                insert_event(
                    &conn,
                    m.room_id,
                    &format!(
                        "Permission request #{id} expired because the command could not be saved as a rule and the user did not approve it in time."
                    ),
                )?;
            }
            n > 0
        };
        if no_rule {
            return Ok(PromptOutcome::Deny(format!(
                "The user has not approved permission request #{id} within {} minutes and the command cannot be saved as a rule, so the request is closed. Use a simpler one-line command or ask the user to run it, then end the turn.",
                wait.as_secs().div_ceil(60)
            )));
        }
        Ok(Self::pending_timeout_fallback(
            &self.conn(),
            m,
            id,
            tool,
            wait,
        ))
    }
}
