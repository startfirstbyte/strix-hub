use std::sync::Arc;

use super::grants::always_rules;
use super::policy::{
    WritePolicy, edit_path, in_strix_dir, is_edit_tool, member_folder, rel_to_folder,
};
use super::prompt_waits::{Expiry, PermissionPause, PromptReceiver};
use super::requests::add_requests_in;
use super::rules::{claude_edit_summary, command_of, is_dangerous, rule_covered, suggest_rules};
use super::{
    Denial, MAX_INPUT_JSON_BYTES, MCP_TOOL, PERMISSION_PROMPT_WAIT, PromptOutcome,
    RoomPermissionMode, is_hub_data_action, provider_of, recorded_input,
};
use super::{DenialSource, denial::expire_requests, log_denial};
use crate::agents::Provider;
use crate::hub::{Hub, Member, insert_event, member_by_id, next_id};
use anyhow::{Result, bail};
use rusqlite::params;
use serde_json::{Value, json};

struct LiveApproval {
    hub: Arc<Hub>,
    id: i64,
    active: bool,
}

impl LiveApproval {
    fn new(hub: Arc<Hub>, id: i64) -> Self {
        Self {
            hub,
            id,
            active: true,
        }
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for LiveApproval {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        self.hub.prompt_waits.claim(self.id);
        // Deliberate exception: Rust `Drop` cannot `.await` `spawn_blocking`, and a cancelled
        // approval wait must expire its card synchronously so callers see the terminal state.
        if let Err(error) = self.hub.expire_provider_approval(self.id) {
            tracing::warn!(target: super::LOG_TARGET, "Could not expire permission request #{}: {error}", self.id);
        }
    }
}

enum LiveApprovalStart {
    Immediate(PromptOutcome),
    Waiting {
        approval: LiveApproval,
        receiver: PromptReceiver,
        pause: PermissionPause,
    },
}

enum InTurnStart {
    Immediate(PromptOutcome),
    Live(Member),
    Waiting {
        member: Member,
        id: i64,
        rx: PromptReceiver,
        pause: PermissionPause,
    },
}

const WAITING_CALL: &str = "This call is already waiting for approval. Wait for the user's answer instead of asking again.";
const WAITING_SKILL_REQUEST: &str = "This request is already waiting for approval. Wait for the user's answer instead of asking again.";

/// The answer to a second identical request, for the tools whose action only the Hub runs.
fn waiting_refusal(tool: &str) -> Option<&'static str> {
    if tool == MCP_TOOL {
        Some(WAITING_CALL)
    } else if tool == crate::skills::SKILL_SCRIPT_TOOL
        || tool == crate::skills::SKILL_SCRIPT_ADD_TOOL
        || tool == crate::skills::SKILL_EDIT_TOOL
    {
        Some(WAITING_SKILL_REQUEST)
    } else {
        None
    }
}

fn has_waiting_card(
    conn: &rusqlite::Connection,
    member_id: i64,
    tool: &str,
    card: &str,
) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM permission_requests
         WHERE member_id = ?1 AND tool_name = ?2 AND command = ?3 AND status = 'pending')",
        params![member_id, tool, card],
        |row| row.get(0),
    )
}

impl Hub {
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

    #[cfg(any(windows, target_os = "macos", test))]
    pub(crate) async fn ask_provider_approval(
        self: &Arc<Self>,
        member_id: i64,
        tool: &'static str,
        summary: &str,
        reason: Option<&str>,
    ) -> Result<bool> {
        Ok(self
            .provider_approval_id(member_id, tool, summary, reason)
            .await?
            .is_some())
    }

    pub(crate) async fn provider_approval_id(
        self: &Arc<Self>,
        member_id: i64,
        tool: &'static str,
        summary: &str,
        reason: Option<&str>,
    ) -> Result<Option<i64>> {
        if summary.len() > MAX_INPUT_JSON_BYTES {
            self.run_blocking(move |h| {
                h.log_provider_block(member_id, tool, DenialSource::NotReviewable);
                Ok(())
            })
            .await?;
            bail!(
                "The {tool} approval exceeds Strix's {MAX_INPUT_JSON_BYTES}-byte review limit. Split the action into smaller requests and retry."
            );
        }
        let result = self
            .ask_live_approval(
                member_id,
                tool.to_owned(),
                summary.to_owned(),
                reason.map(str::to_owned),
                PERMISSION_PROMPT_WAIT,
            )
            .await;
        match result {
            // The skill tools report this instead of a declined card.
            Ok((PromptOutcome::Deny(refusal), None)) if refusal == WAITING_SKILL_REQUEST => {
                bail!(refusal)
            }
            Ok((outcome, id)) => Ok(id.filter(|_| outcome == PromptOutcome::Allow)),
            Err(error) => {
                if let Err(log_error) = self
                    .run_blocking(move |h| {
                        h.log_provider_block(member_id, tool, DenialSource::Error);
                        Ok(())
                    })
                    .await
                {
                    tracing::warn!(target: super::LOG_TARGET, member = member_id, "Could not log provider block: {log_error}");
                }
                Err(error)
            }
        }
    }

    fn begin_live_approval(
        self: &Arc<Self>,
        member_id: i64,
        tool: &str,
        summary: &str,
        reason: Option<&str>,
    ) -> Result<LiveApprovalStart> {
        if summary.trim().is_empty() || summary.len() > MAX_INPUT_JSON_BYTES {
            self.log_provider_block(member_id, tool, DenialSource::NotReviewable);
            return Ok(LiveApprovalStart::Immediate(PromptOutcome::Deny(
                "The action cannot be reviewed.".into(),
            )));
        }
        let (id, receiver, pause) = {
            let conn = self.conn();
            let member = member_by_id(&conn, member_id)?;
            let provider = provider_of(&member.app);
            // A card to run or add a skill script, to change a skill, or to call an MCP tool can
            // open in every mode, Full access included, because only the Hub does any of them. The
            // runner skips the card for a script the project always allows.
            let eligible = tool == MCP_TOOL
                || tool == crate::skills::SKILL_SCRIPT_TOOL
                || tool == crate::skills::SKILL_SCRIPT_ADD_TOOL
                || tool == crate::skills::SKILL_EDIT_TOOL
                || match self.active_permission_mode(member_id) {
                    Some(RoomPermissionMode::Auto) => {
                        [Provider::Claude.app(), Provider::Codex.app()].contains(&provider)
                            || (provider == Provider::Antigravity.app()
                                && tool == "AntigravityCommand")
                    }
                    Some(RoomPermissionMode::FullAccess) => {
                        provider == Provider::Claude.app()
                            && crate::hub::is_general(&conn, member.room_id)?
                    }
                    None => false,
                };
            if !eligible {
                self.log_blocked_action(DenialSource::TurnEnded, tool, member_id, member.room_id);
                return Ok(LiveApprovalStart::Immediate(PromptOutcome::Deny(
                    "The approval turn has ended.".into(),
                )));
            }
            // Checked under the same lock as the insert, so two identical calls cannot both wait.
            if let Some(refusal) = waiting_refusal(tool)
                && has_waiting_card(&conn, member_id, tool, summary)?
            {
                return Ok(LiveApprovalStart::Immediate(PromptOutcome::Deny(
                    refusal.into(),
                )));
            }
            let dangerous = !is_hub_data_action(tool) && is_dangerous(tool, summary);
            conn.execute(
                "INSERT INTO permission_requests(id, room_id, member_id, provider, tool_name, input_json, command, dangerous, task_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![next_id(&conn, "permission_requests")?, member.room_id, member_id, provider, tool,
                    json!({"provider_approval": true, "reason": reason}).to_string(), summary,
                    dangerous,self.exec_task(member_id)],
            )?;
            let id = conn.last_insert_rowid();
            // Subscribe while holding `conn` to preserve lock order `conn -> prompt_waits`.
            let receiver = self.prompt_waits.subscribe(id, member_id);
            let pause = self.prompt_waits.pause_turn(member_id);
            (id, receiver, pause)
        };
        // Build the owned guard inside the blocking closure after releasing `conn`, so dropping
        // the task result on cancellation still expires the card without deadlocking.
        Ok(LiveApprovalStart::Waiting {
            approval: LiveApproval::new(Arc::clone(self), id),
            receiver,
            pause,
        })
    }

    async fn await_live_approval(
        &self,
        id: i64,
        mut receiver: PromptReceiver,
        wait: std::time::Duration,
    ) -> PromptOutcome {
        let received = tokio::time::timeout(wait, receiver.wait_for(Option::is_some))
            .await
            .map(|result| result.map(|answer| answer.clone()));
        let outcome = match received {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => None,
            Err(_) => match self.prompt_waits.expire(id, receiver) {
                Expiry::Claimed(mut receiver) => receiver
                    .wait_for(Option::is_some)
                    .await
                    .ok()
                    .and_then(|answer| answer.clone()),
                Expiry::Last | Expiry::Others => None,
            },
        };
        outcome.unwrap_or_else(|| {
            PromptOutcome::Deny(
                "The approval expired. Request the action again if it is still needed.".into(),
            )
        })
    }

    pub(crate) async fn ask_live_approval(
        self: &Arc<Self>,
        member_id: i64,
        tool: String,
        summary: String,
        reason: Option<String>,
        wait: std::time::Duration,
    ) -> Result<(PromptOutcome, Option<i64>)> {
        let hub_for_guard = Arc::clone(self);
        let start = self
            .run_blocking(move |_| {
                hub_for_guard.begin_live_approval(member_id, &tool, &summary, reason.as_deref())
            })
            .await?;
        let (mut approval, receiver, _pause) = match start {
            LiveApprovalStart::Immediate(outcome) => return Ok((outcome, None)),
            LiveApprovalStart::Waiting {
                approval,
                receiver,
                pause,
            } => (approval, receiver, pause),
        };
        let id = approval.id;
        let outcome = self.await_live_approval(id, receiver, wait).await;
        self.prompt_waits.claim(id);
        approval.disarm();
        if let Err(error) = self
            .run_blocking(move |h| h.expire_provider_approval(id))
            .await
        {
            tracing::warn!(target: super::LOG_TARGET, "Could not expire permission request #{id}: {error}");
        }
        Ok((outcome, Some(id)))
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
        self: &Arc<Self>,
        key: Option<&str>,
        tool: &str,
        input: &Value,
    ) -> PromptOutcome {
        let Some(key) = key else {
            log_denial(DenialSource::Unidentified, tool, None, None, None, None);
            return PromptOutcome::Deny(
                "Strix could not identify the requesting agent. Call hub_permission_request before ending your turn.".into(),
            );
        };
        match self
            .ask_permission_in_turn(
                key,
                tool,
                &recorded_input(tool, input),
                PERMISSION_PROMPT_WAIT,
            )
            .await
        {
            Ok(outcome) => outcome,
            Err(e) => {
                let message = e.to_string();
                let key = key.to_owned();
                let tool = tool.to_owned();
                if let Err(log_error) = self
                    .run_blocking(move |h| {
                        if let Ok(m) = h.member(&key) {
                            h.log_claude_block(DenialSource::Error, &tool, m.id, m.room_id);
                        } else {
                            log_denial(DenialSource::Error, &tool, None, None, None, None);
                        }
                        Ok(())
                    })
                    .await
                {
                    tracing::warn!(target: super::LOG_TARGET, "Could not log Claude permission error: {log_error}");
                }
                PromptOutcome::Deny(message)
            }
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

    fn begin_in_turn_permission(
        &self,
        key: &str,
        tool: &str,
        input: &Value,
    ) -> Result<InTurnStart> {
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
            return Ok(InTurnStart::Immediate(outcome));
        }
        if mode == Some(RoomPermissionMode::Auto)
            || (mode == Some(RoomPermissionMode::FullAccess)
                && crate::hub::is_general(&self.conn(), m.room_id)?)
        {
            return Ok(InTurnStart::Live(m));
        }
        if self.is_covered_by_always_rule(&m, tool, input)? {
            return Ok(InTurnStart::Immediate(PromptOutcome::Allow));
        }
        let denial = Denial {
            tool_name: tool.to_string(),
            input: input.clone(),
        };
        // Sign up and wait for the same connection: `decide_permission` also needs to be connected so it
        // shows the card when the waiters already have it (no deciding between the two steps).
        let conn = self.conn();
        let Some(&(id, _)) = add_requests_in(self, &conn, m.id, &[denial])?.first() else {
            bail!("Could not save the permission request");
        };
        let rx = self.prompt_waits.subscribe(id, m.id);
        let pause = self.prompt_waits.pause_turn(m.id);
        Ok(InTurnStart::Waiting {
            member: m,
            id,
            rx,
            pause,
        })
    }

    pub(crate) async fn ask_permission_in_turn(
        self: &Arc<Self>,
        key: &str,
        tool: &str,
        input: &Value,
        wait: std::time::Duration,
    ) -> Result<PromptOutcome> {
        let trimmed_tool = tool.trim().to_owned();
        let key_owned = key.to_owned();
        let tool_for_begin = tool.to_owned();
        let input_for_begin = input.clone();
        let start = self
            .run_blocking(move |h| {
                h.begin_in_turn_permission(&key_owned, &tool_for_begin, &input_for_begin)
            })
            .await?;
        let (m, id, mut rx, _pause) = match start {
            InTurnStart::Immediate(outcome) => return Ok(outcome),
            InTurnStart::Live(m) => {
                return self
                    .ask_live_in_turn(m, trimmed_tool, input.clone(), wait)
                    .await;
            }
            InTurnStart::Waiting {
                member,
                id,
                rx,
                pause,
            } => (member, id, rx, pause),
        };
        let got = tokio::time::timeout(wait, rx.wait_for(Option::is_some))
            .await
            .map(|r| r.map(|v| v.clone()));
        if let Ok(Ok(Some(v))) = got {
            return Ok(v);
        }
        self.resolve_prompt_timeout(m, id, trimmed_tool, wait, got.is_ok(), rx)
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
                            if mode == Some(RoomPermissionMode::Auto) {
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
        self: &Arc<Self>,
        m: Member,
        tool: String,
        input: Value,
        wait: std::time::Duration,
    ) -> Result<PromptOutcome> {
        let summary = if is_edit_tool(&tool) {
            claude_edit_summary(&tool, &input)
        } else if let Some(command) = input["command"].as_str() {
            Ok(command.to_owned())
        } else {
            Ok(input.to_string())
        };
        let (outcome, request) = match summary {
            Ok(summary) => {
                let reason = input
                    .get("reason")
                    .or_else(|| input.get("description"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                self.ask_live_approval(m.id, tool.clone(), summary, reason, wait)
                    .await?
            }
            Err(error) => {
                let message = error.to_string();
                let room_id = m.room_id;
                let member_id = m.id;
                let tool_log = tool.clone();
                self.run_blocking(move |h| {
                    h.log_claude_block(DenialSource::Error, &tool_log, member_id, room_id);
                    Ok(())
                })
                .await?;
                (PromptOutcome::Deny(message), None)
            }
        };
        self.run_blocking(move |h| h.finish_live_in_turn(&m, &tool, outcome, request))
            .await
    }

    fn finish_live_in_turn(
        &self,
        m: &Member,
        tool: &str,
        mut outcome: PromptOutcome,
        request: Option<i64>,
    ) -> Result<PromptOutcome> {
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
        self: &Arc<Self>,
        m: Member,
        id: i64,
        tool: String,
        wait: std::time::Duration,
        waiter_closed: bool,
        rx: PromptReceiver,
    ) -> Result<PromptOutcome> {
        if waiter_closed {
            return self
                .run_blocking(move |h| {
                    Ok(Self::pending_timeout_fallback(
                        &h.conn(),
                        &m,
                        id,
                        &tool,
                        wait,
                    ))
                })
                .await;
        }
        match self.prompt_waits.expire(id, rx) {
            Expiry::Claimed(mut rx) => {
                if let Ok(v) = rx.wait_for(Option::is_some).await
                    && let Some(decision) = v.clone()
                {
                    return Ok(decision);
                }
            }
            Expiry::Others => {
                return self
                    .run_blocking(move |h| {
                        Ok(Self::pending_timeout_fallback(
                            &h.conn(),
                            &m,
                            id,
                            &tool,
                            wait,
                        ))
                    })
                    .await;
            }
            Expiry::Last => {}
        }
        self.run_blocking(move |h| h.finish_last_prompt_timeout(&m, id, &tool, wait))
            .await
    }

    fn finish_last_prompt_timeout(
        &self,
        m: &Member,
        id: i64,
        tool: &str,
        wait: std::time::Duration,
    ) -> Result<PromptOutcome> {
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
