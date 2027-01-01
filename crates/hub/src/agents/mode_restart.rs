//! **Apply now**: stop a running write turn and continue it in the same CLI session, so that the
//! next turn takes the room's current permission mode.
//!
//! The flags `settling` and `mode_restart` live in the member's entry of `Hub::active_turns`. They
//! are written and read only under the database connection, and end with the turn.

use std::collections::HashMap;
use std::time::Instant;

use anyhow::{Result, ensure};
use rusqlite::{Connection, params};

use super::{AgentJob, TurnAccess};
use crate::hub::{Hub, MessageKind, TurnStart, insert_message};
use crate::permissions::RoomPermissionMode;
use crate::tasks::deliver_assignment;

/// How the notice that continues a stopped turn opens.
const NOTICE_OPENING: &str = "Turn stopped to apply a new permission mode.";

/// What the agent is told about the action that the stop interrupted.
pub(crate) const CHECK_LAST_ACTION: &str =
    "The last action may be incomplete, so check its result before repeating it.";

/// Whether an event of the Hub continues a turn that Apply now stopped.
pub(crate) fn is_continue_notice(body: &str) -> bool {
    body.starts_with(NOTICE_OPENING)
}

impl Hub {
    /// The member whose running write turn has another mode than `mode`, the room's current one.
    /// At most one write turn runs per room.
    pub(crate) fn outdated_mode_member(
        &self,
        conn: &Connection,
        room_id: i64,
        mode: Option<RoomPermissionMode>,
    ) -> Result<Option<i64>> {
        self.restartable_turn(conn, room_id, |turn| turn.permission_mode != mode)
    }

    /// Restart the room's outdated turn. Returns `false` when there is none. Changes no mode.
    ///
    /// # Errors
    ///
    /// Fails when the room's mode is Full access and the call is not `from_desktop`: an agent that
    /// reads the API token could otherwise move its own turn to Full access.
    pub(crate) fn apply_permission_mode(&self, code: &str, from_desktop: bool) -> Result<bool> {
        // Both locks are held to the end, so the old turn cannot settle and the next one cannot be
        // admitted before the cancel. `finish_turn_since` takes them in the same order.
        let mut resumed = crate::lock_or_recover(&self.resumed_at, "resumed_at");
        let conn = self.conn();
        let (room, access) = self.room_full_access_state_in(&conn, code)?;
        let mode = access.mode_of(&room);
        ensure!(
            mode != Some(RoomPermissionMode::FullAccess) || from_desktop,
            "Full access can only be applied from the Strix desktop app running this Hub"
        );
        let Some(member) = self.outdated_mode_member(&conn, room.id, mode)? else {
            return Ok(false);
        };
        self.mark_mode_restart(&mut resumed, member);
        self.cancel_running_turn(member);
        tracing::info!(target: super::LOG_TARGET, room = room.id, member, "Turn restarts to apply the permission mode");
        Ok(true)
    }

    /// Save Auto and end the Full access grant. A running Full access turn continues in Auto.
    pub(crate) fn continue_in_auto(&self, code: &str) -> Result<()> {
        // Held to the end, as in `apply_permission_mode`.
        let mut resumed = crate::lock_or_recover(&self.resumed_at, "resumed_at");
        let conn = self.conn();
        let room = Self::save_room_permission_mode(&conn, code, RoomPermissionMode::Auto)?;
        let member = self.restartable_turn(&conn, room, |turn| {
            turn.permission_mode == Some(RoomPermissionMode::FullAccess)
        })?;
        // Marked before the grant ends, because that cancels the turn.
        if let Some(member) = member {
            self.mark_mode_restart(&mut resumed, member);
            tracing::info!(target: super::LOG_TARGET, room, member, "Full access turn restarts in Auto");
        }
        self.revoke_room_full_access(room);
        if let Some(member) = member {
            self.cancel_running_turn(member);
        }
        Ok(())
    }

    /// The turn has ended and its result is being recorded. From here on, no mode change can
    /// cancel or restart it.
    pub(super) fn begin_settling(&self, job: &AgentJob) {
        let _conn = self.conn();
        if let Some(turn) =
            crate::lock_or_recover(&self.active_turns, "active_turns").get_mut(&job.member_id)
        {
            turn.settling = true;
        }
        self.finish_full_access_turn(job);
    }

    /// Whether Apply now stopped the member's running turn. Call it under the connection lock.
    pub(crate) fn is_mode_restarting(&self, member_id: i64) -> bool {
        crate::lock_or_recover(&self.active_turns, "active_turns")
            .get(&member_id)
            .is_some_and(|turn| turn.mode_restart)
    }

    /// Settle the stopped turn without a continue notice. Call it under the connection lock.
    pub(crate) fn forget_mode_restart(&self, member_id: i64) {
        if let Some(turn) =
            crate::lock_or_recover(&self.active_turns, "active_turns").get_mut(&member_id)
        {
            turn.mode_restart = false;
        }
    }

    /// The room's running write turn that `wanted` accepts and that is not ending already.
    fn restartable_turn(
        &self,
        conn: &Connection,
        room_id: i64,
        wanted: impl Fn(&TurnStart) -> bool,
    ) -> Result<Option<i64>> {
        let members: Vec<i64> = conn
            .prepare_cached(
                "SELECT m.id FROM members m JOIN rooms r ON r.id = m.room_id
                 WHERE r.id = ?1 AND r.status = 'open' AND m.status != 'removed'",
            )?
            .query_map([room_id], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let member = {
            let turns = crate::lock_or_recover(&self.active_turns, "active_turns");
            members.into_iter().find(|member| {
                turns.get(member).is_some_and(|turn| {
                    turn.access.is_some_and(TurnAccess::can_write)
                        && !turn.settling
                        && !turn.mode_restart
                        && wanted(turn)
                })
            })
        };
        let runs = crate::lock_or_recover(&self.agent_runs, "agent_runs");
        Ok(member.filter(|member| runs.get(member).is_some_and(|run| !run.is_cancelled())))
    }

    /// Reopens the member like Resume, but does not end its retry waits or clear a usage limit.
    fn mark_mode_restart(&self, resumed: &mut HashMap<i64, Instant>, member_id: i64) {
        if let Some(turn) =
            crate::lock_or_recover(&self.active_turns, "active_turns").get_mut(&member_id)
        {
            turn.mode_restart = true;
        }
        resumed.insert(member_id, Instant::now());
    }

    fn cancel_running_turn(&self, member_id: i64) {
        if let Some(run) = crate::lock_or_recover(&self.agent_runs, "agent_runs").get(&member_id) {
            run.cancel();
        }
    }
}

/// Wake the member alone to continue the turn that Apply now stopped. Returns whom to wake.
pub(crate) fn post_continue_notice(
    conn: &Connection,
    room_id: i64,
    member_id: i64,
    label: &str,
) -> Result<Vec<i64>> {
    let has_session: bool = conn.query_row(
        "SELECT cli_session_id IS NOT NULL FROM members WHERE id = ?1",
        [member_id],
        |row| row.get(0),
    )?;
    let session = if has_session {
        "in the same session"
    } else {
        "in a new session, because none was saved yet"
    };
    let body = format!("{NOTICE_OPENING} {label} continues {session}. {CHECK_LAST_ACTION}");
    let message = insert_message(conn, room_id, None, MessageKind::Event, &body, None, None)?;
    deliver_assignment(conn, room_id, message, member_id)
}

/// Mark the member's unread continue notices as delivered, so they start no turn.
pub(crate) fn discard_continue_notices(conn: &Connection, member_id: i64) -> Result<()> {
    conn.execute(
        "UPDATE inbox SET delivered_at = unixepoch()
         WHERE member_id = ?1 AND delivered_at IS NULL AND EXISTS (
             SELECT 1 FROM messages msg
             WHERE msg.id = inbox.message_id AND msg.member_id IS NULL AND msg.kind = 'event'
               AND instr(msg.body, ?2) = 1)",
        params![member_id, NOTICE_OPENING],
    )?;
    Ok(())
}

/// Make the user requests that a stopped turn had read pending again before the turn settles, so
/// that they can move with the Master role.
pub(crate) fn reopen_read_requests(conn: &Connection, member_id: i64) -> Result<()> {
    conn.execute(
        "UPDATE inbox SET delivered_at = NULL, turn_read_mark = NULL
         WHERE member_id = ?1 AND turn_read_mark IS NOT NULL",
        [member_id],
    )?;
    Ok(())
}
