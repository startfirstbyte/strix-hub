//! Turn access on top of the label rules, and the requests of a user that need a write turn.
//!
//! A turn that answers a user chat message starts read-only, so it does not wait for the writer
//! lock. When the request needs a file change or a command, the agent calls `hub_request_write`,
//! and the Hub runs the request again as a write turn. `Hub::write_requests` holds the member and
//! message of each such request in memory, until the Master role moves off that member.
//!
//! The inbox marks of the requests that such a turn takes are negative, so a restart before the
//! turn ends redelivers them instead of reporting them as interrupted.

use anyhow::{Result, bail, ensure};
use rusqlite::{Connection, params};

use super::providers::agy_project_starts_programs;
use super::scheduler::ReadRequests;
use super::{AgentJob, Provider, TurnAccess};
use crate::hub::{Hub, TurnStart};

/// What an agent is told when a tool refuses it in a turn that can request write access.
pub(crate) const REQUEST_WRITE_HINT: &str = "This turn is read-only. Call hub_request_write(member_key, reason), then end the turn. The Hub runs the request again with write access.";

const REQUEST_REFUSED: &str = "This turn cannot request write access.";

impl TurnStart {
    /// A read-only turn that a user chat message woke can ask for write access.
    pub(crate) fn can_request_write(&self) -> bool {
        self.access == Some(TurnAccess::Read) && self.woken_by_user
    }

    /// A chat turn that the label rules let write and that started read-only instead.
    fn is_read_first(&self) -> bool {
        self.can_request_write() && self.exec_task_id.is_none()
    }
}

/// Whether a turn that the label rules let write starts read-only instead.
fn reads_first(job: &AgentJob, turn: &TurnStart) -> bool {
    turn.exec_task_id.is_none()
        && turn.woken_by_user
        && !turn.woken_by_grant
        && !turn.woken_to_continue
        // agy starts the project's own programs outside the deny list of a read turn.
        && !(job.provider == Provider::Antigravity && agy_project_starts_programs(&job.folder))
}

impl Hub {
    /// Start a chat turn read-only, or give a turn with a write request write access. `turn`
    /// holds the access of the label rules. Admission calls this before it decides on the
    /// writer lock, the slot and Full access, so the turn and its job cannot differ.
    pub(super) fn set_admitted_access(&self, job: &mut AgentJob, turn: &mut TurnStart) {
        let Some(labeled) = turn.access else {
            return;
        };
        let requested = self.has_write_request(job.member_id, &turn.wakes);
        let reads_first = labeled == TurnAccess::Write && reads_first(job, turn);
        // A write request counts where the turn would otherwise start read-only for the user.
        let access =
            if requested && (reads_first || labeled == TurnAccess::Read && turn.woken_by_user) {
                tracing::info!(
                    target: super::LOG_TARGET,
                    room = job.room_id,
                    member = job.member_id,
                    "Turn writes for a write request"
                );
                TurnAccess::Write
            } else if reads_first {
                tracing::info!(
                    target: super::LOG_TARGET,
                    room = job.room_id,
                    member = job.member_id,
                    "Chat turn starts read-only"
                );
                TurnAccess::Read
            } else {
                labeled
            };
        turn.access = Some(access);
        job.turn_access = Some(access);
        job.can_write = access.can_write();
        job.can_request_write = turn.can_request_write();
    }

    fn has_write_request(&self, member_id: i64, messages: &[i64]) -> bool {
        let requests = crate::lock_or_recover(&self.write_requests, "write_requests");
        messages
            .iter()
            .any(|&message| requests.contains(&(member_id, message)))
    }

    /// MCP tool `hub_request_write`: mark the running turn, so that the Hub runs its user
    /// requests again with write access once it succeeds.
    ///
    /// # Errors
    ///
    /// Fails for a blank reason, for a turn that cannot request write access, and for a Master
    /// that already created a plan in this turn: the second run would plan the same work again.
    pub(crate) fn request_write(&self, key: &str, reason: &str) -> Result<String> {
        let member = self.member(key)?;
        ensure!(
            !reason.trim().is_empty(),
            "Say why the request needs write access."
        );
        let conn = self.conn();
        let mut turns = crate::lock_or_recover(&self.active_turns, "active_turns");
        let Some(turn) = turns
            .get_mut(&member.id)
            .filter(|turn| turn.can_request_write())
        else {
            bail!(REQUEST_REFUSED);
        };
        let planned: bool = member.is_master
            && conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM plans WHERE room_id = ?1 AND id > ?2)",
                params![member.room_id, turn.plan_mark],
                |row| row.get(0),
            )?;
        ensure!(!planned, REQUEST_REFUSED);
        keep_for_rerun(&conn, member.id)?;
        if !turn.write_requested {
            turn.write_requested = true;
            tracing::info!(
                target: super::LOG_TARGET,
                room = member.room_id,
                member = member.id,
                "Agent turn requested write access"
            );
        }
        Ok("Write access requested. Change nothing now. Say what you will do, then end this turn. The Hub runs this request again with write access.".into())
    }

    /// Refuse a plan from a turn that asked to write: its request runs again, and that run would
    /// plan the same work twice. Call it under the database lock, which `request_write` takes too.
    ///
    /// # Errors
    ///
    /// Fails after `hub_request_write` in the running turn.
    pub(crate) fn ensure_may_plan(&self, member_id: i64) -> Result<()> {
        ensure!(
            !self.asked_to_write(member_id),
            "This request runs again with write access. Create the plan in that turn."
        );
        Ok(())
    }

    fn asked_to_write(&self, member_id: i64) -> bool {
        crate::lock_or_recover(&self.active_turns, "active_turns")
            .get(&member_id)
            .is_some_and(|turn| turn.write_requested)
    }

    /// Keep the requests the running turn has taken, when it asked to write. Call it in the
    /// transaction that marks them delivered.
    pub(crate) fn keep_requests_to_rerun(&self, conn: &Connection, member_id: i64) -> Result<()> {
        if self.asked_to_write(member_id) {
            keep_for_rerun(conn, member_id)?;
        }
        Ok(())
    }

    /// Hand a read-first turn whose read profile cannot start to a write turn, as such a chat
    /// turn ran before. Returns whether the running turn was read-first.
    pub(super) fn write_instead_of_reading_first(&self, member_id: i64) -> bool {
        let mut turns = crate::lock_or_recover(&self.active_turns, "active_turns");
        let Some(turn) = turns
            .get_mut(&member_id)
            .filter(|turn| turn.is_read_first())
        else {
            return false;
        };
        turn.write_requested = true;
        true
    }

    /// Whether `hub_request_write` is open to the member's running turn.
    pub(crate) fn turn_can_request_write(&self, member_id: i64) -> bool {
        crate::lock_or_recover(&self.active_turns, "active_turns")
            .get(&member_id)
            .is_some_and(TurnStart::can_request_write)
    }

    /// `refusal`, with the way to write when the member's running turn can request it.
    pub(crate) fn write_refusal(&self, member_id: i64, refusal: &str) -> String {
        if self.turn_can_request_write(member_id) {
            format!("{refusal} {REQUEST_WRITE_HINT}")
        } else {
            refusal.to_owned()
        }
    }

    /// What becomes of the requests of a turn that ended without being stopped. Call it while the
    /// turn is still active.
    pub(super) fn ended_turn_requests(&self, member_id: i64, failed: bool) -> ReadRequests {
        let turns = crate::lock_or_recover(&self.active_turns, "active_turns");
        let turn = turns.get(&member_id);
        if failed {
            // The retry writes, so it waits for the writer lock as it did before reading first.
            if turn.is_some_and(TurnStart::is_read_first) {
                ReadRequests::RedeliverToWrite
            } else {
                ReadRequests::Redeliver
            }
        } else if turn.is_some_and(|turn| turn.write_requested) {
            ReadRequests::RunAgainToWrite
        } else {
            ReadRequests::ReportUnanswered
        }
    }

    /// Drop the write requests of a member that lost the Master role. The role can come back to it
    /// with the same message, which it then reads first again.
    pub(crate) fn forget_write_requests(&self, member_id: i64) {
        crate::lock_or_recover(&self.write_requests, "write_requests")
            .retain(|&(member, _)| member != member_id);
    }

    /// Keep the write requests of one process run. Call it under the database lock, so admission
    /// cannot read the redelivered messages without them.
    pub(crate) fn record_write_requests(&self, member_id: i64, messages: &[i64]) {
        crate::lock_or_recover(&self.write_requests, "write_requests")
            .extend(messages.iter().map(|&message| (member_id, message)));
    }
}

/// Turn the read marks of the member's requests negative.
fn keep_for_rerun(conn: &Connection, member_id: i64) -> Result<()> {
    conn.execute(
        "UPDATE inbox SET turn_read_mark = -turn_read_mark
         WHERE member_id = ?1 AND turn_read_mark > 0",
        [member_id],
    )?;
    Ok(())
}

/// At Hub start: make the requests that an unfinished turn kept pending again.
pub(super) fn redeliver_kept_requests(conn: &Connection) -> Result<()> {
    conn.execute(
        "UPDATE inbox SET delivered_at = NULL, turn_read_mark = NULL
         WHERE turn_read_mark < 0
           AND EXISTS (SELECT 1 FROM members m
                       WHERE m.id = inbox.member_id AND m.status != 'removed')",
        [],
    )?;
    Ok(())
}

/// The user chat messages that a finished turn had in view: those it was woken by, and those it
/// read. Call it before the read marks are cleared.
pub(super) fn handled_user_requests(
    conn: &Connection,
    member_id: i64,
    wakes: &[i64],
) -> Result<Vec<i64>> {
    let wakes = serde_json::to_string(wakes)?;
    let messages = conn
        .prepare(
            "SELECT i.message_id FROM inbox i JOIN messages msg ON msg.id = i.message_id
             WHERE i.member_id = ?1 AND msg.member_id IS NULL AND msg.kind = 'chat'
               AND (i.turn_read_mark IS NOT NULL
                    OR i.message_id IN (SELECT value FROM json_each(?2)))",
        )?
        .query_map(params![member_id, wakes], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(messages)
}
