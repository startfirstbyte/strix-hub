use super::mode_restart::discard_continue_notices;
use super::{
    AgentJob, LARGE_SESSION_ROLLOVER_TOKENS, Provider, SESSION_ROLLOVER_TOKENS, SessionSize,
    initial_cli_session,
};
use crate::hub::MemberStatus;
use crate::hub::{Hub, Member, insert_event, member_by_id};
use crate::tasks::{quota, retry};
use anyhow::{Result, bail};
use rusqlite::params;
use std::time::Instant;
use tokio_util::sync::CancellationToken;

pub(crate) fn session_rollover_limit_for(window: Option<i64>) -> i64 {
    rollover_limit_from(
        std::env::var("STRIX_SESSION_TOKENS").ok().as_deref(),
        window,
    )
}

pub(super) fn rollover_limit_from(env: Option<&str>, window: Option<i64>) -> i64 {
    env.and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(match window {
            Some(w) if w >= 1_000_000 => LARGE_SESSION_ROLLOVER_TOKENS,
            _ => SESSION_ROLLOVER_TOKENS,
        })
}

impl Hub {
    /// The size of the session is measured after one turn.
    #[cfg(test)]
    pub(crate) fn note_session_size(&self, member_id: i64, size: SessionSize) -> Result<()> {
        let sql = match size {
            SessionSize::Exact(_) => "UPDATE members SET session_tokens = ?2 WHERE id = ?1",
            SessionSize::Grew(_) => {
                "UPDATE members SET session_tokens = session_tokens + ?2 WHERE id = ?1"
            }
        };
        let (SessionSize::Exact(n) | SessionSize::Grew(n)) = size;
        self.conn().execute(sql, params![member_id, n.max(0)])?;
        Ok(())
    }

    /// Save a measurement only for the session that produced it.
    pub(super) fn note_session_size_if_current(
        &self,
        member_id: i64,
        session: &str,
        size: SessionSize,
    ) -> Result<()> {
        let (SessionSize::Exact(tokens) | SessionSize::Grew(tokens)) = size;
        self.conn().execute(
            "UPDATE members
             SET session_tokens = CASE WHEN ?4 THEN session_tokens + ?3 ELSE ?3 END
             WHERE id = ?1 AND cli_session_id IS ?2",
            params![
                member_id,
                session,
                tokens.max(0),
                matches!(size, SessionSize::Grew(_))
            ],
        )?;
        Ok(())
    }

    /// First turn: the session is bigger. `limit` So the token goes off the old one, opens the new one.
    /// new id; Antigravity: for agy to create a new conversation) and for `hub_read` to pay the full package
    /// Context: correct the `job.session` following, pay true if the shift has changed.
    #[cfg(test)]
    pub(crate) fn roll_large_session(&self, job: &mut AgentJob, limit: i64) -> Result<bool> {
        Self::roll_large_session_with_limit(&self.conn(), job, |_| limit)
    }

    pub(super) fn roll_large_session_with_limit(
        conn: &rusqlite::Connection,
        job: &mut AgentJob,
        limit_for: impl FnOnce(Option<i64>) -> i64,
    ) -> Result<bool> {
        job.handoff_due = false;
        if job.session.is_none() {
            return Ok(false);
        }
        let (tokens, limit) = session_usage(conn, job.member_id, limit_for)?;
        if tokens < limit {
            if handoff_due(tokens, limit) {
                job.handoff_due = !conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM member_handoffs WHERE member_id = ?1)",
                    [job.member_id],
                    |row| row.get::<_, bool>(0),
                )?;
            } else {
                discard_compacted_session_handoff(conn, job.member_id)?;
            }
            return Ok(false);
        }
        let session = initial_cli_session(job.provider);
        replace_large_session(conn, job, session.as_deref(), tokens)?;
        job.session = session;
        Ok(true)
    }

    #[cfg(test)]
    pub(super) fn set_agent_session(&self, member_id: i64, session: &str) -> Result<()> {
        self.save_turn_session(member_id, session, &CancellationToken::new())
    }

    /// Save the CLI session that a running turn reported, unless the turn was cancelled. Restart
    /// cancels the turn under the same connection lock before it replaces the session, so a late
    /// report cannot bring the old session back.
    pub(super) fn save_turn_session(
        &self,
        member_id: i64,
        session: &str,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let conn = self.conn();
        if cancel.is_cancelled() {
            return Ok(());
        }
        conn.execute(
            "UPDATE members SET cli_session_id = ?2 WHERE id = ?1",
            params![member_id, session],
        )?;
        Ok(())
    }
}

impl Hub {
    /// Stop the agent's running shift.
    pub(crate) fn stop_agent(&self, member_id: i64) {
        self.cancel_answer_run(member_id);
        self.revoke_member_full_access(member_id);
        self.clear_activity(member_id);
        // Drop the prior wait reason so a pending request can reflect the next admission.
        crate::lock_or_recover(&self.queued_notice, "queued_notice").remove(&member_id);
        crate::lock_or_recover(&self.retry_until, "retry_until").remove(&member_id);
        if let Some(ct) = crate::lock_or_recover(&self.agent_runs, "agent_runs").remove(&member_id)
        {
            ct.cancel();
        }
    }

    /// For agent Strix to reopen from the beginning of the new session (Restart button on the Members screen).
    pub(crate) fn restart_agent(&self, member_id: i64) -> Result<()> {
        // Check before `mark_resumed`, which must not run under the connection lock.
        ensure_in_room(&member_by_id(&self.conn(), member_id)?)?;
        self.mark_resumed(member_id);
        let woken = {
            let conn = self.conn();
            self.stop_agent(member_id);
            // A new session does not continue the turn that Apply now stopped.
            self.forget_mode_restart(member_id);
            let tx = conn.unchecked_transaction()?;
            let mut woken = restart_in(&tx, member_id)?;
            tx.commit()?;
            // Pending messages can run now that `mark_resumed` ended the retry wait.
            woken.push(member_id);
            woken
        };
        self.wake(&woken);
        Ok(())
    }

    /// When the user has just reopened the agent: the agent loop takes the time to wait, and the capture takes place.
    /// The previous head that broke (even the ending turn) didn't overstate the new one.
    /// Call before deleting errors in DB: the final turn holds this key when recording errors.
    pub(crate) fn mark_resumed(&self, member_id: i64) {
        crate::lock_or_recover(&self.resumed_at, "resumed_at").insert(member_id, Instant::now());
        crate::lock_or_recover(&self.wake_now, "wake_now").insert(member_id);
    }

    /// Reopen the old version (#19): stop the running turn (if any), delete the wakeup and time errors
    /// I'll try again, keep the session id: the next turn is running `--resume` (Claude) or
    /// `--conversation` (Antigravity) so the agent remembers what he's doing.
    /// Only the agent that the Strix has unlocked can reopen.
    pub(crate) fn resume_agent(&self, member_id: i64) -> Result<()> {
        let (m, launched) = {
            let conn = self.conn();
            let m = member_by_id(&conn, member_id)?;
            let launched: bool = conn.query_row(
                "SELECT launched_by_hub FROM members WHERE id = ?1",
                [member_id],
                |r| r.get(0),
            )?;
            (m, launched)
        };
        ensure_in_room(&m)?;
        if !launched {
            bail!(
                "{} was not launched by Strix and cannot be restarted",
                m.label
            );
        }
        self.stop_agent(member_id);
        self.mark_resumed(member_id);
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        let n = tx.execute(
            "UPDATE members SET status = 'waiting', pid = NULL, wake_after = NULL, wake_error = NULL
             WHERE id = ?1 AND status != 'removed'",
            [member_id],
        )?;
        if n == 0 {
            bail!("{} has left the room", m.label);
        }
        let session: Option<String> = tx.query_row(
            "SELECT cli_session_id FROM members WHERE id = ?1",
            [member_id],
            |r| r.get(0),
        )?;
        let text = if session.is_some() {
            format!("{} restarted and resumed the previous session.", m.label)
        } else {
            format!(
                "{} restarted with a new session because there was no previous session.",
                m.label
            )
        };
        let msg = insert_event(&tx, m.room_id, &text)?;
        // Wake up the agent with this line, let it run
        // a turn and keep going even when there's no messages waiting.
        tx.execute(
            "INSERT OR IGNORE INTO inbox(member_id, message_id, wake) VALUES (?1, ?2, 1)",
            params![member_id, msg],
        )?;
        retry::restart_failed(&tx, m.room_id, member_id)?;
        let mut woken = quota::clear_after_recovery(&tx, m.room_id, member_id)?;
        tx.commit()?;
        drop(conn);
        woken.push(member_id);
        self.wake(&woken);
        Ok(())
    }
}

fn ensure_in_room(member: &Member) -> Result<()> {
    if member.status == MemberStatus::Removed {
        bail!("{} has left the room", member.label);
    }
    Ok(())
}

/// Restart's DB recording: new session, debug and waiting schedule.
/// (or no turn at all).
fn restart_in(conn: &rusqlite::Connection, member_id: i64) -> Result<Vec<i64>> {
    let m = member_by_id(conn, member_id)?;
    // The member can leave between the first check and this transaction.
    ensure_in_room(&m)?;
    let app: String =
        conn.query_row("SELECT app FROM members WHERE id = ?1", [member_id], |r| {
            r.get(0)
        })?;
    let session = Provider::restart_session(&app);
    let n = conn.execute(
        "UPDATE members SET status = 'waiting', pid = NULL, wake_after = NULL, wake_error = NULL
         WHERE id = ?1 AND launched_by_hub = 1",
        [member_id],
    )?;
    if n > 0 {
        start_fresh_session(conn, member_id, session.as_deref())?;
        discard_session_handoff(conn, member_id)?;
        discard_continue_notices(conn, member_id)?;
        retry::restart_failed(conn, m.room_id, member_id)?;
    }
    insert_event(
        conn,
        m.room_id,
        &format!("{} restarted with a new session.", m.label),
    )?;
    if n > 0 {
        quota::clear_after_recovery(conn, m.room_id, member_id)
    } else {
        Ok(Vec::new())
    }
}

fn discard_compacted_session_handoff(conn: &rusqlite::Connection, member_id: i64) -> Result<()> {
    // Rollover also reduces usage. Keep its handoff until the new session reads the briefing.
    let deleted = conn.execute(
        "DELETE FROM member_handoffs WHERE member_id = ?1 AND EXISTS (
            SELECT 1 FROM members WHERE id = ?1
                AND read_upto_msg_id IS NOT NULL AND summary_seen_version >= 0
        )",
        [member_id],
    )?;
    if deleted != 0 {
        tracing::debug!(target: super::LOG_TARGET, member = member_id, "Discarded session handoff after usage dropped");
    }
    Ok(())
}

fn discard_session_handoff(conn: &rusqlite::Connection, member_id: i64) -> Result<()> {
    let deleted = conn.execute(
        "DELETE FROM member_handoffs WHERE member_id = ?1",
        [member_id],
    )?;
    if deleted != 0 {
        tracing::debug!(target: super::LOG_TARGET, member = member_id, "Discarded stale session handoff");
    }
    Ok(())
}

/// Set the new CLI session ID, or clear it when the provider chooses the ID.
/// Reset `session_tokens` to zero, `summary_seen_version` to -1, and
/// `read_upto_msg_id` to NULL to request a full briefing.
/// Keep `session_context_window` for the same model and preserve any handoff.
/// Manual Restart discards the handoff separately.
fn start_fresh_session(
    conn: &rusqlite::Connection,
    member_id: i64,
    session: Option<&str>,
) -> Result<()> {
    conn.execute(
        "UPDATE members SET cli_session_id = ?2, session_tokens = 0, summary_seen_version = -1,
                read_upto_msg_id = NULL
         WHERE id = ?1",
        params![member_id, session],
    )?;
    Ok(())
}

pub(super) fn handoff_due(tokens: i64, limit: i64) -> bool {
    tokens < limit && i128::from(tokens) * 100 >= i128::from(limit) * 85
}

fn session_usage(
    conn: &rusqlite::Connection,
    member_id: i64,
    limit_for: impl FnOnce(Option<i64>) -> i64,
) -> Result<(i64, i64)> {
    let (tokens, window) = conn.query_row(
        "SELECT session_tokens, session_context_window FROM members WHERE id = ?1",
        [member_id],
        |row| Ok((row.get::<_, i64>(0)?, row.get(1)?)),
    )?;
    Ok((tokens, limit_for(window)))
}

fn check_current_session(conn: &rusqlite::Connection, job: &AgentJob) -> Result<()> {
    let current = conn.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM members WHERE id = ?1 AND status != 'removed' AND cli_session_id IS ?2
         )",
        params![job.member_id, job.session],
        |row| row.get::<_, bool>(0),
    )?;
    if !current {
        bail!("The agent session changed before replacement");
    }
    Ok(())
}

fn replace_large_session(
    conn: &rusqlite::Connection,
    job: &AgentJob,
    session: Option<&str>,
    tokens: i64,
) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    check_current_session(&tx, job)?;
    start_fresh_session(&tx, job.member_id, session)?;
    let member = member_by_id(&tx, job.member_id)?;
    insert_event(
        &tx,
        member.room_id,
        &format!(
            "{} started a new session because the previous one grew to about {}k tokens. Strix restored context from the room.",
            job.label,
            tokens / 1000
        ),
    )?;
    tx.commit()?;
    Ok(())
}

/// Point the project's Strix agents at its new folder. Agents in a separate worktree, and every
/// agent of a room with a work folder of its own, keep theirs. A Claude session is stored per
/// working directory, so every moved agent starts a new
/// CLI session; it keeps its handoff, and the full briefing tells it where it is now.
pub(crate) fn move_project_agents(
    conn: &rusqlite::Connection,
    project_id: i64,
    old: &str,
    new: &str,
) -> Result<()> {
    let moved: Vec<(i64, String)> = conn
        .prepare(
            "SELECT m.id, m.app FROM members m JOIN rooms r ON r.id = m.room_id
             WHERE r.project_id = ?1 AND r.folder IS NULL AND m.folder = ?2
               AND m.launched_by_hub = 1",
        )?
        .query_map(params![project_id, old], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (id, app) in moved {
        conn.execute(
            "UPDATE members SET folder = ?2 WHERE id = ?1",
            params![id, new],
        )?;
        start_fresh_session(conn, id, Provider::restart_session(&app).as_deref())?;
    }
    Ok(())
}
