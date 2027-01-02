use super::session::session_rollover_limit_for;
use super::write_request::{handled_user_requests, redeliver_kept_requests};
use super::{AgentEngine, AgentJob, MAX_READ_TURNS, MAX_WRITE_TURNS, TICK, run_agent_turn};
use crate::hub::answer::{SendNowBlock, send_now_block};
use crate::hub::{Hub, TurnMarks, TurnStart, inbox_mark_in, insert_event, member_by_id};
use crate::permissions::RoomPermissionMode;
use crate::projects::git;
use crate::tasks::retry::MAX_TURN_ATTEMPTS;
use crate::tasks::{TaskTurnOutcome, WaitReason, record_member_wait, record_task_wait};
use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

pub(crate) fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// `Hub::retry_until` of a member whose automatic attempts are used up.
const RETRY_STOPPED: i64 = i64::MAX;

const FAILED: TurnResult = TurnResult::Failed {
    stop_reported: false,
};

/// Why a saved request has not started. The UI mirrors these in `src/lib/api/rooms.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum QueueReason {
    Quota,
    Stopped,
    Retry,
    Busy,
    Working,
    Queued,
}

impl QueueReason {
    /// The first reason that applies: a hold on the member outranks a run that is in the way.
    /// `retry_until` is the member's unexpired entry in `Hub::retry_until`.
    fn of(quota_reset: Option<i64>, retry_until: Option<i64>, busy: bool, working: bool) -> Self {
        match (quota_reset, retry_until, busy, working) {
            (Some(_), ..) => Self::Quota,
            (None, Some(RETRY_STOPPED), ..) => Self::Stopped,
            (None, Some(_), ..) => Self::Retry,
            (None, None, true, _) => Self::Busy,
            (None, None, false, true) => Self::Working,
            (None, None, false, false) => Self::Queued,
        }
    }
}

/// One undelivered user request, as `queued_requests_in` reads it.
struct QueuedRow {
    member_id: i64,
    label: String,
    message_id: i64,
    body: String,
    working: bool,
    quota_reset: Option<i64>,
    app: String,
    task_waits: bool,
    replied: bool,
    folder: Option<String>,
}

impl QueuedRow {
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            member_id: row.get(0)?,
            label: row.get(1)?,
            message_id: row.get(2)?,
            body: row.get(3)?,
            working: row.get(4)?,
            quota_reset: row.get(5)?,
            app: row.get(6)?,
            task_waits: row.get(7)?,
            replied: row.get(8)?,
            folder: row.get(9)?,
        })
    }
}

/// A saved user request that has not started yet, with the reason it waits.
#[derive(Debug, serde::Serialize)]
pub(crate) struct QueuedRequest {
    pub(crate) member_id: i64,
    pub(crate) label: String,
    pub(crate) reason: QueueReason,
    /// When the member's quota resets, in Unix seconds. Set only for `quota`.
    pub(crate) retry_at: Option<i64>,
    pub(crate) message_id: i64,
    pub(crate) preview: String,
    /// Offer **Send now**: the message can be answered and the member has no run.
    pub(crate) send_now: bool,
    /// An answer run is replying to this message.
    pub(crate) answering: bool,
    /// An answer run replied, and the message still waits for a turn.
    pub(crate) replied: bool,
    /// The name of the other room whose write turn this message waits for.
    pub(crate) blocked_room: Option<String>,
    #[serde(skip)]
    pub(crate) block: Option<SendNowBlock>,
}

/// What becomes of the user requests that a finished turn has read.
pub(crate) enum ReadRequests {
    /// The turn succeeded: post a notice for each request that got no reply.
    ReportUnanswered,
    /// The turn failed, or the user restarted or resumed the agent: the requests wake it again.
    Redeliver,
    /// The turn succeeded after `hub_request_write`: the requests wake it again to write.
    RunAgainToWrite,
    /// A read-first turn failed: the requests wake it again, and that turn writes.
    RedeliverToWrite,
    /// The turn was stopped for good.
    Drop,
}

impl Hub {
    pub(crate) fn finish_agent_turn(
        &self,
        member_id: i64,
        error: Option<&str>,
        requests: ReadRequests,
    ) -> Result<()> {
        // Both take their own lock, so read them before the database one.
        let marks = self.turn_marks(member_id);
        let stopped = self.stopped_members();
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let newly_exhausted = match error {
            Some(error) => crate::hub::record_failed_turn(&tx, member_id, error, marks.as_ref())?,
            None => false,
        };
        let succeeded = matches!(
            requests,
            ReadRequests::ReportUnanswered | ReadRequests::RunAgainToWrite
        );
        let to_write = match requests {
            ReadRequests::RunAgainToWrite | ReadRequests::RedeliverToWrite => {
                let wakes = marks.as_ref().map_or(&[][..], TurnMarks::wakes);
                handled_user_requests(&tx, member_id, wakes)?
            }
            ReadRequests::ReportUnanswered | ReadRequests::Redeliver | ReadRequests::Drop => {
                Vec::new()
            }
        };
        match requests {
            ReadRequests::ReportUnanswered => {
                report_unanswered_requests(&tx, Some(member_id), " finished without a reply.")?;
            }
            ReadRequests::Redeliver
            | ReadRequests::RunAgainToWrite
            | ReadRequests::RedeliverToWrite => {
                // A removed member can still have a draining turn. It gets no work back.
                tx.execute(
                    "UPDATE inbox SET delivered_at = NULL
                     WHERE member_id = ?1 AND turn_read_mark IS NOT NULL
                       AND EXISTS (SELECT 1 FROM members WHERE id = ?1 AND status != 'removed')",
                    [member_id],
                )?;
            }
            ReadRequests::Drop => {}
        }
        tx.execute(
            "UPDATE inbox SET turn_read_mark = NULL WHERE member_id = ?1 AND turn_read_mark IS NOT NULL",
            [member_id],
        )?;
        tx.execute(
            "UPDATE members SET status = 'waiting', pid = NULL, last_seen_at = unixepoch(),
                    wake_error = ?2
             WHERE id = ?1 AND status != 'removed'",
            params![member_id, error],
        )?;
        if succeeded {
            tx.execute(
                "UPDATE members SET exhausted_until = NULL WHERE id = ?1",
                [member_id],
            )?;
        }
        let handed_off = match error {
            Some(_) => {
                crate::hub::hand_off_after_failure(&tx, member_id, newly_exhausted, &stopped)?
            }
            None => None,
        };
        tx.commit()?;
        self.record_write_requests(member_id, &to_write);
        if handed_off.is_some() {
            self.forget_write_requests(member_id);
        }
        drop(conn);
        let woken = handed_off.unwrap_or_default();
        if !woken.is_empty() {
            self.wake_for_user(&woken);
        }
        Ok(())
    }

    /// Members whose automatic attempts are used up.
    pub(crate) fn stopped_members(&self) -> HashSet<i64> {
        crate::lock_or_recover(&self.retry_until, "retry_until")
            .iter()
            .filter(|(_, until)| **until == RETRY_STOPPED)
            .map(|(&member, _)| member)
            .collect()
    }

    /// When the next automatic attempt is due, by member, for those waiting out a failed turn.
    pub(crate) fn pending_retries(&self) -> HashMap<i64, i64> {
        let now = unix_now();
        crate::lock_or_recover(&self.retry_until, "retry_until")
            .iter()
            .filter(|(_, until)| **until > now && **until != RETRY_STOPPED)
            .map(|(&member, &until)| (member, until))
            .collect()
    }

    /// A cancelled or superseded turn must not replace the agent's error state.
    pub(crate) fn finish_turn_since(
        &self,
        member_id: i64,
        started: Instant,
        cancelled: bool,
        error: Option<String>,
    ) -> Result<Option<String>> {
        let resumed = crate::lock_or_recover(&self.resumed_at, "resumed_at");
        let reopened = resumed.get(&member_id).is_some_and(|t| *t >= started);
        let stopped = cancelled || reopened;
        let error = error.filter(|_| !stopped);
        let requests = if reopened {
            ReadRequests::Redeliver
        } else if stopped {
            ReadRequests::Drop
        } else {
            self.ended_turn_requests(member_id, error.is_some())
        };
        self.finish_agent_turn(member_id, error.as_deref(), requests)?;
        Ok(error)
    }

    /// Revoking Full access stops the turn, so its messages must not start it again in the
    /// room's mode and repeat partial work. Restart and Resume still redo them.
    fn settle_stopped_full_access_turn(&self, job: &AgentJob, started: Instant, turn: &TurnStart) {
        let member_id = job.member_id;
        let reopened = crate::lock_or_recover(&self.resumed_at, "resumed_at")
            .get(&member_id)
            .is_some_and(|at| *at >= started);
        if reopened {
            return;
        }
        let notice = format!(
            "Full access was revoked and the running turn stopped. Check for partial changes, then send @{} a new message to continue.",
            job.label
        );
        let settled = self
            .settle_inbox(member_id, turn)
            .and_then(|()| self.agent_event(member_id, &notice));
        if let Err(e) = settled {
            tracing::warn!(target: super::LOG_TARGET, "Agent #{member_id}: could not settle the stopped turn: {e}");
        }
    }

    /// Recover active requests before the scheduler admits new turns.
    pub(crate) fn reset_interrupted_turns(&self) -> Result<usize> {
        let count = {
            let mut conn = self.conn();
            let tx = conn.transaction()?;
            // Before the report, which is for requests that no other turn runs again.
            redeliver_kept_requests(&tx)?;
            // Publish once, even if startup is interrupted again. Never replay external writes.
            tx.execute(
                "INSERT INTO messages(room_id, kind, body)
                 SELECT m.room_id, 'event', m.label || ' was interrupted by a Hub restart. ' ||
                    CASE WHEN EXISTS (
                        SELECT 1 FROM permission_requests p
                        WHERE p.member_id=m.id AND p.status='pending'
                          AND json_extract(p.input_json, '$.provider_approval') IS NOT 1
                          AND p.created_at >= unixepoch() - ?1
                    ) THEN 'Check the permission card before continuing. '
                    ELSE 'The operation outcome is unconfirmed. ' END ||
                    'Verify external changes before any authorized retry.'
                 FROM members m JOIN rooms r ON r.id=m.room_id
                 WHERE m.launched_by_hub=1 AND m.status='working'
                   AND m.app='antigravity' AND r.permission_mode='auto'",
                [crate::permissions::REQUEST_TTL_SECS],
            )?;
            report_unanswered_requests(&tx, None, " was interrupted by a Hub restart.")?;
            tx.execute(
                "UPDATE inbox SET turn_read_mark = NULL WHERE turn_read_mark IS NOT NULL",
                [],
            )?;
            let count = tx.execute(
                "UPDATE members SET status = 'waiting', pid = NULL
                 WHERE launched_by_hub = 1 AND status != 'removed' AND (status = 'working' OR pid IS NOT NULL)",
                [],
            )?;
            tx.commit()?;
            count
        };
        self.reset_interrupted_tasks()?;
        self.expire_provider_approvals(None)?;
        Ok(count)
    }

    /// Tell the room once that an agent's turn waits behind another writer, so the user knows
    /// the message was received and need not be resent.
    pub(crate) fn note_queued_turn(&self, member_id: i64, label: &str) {
        if !crate::lock_or_recover(&self.queued_notice, "queued_notice").insert(member_id) {
            return;
        }
        let text = format!(
            "{label} is waiting: another agent is editing the project. Pending requests are saved and run when that turn ends. No need to resend."
        );
        if let Err(e) = self.agent_event(member_id, &text) {
            crate::lock_or_recover(&self.queued_notice, "queued_notice").remove(&member_id);
            tracing::warn!(target: super::LOG_TARGET, "Could not post the queued notice: {e}");
        }
    }

    /// Keep the latest answer about who blocks the member, for its waiting messages.
    fn note_lock_holder(&self, member_id: i64, holder: Option<LockHolder>) {
        let mut blocked = crate::lock_or_recover(&self.blocked_by, "blocked_by");
        match holder {
            Some(LockHolder::Room(room)) => blocked.insert(member_id, room),
            Some(LockHolder::SameRoom) | None => blocked.remove(&member_id),
        };
    }

    /// The newest message in the member's inbox.
    fn inbox_mark(&self, member_id: i64) -> Result<i64> {
        inbox_mark_in(&self.conn(), member_id)
    }

    /// Whether new work newer than `inbox_mark` waits for the member. A message of the Hub about
    /// the member's own task that already failed is another attempt, not new work.
    fn has_new_work_after(&self, member_id: i64, inbox_mark: i64) -> Result<bool> {
        Ok(self.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM inbox i JOIN messages m ON m.id = i.message_id
             LEFT JOIN tasks t ON t.id = m.task_id AND t.member_id = i.member_id
             WHERE i.member_id = ?1 AND i.message_id > ?2 AND i.wake = 1 AND i.delivered_at IS NULL
               AND NOT (m.member_id IS NULL AND COALESCE(t.turn_failures, 0) > 0))",
            params![member_id, inbox_mark],
            |row| row.get(0),
        )?)
    }

    /// Tell the room that a member used up its automatic attempts and what the user can do.
    fn note_stopped_retries(&self, member_id: i64) {
        let result = {
            let conn = self.conn();
            member_by_id(&conn, member_id).and_then(|m| {
                let text = format!(
                    "{} stopped after {MAX_TURN_ATTEMPTS} failed attempts. Pending requests are saved. Fix the cause, then send it a message or choose Resume.",
                    m.label
                );
                insert_event(&conn, m.room_id, &text)
            })
        };
        if let Err(error) = result {
            tracing::warn!(target: super::LOG_TARGET, member = member_id, %error, "Could not post the stopped retry notice");
        }
    }

    /// User requests still waiting to be delivered, with the current wait reason.
    #[cfg(test)]
    pub(crate) fn queued_requests(&self, code: &str) -> Result<Vec<QueuedRequest>> {
        self.queued_requests_in(&self.conn(), code)
    }

    /// User requests still waiting to be delivered, read under the caller's connection lock.
    pub(crate) fn queued_requests_in(
        &self,
        conn: &rusqlite::Connection,
        code: &str,
    ) -> Result<Vec<QueuedRequest>> {
        let busy = crate::lock_or_recover(&self.queued_notice, "queued_notice").clone();
        let blocked = crate::lock_or_recover(&self.blocked_by, "blocked_by").clone();
        let now = unix_now();
        let answering = self.answering();
        let retry = {
            let mut map = crate::lock_or_recover(&self.retry_until, "retry_until");
            map.retain(|_, until| *until > now);
            map.clone()
        };
        let mut stmt = conn.prepare(
            "SELECT m.id, m.label, msg.id, msg.body,
                    (m.status = 'working' OR m.pid IS NOT NULL),
                    CASE WHEN m.quota_until > unixepoch() THEN m.quota_until END, m.app,
                    EXISTS(SELECT 1 FROM tasks t WHERE t.member_id = m.id
                           AND t.status = 'running' AND t.waiting_on = 'user'),
                    EXISTS(SELECT 1 FROM messages a WHERE a.reply_to_id = msg.id
                           AND a.member_id = m.id AND a.from_answer_run = 1),
                    m.folder
             FROM members m JOIN rooms r ON r.id = m.room_id
             JOIN inbox i ON i.member_id = m.id JOIN messages msg ON msg.id = i.message_id
             WHERE r.code = ?1 AND r.status = 'open' AND m.launched_by_hub = 1
               AND m.status IN ('waiting','offline','working') AND i.wake = 1 AND i.delivered_at IS NULL
               AND msg.member_id IS NULL AND msg.kind = 'chat'
             ORDER BY msg.id, m.id",
        )?;
        let rows = stmt.query_map([code], QueuedRow::from_row)?;
        let mut out = vec![];
        for row in rows {
            let row = row?;
            let reason = QueueReason::of(
                row.quota_reset,
                retry.get(&row.member_id).copied(),
                busy.contains(&row.member_id),
                row.working,
            );
            let preview = row
                .body
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or_default()
                .chars()
                .take(120)
                .collect();
            let block = send_now_block(
                reason,
                &row.app,
                row.folder.as_deref(),
                row.task_waits,
                row.replied,
            );
            let run = answering.get(&row.member_id);
            // Only a writer lock wait has a room to name.
            let blocked_room = match blocked
                .get(&row.member_id)
                .filter(|_| reason == QueueReason::Busy)
            {
                Some(&room) => conn
                    .query_row("SELECT name FROM rooms WHERE id = ?1", [room], |r| r.get(0))
                    .optional()?,
                None => None,
            };
            out.push(QueuedRequest {
                member_id: row.member_id,
                label: row.label,
                reason,
                retry_at: row.quota_reset,
                message_id: row.message_id,
                preview,
                send_now: block.is_none() && run.is_none(),
                answering: run == Some(&row.message_id),
                replied: row.replied,
                blocked_room,
                block,
            });
        }
        Ok(out)
    }

    /// Enter the last answer of the starting turn at `started`, unless the turn is stopped or the person
    /// Reopened the agent after that mark.
    pub(super) fn post_reply_since(
        &self,
        member_id: i64,
        started: Instant,
        cancelled: bool,
        turn: &TurnStart,
        reply: &str,
    ) -> Result<Option<i64>> {
        let resumed = crate::lock_or_recover(&self.resumed_at, "resumed_at")
            .get(&member_id)
            .is_some_and(|t| *t >= started);
        if cancelled || resumed {
            return Ok(None);
        }
        self.post_turn_reply(member_id, turn, reply)
    }
}

impl Hub {
    /// After a turn, consider the prefixed messages to be delivered, even if the agent is not.
    /// hub_read: Avoid running around for a while.
    pub(super) fn settle_inbox(&self, member_id: i64, turn: &TurnStart) -> Result<()> {
        crate::tasks::settle_inbox_through(
            &self.conn(),
            member_id,
            turn.inbox_mark,
            None,
            Some(&turn.wakes),
        )
    }
}

/// Preserve the original request link. A reply addressed to a different message
/// cannot cover this request, while an unthreaded turn reply covers the batch.
pub(crate) fn report_unanswered_requests(
    conn: &rusqlite::Connection,
    member_id: Option<i64>,
    outcome: &str,
) -> Result<()> {
    conn.execute(
        "INSERT INTO messages(room_id, kind, reply_to_id, body)
         SELECT m.room_id, 'event', i.message_id,
                m.label || ?2 || ' Check for partial changes before retrying the request.'
         FROM inbox i JOIN members m ON m.id = i.member_id
         WHERE m.launched_by_hub = 1 AND m.status != 'removed'
           AND (?1 IS NULL OR m.id = ?1) AND i.turn_read_mark IS NOT NULL
           AND NOT EXISTS (
               SELECT 1 FROM messages a
               WHERE a.room_id = m.room_id AND a.member_id = m.id AND a.kind = 'chat'
                 AND a.from_answer_run = 0 AND a.id > i.message_id
                 AND (a.reply_to_id = i.message_id
                      OR (a.reply_to_id IS NULL AND a.id > abs(i.turn_read_mark)))
                 AND NOT EXISTS (SELECT 1 FROM attachments f WHERE f.message_id = a.id AND substr(a.body, 1, 5) = 'FILE ')
           )
         ORDER BY i.message_id, m.id",
        params![member_id, outcome],
    )?;
    Ok(())
}

/// Failed turns in a row of one member.
pub(super) struct Cooldown {
    failures: u32,
    pause: Pause,
}

/// What a member waits for after a failed turn.
enum Pause {
    /// The next automatic attempt.
    Until(tokio::time::Instant),
    /// The user, or a wake message that arrived after `inbox_mark`.
    Stopped { inbox_mark: i64 },
}

/// How a turn ended, for the retry count.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TurnResult {
    Ok,
    /// `stop_reported` means the room already knows that the attempts are used up.
    Failed {
        stop_reported: bool,
    },
}

/// Count a failed turn and wait 1, then 2 minutes before the next attempt. After
/// [`MAX_TURN_ATTEMPTS`] the member waits for a user message, a permission decision, Resume,
/// Restart, a task retry, or new work from the Hub or another agent.
/// A turn that started before the user reopened the agent does not count.
pub(super) fn note_turn_done(hub: &Hub, cooldown: &mut HashMap<i64, Cooldown>, done: &TurnDone) {
    let id = done.member_id;
    let resumed = crate::lock_or_recover(&hub.resumed_at, "resumed_at")
        .get(&id)
        .is_some_and(|t| *t >= done.started);
    let stop_reported = match done.result {
        TurnResult::Failed { stop_reported } if !resumed => stop_reported,
        TurnResult::Ok | TurnResult::Failed { .. } => {
            cooldown.remove(&id);
            crate::lock_or_recover(&hub.retry_until, "retry_until").remove(&id);
            return;
        }
    };
    // Admission already waits for a known quota reset. A second timer can
    // otherwise delay a reassigned task after a short quota window.
    match hub.conn().query_row(
        "SELECT quota_until IS NOT NULL FROM members WHERE id = ?1",
        [id],
        |row| row.get::<_, bool>(0),
    ) {
        Ok(true) => {
            cooldown.remove(&id);
            return;
        }
        Ok(false) => {}
        Err(error) => tracing::warn!(target: super::LOG_TARGET, member = id, %error,
            "Could not read provider quota for turn retry"),
    }
    let failures = cooldown.get(&id).map_or(0, |c| c.failures) + 1;
    let wait = (failures < MAX_TURN_ATTEMPTS)
        .then(|| Duration::from_secs(60 * 2u64.pow(failures.saturating_sub(1))));
    cooldown.insert(
        id,
        Cooldown {
            failures,
            pause: wait.map_or(
                Pause::Stopped {
                    inbox_mark: done.inbox_mark,
                },
                |wait| Pause::Until(tokio::time::Instant::now() + wait),
            ),
        },
    );
    let until = wait.map_or(RETRY_STOPPED, |wait| unix_now() + wait.as_secs() as i64);
    crate::lock_or_recover(&hub.retry_until, "retry_until").insert(id, until);
    if wait.is_none() && !stop_reported {
        hub.note_stopped_retries(id);
    }
}

/// The user just acted on the agent (message, Resume, Restart, task retry): forget its failed
/// attempts and let it run at once.
pub(super) fn apply_wake_now(hub: &Hub, cooldown: &mut HashMap<i64, Cooldown>) {
    for id in crate::lock_or_recover(&hub.wake_now, "wake_now").drain() {
        cooldown.remove(&id);
        crate::lock_or_recover(&hub.retry_until, "retry_until").remove(&id);
    }
}

/// Whether the member still has to wait. A stopped member that got new work starts a new count of
/// attempts, because nobody else would tell the room that the work is waiting.
fn is_paused(hub: &Hub, cooldown: &mut HashMap<i64, Cooldown>, id: i64) -> bool {
    let inbox_mark = match cooldown.get(&id).map(|c| &c.pause) {
        None => return false,
        Some(Pause::Until(until)) => return *until > tokio::time::Instant::now(),
        Some(Pause::Stopped { inbox_mark }) => *inbox_mark,
    };
    match hub.has_new_work_after(id, inbox_mark) {
        Ok(false) => true,
        Ok(true) => {
            cooldown.remove(&id);
            crate::lock_or_recover(&hub.retry_until, "retry_until").remove(&id);
            tracing::info!(target: super::LOG_TARGET, member = id, "New work restarts a stopped agent");
            false
        }
        Err(error) => {
            tracing::warn!(target: super::LOG_TARGET, member = id, %error, "Could not look for new work of a stopped agent");
            true
        }
    }
}

/// Admitted turns by member: the room, and whether the turn writes. Only the agent loop changes
/// it, so the writer lock and the turn slots are both read from here.
pub(crate) type RunningTurns = HashMap<i64, (i64, bool)>;

pub(super) fn should_defer_code_turn(job: &AgentJob, running: &RunningTurns) -> bool {
    requires_writer_lock(job)
        && running
            .iter()
            .any(|(&mid, &(rid, locked))| mid != job.member_id && rid == job.room_id && locked)
}

/// The turn that holds the writer lock a job needs.
#[derive(Clone, Copy)]
enum LockHolder {
    SameRoom,
    /// A room that writes in the same Git working tree.
    Room(i64),
}

/// Who holds the writer lock that the job needs, if another turn does.
fn writer_lock_holder(
    conn: &rusqlite::Connection,
    job: &AgentJob,
    running: &RunningTurns,
) -> Result<Option<LockHolder>> {
    if !requires_writer_lock(job) {
        return Ok(None);
    }
    if should_defer_code_turn(job, running) {
        return Ok(Some(LockHolder::SameRoom));
    }
    if crate::hub::is_general(conn, job.room_id)? {
        return Ok(None);
    }
    let Some(tree) = git::working_tree(&job.folder) else {
        return Ok(None);
    };
    for (&member, &(room, writes)) in running {
        if !writes || room == job.room_id || crate::hub::is_general(conn, room)? {
            continue;
        }
        let folder = conn
            .query_row(
                "SELECT folder FROM members WHERE id = ?1",
                [member],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten();
        if folder
            .is_some_and(|folder| git::working_tree(Path::new(&folder)).as_ref() == Some(&tree))
        {
            return Ok(Some(LockHolder::Room(room)));
        }
    }
    Ok(None)
}

fn has_free_slot(running: &RunningTurns, writes: bool) -> bool {
    let limit = if writes {
        MAX_WRITE_TURNS
    } else {
        MAX_READ_TURNS
    };
    running.values().filter(|(_, w)| *w == writes).count() < limit
}

fn requires_writer_lock(job: &AgentJob) -> bool {
    job.turn_access
        .is_some_and(|access| access.requires_writer_lock(job.provider))
}

pub(crate) fn label_turn_access(
    conn: &rusqlite::Connection,
    job: &AgentJob,
    turn: &TurnStart,
) -> Result<Option<super::TurnAccess>> {
    use super::TurnAccess;
    let Some(task) = turn.exec_task_id else {
        // A granted permission is useless on a read-only turn, so the retry turn may write. So may
        // the turn that continues a stopped write turn.
        let writes = turn.woken_by_user || turn.woken_by_grant || turn.woken_to_continue;
        return Ok(Some(if writes {
            TurnAccess::Write
        } else {
            TurnAccess::Read
        }));
    };
    let writes = conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM tasks t JOIN labels l ON l.id = t.label_id
            WHERE t.id = ?1 AND t.member_id = ?2
              AND t.status IN ('queued','running','failed')
              AND (l.writes_code = 1 OR (l.builtin = 1 AND l.name IN ('Testing','Design')))
        )",
        params![task, job.member_id],
        |row| row.get::<_, bool>(0),
    )?;
    Ok(Some(if writes {
        TurnAccess::Write
    } else {
        TurnAccess::Read
    }))
}

/// Admit the member's next turn, or return `None` and leave its messages in the inbox.
/// Settings, access, the writer lock and the slot are decided under one database lock, so
/// nothing can change between the decision and the registration of the turn.
pub(crate) fn admit_agent_turn(
    hub: &Hub,
    running: &mut RunningTurns,
    member_id: i64,
    cancel: &CancellationToken,
) -> Result<Option<(AgentJob, TurnStart)>> {
    if hub.memory_low() {
        record_member_wait(&hub.conn(), member_id, WaitReason::Memory);
        hub.note_memory_hold_for(member_id);
        return Ok(None);
    }
    // Capture the job and inbox under the same lock as mode changes and user follow-ups.
    let conn = hub.conn();
    // Restart, Resume and room deletion can stop the turn while it waits for the lock.
    if cancel.is_cancelled() {
        return Ok(None);
    }
    let Some(mut job) = Hub::agent_job_from_db(&conn, member_id)? else {
        return Ok(None);
    };
    let quota_active = conn.query_row(
        "SELECT COALESCE(quota_until > unixepoch(), 0) FROM members WHERE id = ?1",
        [member_id],
        |row| row.get::<_, bool>(0),
    )?;
    if quota_active {
        record_member_wait(&conn, member_id, WaitReason::Quota);
        return Ok(None);
    }
    let mut turn =
        Hub::capture_turn_start(&conn, member_id, Some(job.room_id), job.permission_mode)?;
    turn.access = label_turn_access(&conn, &job, &turn)?;
    hub.set_admitted_access(&mut job, &mut turn);
    hub.ensure_room_scratch(&conn, job.room_id)?;
    let holder = writer_lock_holder(&conn, &job, running)?;
    hub.note_lock_holder(member_id, holder);
    if holder.is_some() {
        if let Some(task) = turn.exec_task_id {
            record_task_wait(&conn, task, WaitReason::WriterLock);
        }
        drop(conn);
        hub.note_queued_turn(member_id, &job.label);
        return Ok(None);
    }
    let writes = requires_writer_lock(&job);
    if !has_free_slot(running, writes) {
        tracing::debug!(target: super::LOG_TARGET, room = job.room_id, member = member_id, writes,
            "Agent turn waits for a free slot");
        return Ok(None);
    }
    if let Err(error) =
        Hub::roll_large_session_with_limit(&conn, &mut job, session_rollover_limit_for)
    {
        tracing::warn!(target: super::LOG_TARGET, "{}: could not start a new session: {error}", job.label);
    }
    if hub.begin_full_access_turn(&job, cancel) {
        job.permission_mode = Some(RoomPermissionMode::FullAccess);
        turn.permission_mode = job.permission_mode;
    }
    if let Err(error) = hub.register_turn(&conn, member_id, &turn) {
        hub.finish_full_access_turn(&job);
        return Err(error);
    }
    running.insert(member_id, (job.room_id, writes));
    crate::lock_or_recover(&hub.queued_notice, "queued_notice").remove(&member_id);
    Ok(Some((job, turn)))
}

/// How long shutdown waits for the processes of running turns to end.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(3);

/// The end of a turn, as the agent loop needs it.
#[derive(Clone, Copy)]
pub(super) struct TurnDone {
    pub(super) member_id: i64,
    pub(super) result: TurnResult,
    pub(super) started: Instant,
    /// The newest inbox message when the turn started. Later ones are new work.
    pub(super) inbox_mark: i64,
}

/// Reports the end of a turn to the agent loop. A turn that panics counts as failed, so it
/// cannot keep its slot and the writer lock of its room.
struct DoneSignal {
    tx: UnboundedSender<TurnDone>,
    done: TurnDone,
}

impl Drop for DoneSignal {
    fn drop(&mut self) {
        // rules-check: allow rust-7-discarded-result the scheduler can already have stopped at shutdown
        let _ = self.tx.send(self.done);
    }
}

fn handle_done_turn(
    hub: &Hub,
    running: &mut RunningTurns,
    cooldown: &mut HashMap<i64, Cooldown>,
    done: &TurnDone,
) {
    running.remove(&done.member_id);
    note_turn_done(hub, cooldown, done);
}

/// Release the members whose quota has reset, then move the role of a Master that is still out.
fn apply_quota_changes(hub: &Hub) {
    if let Err(error) = hub.dispatch_expired_quotas() {
        tracing::warn!(target: super::LOG_TARGET, %error, "Could not dispatch after quota reset");
    }
    if let Err(error) = hub.check_exhausted_masters() {
        tracing::warn!(target: super::LOG_TARGET, %error, "Could not check for an exhausted Master");
    }
}

/// Start the turns that can run now, then wait until something can change that: a wake, a
/// finished turn, or the next tick. The tick covers quota resets, retry waits and message
/// batches. A turn that must wait only stays in the inbox, so it never wakes the loop itself.
///
/// Cancelling `ct` stops every running turn. The loop returns once their processes have ended,
/// or after [`SHUTDOWN_WAIT`].
pub async fn agent_loop(hub: Arc<Hub>, eng: AgentEngine, ct: CancellationToken) {
    let mut running = RunningTurns::new();
    let mut cooldown: HashMap<i64, Cooldown> = HashMap::new();
    let (done_tx, mut done_rx) = tokio::sync::mpsc::unbounded_channel::<TurnDone>();
    loop {
        while let Ok(done) = done_rx.try_recv() {
            handle_done_turn(&hub, &mut running, &mut cooldown, &done);
        }
        // An answer run is not a turn: it takes no slot and waits for no lock.
        super::answer::start_queued(&hub, &eng);
        // After reading the turn result: the delayed report failure does not reset the delayed wait.
        apply_wake_now(&hub, &mut cooldown);
        apply_quota_changes(&hub);
        // Also reports the recovery when no turn is waiting.
        hub.memory_low();
        if !ct.is_cancelled() {
            start_ready_turns(&hub, &eng, &mut running, &mut cooldown, &done_tx, &ct);
        }
        tokio::select! {
            biased;
            _ = ct.cancelled() => break,
            Some(done) = done_rx.recv() => {
                handle_done_turn(&hub, &mut running, &mut cooldown, &done);
            }
            _ = hub.scheduler_wake.notified() => {}
            _ = tokio::time::sleep(TICK) => {}
        }
    }
    hub.cancel_answer_runs();
    wait_for_turns(&mut running, &mut done_rx).await;
}

/// Wait until the processes of stopped turns have ended, for at most [`SHUTDOWN_WAIT`].
async fn wait_for_turns(running: &mut RunningTurns, done_rx: &mut UnboundedReceiver<TurnDone>) {
    let deadline = tokio::time::Instant::now() + SHUTDOWN_WAIT;
    while !running.is_empty() {
        match tokio::time::timeout_at(deadline, done_rx.recv()).await {
            Ok(Some(done)) => running.remove(&done.member_id),
            Ok(None) | Err(_) => {
                tracing::warn!(target: super::LOG_TARGET, turns = running.len(), "Agent turns did not stop before shutdown");
                break;
            }
        };
    }
}

fn start_ready_turns(
    hub: &Arc<Hub>,
    eng: &AgentEngine,
    running: &mut RunningTurns,
    cooldown: &mut HashMap<i64, Cooldown>,
    done_tx: &UnboundedSender<TurnDone>,
    shutdown: &CancellationToken,
) {
    let ids = match hub.agents_with_work() {
        Ok(ids) => ids,
        Err(error) => {
            // Keep `queued_notice`: an unknown inbox must not repeat the notice later.
            tracing::warn!(target: super::LOG_TARGET, %error, "Could not read agents with pending messages");
            return;
        }
    };
    // An agent that stopped waiting (stopped, removed, nothing pending) may be told again later.
    crate::lock_or_recover(&hub.queued_notice, "queued_notice").retain(|id| ids.contains(id));
    for id in ids {
        if !running.contains_key(&id) && !is_paused(hub, cooldown, id) {
            start_turn(hub, eng, running, cooldown, done_tx, shutdown, id);
        }
    }
}

fn start_turn(
    hub: &Arc<Hub>,
    eng: &AgentEngine,
    running: &mut RunningTurns,
    cooldown: &mut HashMap<i64, Cooldown>,
    done_tx: &UnboundedSender<TurnDone>,
    shutdown: &CancellationToken,
    id: i64,
) {
    let started = Instant::now();
    // Registered before admission, so a stop or a room deletion right after it finds the turn.
    let cancel = shutdown.child_token();
    crate::lock_or_recover(&hub.agent_runs, "agent_runs").insert(id, cancel.clone());
    let exited = CancellationToken::new();
    crate::lock_or_recover(&hub.turn_exits, "turn_exits").insert(id, exited.clone());
    let exit_guard = exited.drop_guard();
    let (mut job, turn) = match admit_agent_turn(hub, running, id, &cancel) {
        Ok(Some(admitted)) => admitted,
        Ok(None) => {
            crate::lock_or_recover(&hub.agent_runs, "agent_runs").remove(&id);
            return;
        }
        Err(error) => {
            tracing::warn!(target: super::LOG_TARGET, "Agent #{id}: could not read turn settings: {error}");
            crate::lock_or_recover(&hub.agent_runs, "agent_runs").remove(&id);
            let inbox_mark = hub.inbox_mark(id).unwrap_or_else(|error| {
                tracing::warn!(target: super::LOG_TARGET, member = id, %error, "Could not read the inbox of a failed turn");
                i64::MAX
            });
            let done = TurnDone {
                member_id: id,
                result: FAILED,
                started,
                inbox_mark,
            };
            note_turn_done(hub, cooldown, &done);
            return;
        }
    };
    let mut signal = DoneSignal {
        tx: done_tx.clone(),
        done: TurnDone {
            member_id: id,
            result: FAILED,
            started,
            inbox_mark: turn.inbox_mark,
        },
    };
    let (hub, eng, shutdown) = (hub.clone(), eng.clone(), shutdown.clone());
    tokio::spawn(async move {
        // Signals the end of this task, however it ends.
        let _exit_guard = exit_guard;
        // Keep turn fields available when RUST_LOG is set to warn.
        let span = tracing::warn_span!(target: super::LOG_TARGET,
            "agent_turn",
            provider = job.provider.app(),
            room = job.room_id,
            member = id,
            task = turn
                .exec_task_id
                .or(turn.inherited_task_id)
                .or(turn.task_id)
        );
        async {
            let rules_before = hub.max_rule_id().unwrap_or(i64::MAX);
            hub.load_turn_rules(&mut job);
            let cancelled = cancel.clone();
            let result = run_agent_turn(&hub, &eng, &job, cancel).await;
            // Leave the turn recorded as running. The next start reports the interruption and
            // recovers its task, as after a crash, and no error reaches the room now.
            if result.is_err() && shutdown.is_cancelled() {
                return;
            }
            signal.done.result = finish_scheduled_turn(
                &hub,
                &job,
                &turn,
                started,
                &cancelled,
                rules_before,
                &result,
            );
            drop(signal);
        }
        .instrument(span)
        .await;
    });
}

fn finish_scheduled_turn(
    hub: &Hub,
    job: &AgentJob,
    turn: &TurnStart,
    started: Instant,
    cancelled: &CancellationToken,
    rules_before: i64,
    result: &Result<Option<String>>,
) -> TurnResult {
    let id = job.member_id;
    hub.begin_settling(job);
    // The process is over: no one gets the right answer in the middle of the turn.
    hub.drop_prompt_waits(id);
    settle_turn_inbox(hub, job, turn, started, cancelled, result.is_ok());
    // Signal before change of state: interface drop the "doing" line when the message is already there.
    let reply = result.as_ref().ok().and_then(|o| o.as_deref()).map(|body| {
        let message_id = match hub.post_reply_since(
            id,
            started,
            cancelled.is_cancelled(),
            turn,
            body,
        ) {
            Ok(message_id) => message_id,
            Err(e) => {
                tracing::warn!(target: super::LOG_TARGET, "{}: could not post the response: {e}", job.label);
                None
            }
        };
        (body, message_id)
    });
    notify_new_rules(hub, job, rules_before);
    crate::lock_or_recover(&hub.agent_runs, "agent_runs").remove(&id);
    // Stopped (Restart, Resume, deleted from room) or the user reopened the agent
    // after the turn started: no wake-up error, no reversal of the next
    // turn. `resumed_at` value only holds in `finish_turn_since` (until the error is
    // recorded); `settle_task_turn` automatically reads `resumed_at` to see if the turn has stopped.
    let error = result.as_ref().err().map(|e| e.to_string());
    let err = match hub.finish_turn_since(id, started, cancelled.is_cancelled(), error.clone()) {
        Ok(err) => err,
        Err(error) => {
            tracing::warn!(target: super::LOG_TARGET, %error, "Could not finish agent turn");
            None
        }
    };
    let task = match hub.settle_task_turn(
        id,
        started,
        cancelled.is_cancelled(),
        turn,
        reply,
        error.as_deref(),
    ) {
        Ok(outcome) => outcome,
        Err(e) => {
            tracing::warn!(target: super::LOG_TARGET, error = %e, "Could not settle agent task");
            TaskTurnOutcome::Settled
        }
    };
    let failed = err.is_some();
    if let Some(e) = err {
        report_turn_failure(hub, job, &e, result.as_ref().err());
    }
    match task {
        TaskTurnOutcome::Failed { stop_reported } => TurnResult::Failed { stop_reported },
        TaskTurnOutcome::Settled if failed => FAILED,
        TaskTurnOutcome::Settled => TurnResult::Ok,
    }
}

fn report_turn_failure(hub: &Hub, job: &AgentJob, e: &str, cause: Option<&anyhow::Error>) {
    // Provider errors can echo prompts and command arguments.
    let io_kind = cause
        .and_then(|error| error.downcast_ref::<std::io::Error>())
        .map(std::io::Error::kind);
    let sqlite_code = cause
        .and_then(|error| error.downcast_ref::<rusqlite::Error>())
        .and_then(rusqlite::Error::sqlite_error)
        .map(|error| error.extended_code);
    tracing::warn!(target: super::LOG_TARGET,
        provider = job.provider.app(),
        ?io_kind,
        sqlite_code,
        "Agent turn failed"
    );
    if let Err(error) = hub.agent_event(job.member_id, &format!("{} could not run: {e}", job.label))
    {
        tracing::warn!(target: super::LOG_TARGET, %error, "Could not record turn failure event");
    }
}

fn settle_turn_inbox(
    hub: &Hub,
    job: &AgentJob,
    turn: &TurnStart,
    started: Instant,
    cancelled: &CancellationToken,
    succeeded: bool,
) {
    let id = job.member_id;
    // A stopped turn can still exit successfully. Its reply is discarded, so it delivers nothing.
    let reopened = crate::lock_or_recover(&hub.resumed_at, "resumed_at")
        .get(&id)
        .is_some_and(|at| *at >= started);
    if succeeded && !cancelled.is_cancelled() && !reopened {
        if let Err(error) = settle_succeeded_turn(hub, id, turn) {
            tracing::warn!(target: super::LOG_TARGET, %error, "Could not settle agent inbox");
        }
    } else if cancelled.is_cancelled()
        && job.permission_mode == Some(RoomPermissionMode::FullAccess)
    {
        hub.settle_stopped_full_access_turn(job, started, turn);
    }
}

/// Deliver what a successful turn had in view. One transaction, so that a Hub stop cannot leave a
/// request delivered that a write turn has to run again.
fn settle_succeeded_turn(hub: &Hub, member_id: i64, turn: &TurnStart) -> Result<()> {
    let conn = hub.conn();
    let tx = conn.unchecked_transaction()?;
    crate::tasks::settle_inbox_through(
        &tx,
        member_id,
        turn.inbox_mark,
        Some(turn.message_mark),
        Some(&turn.wakes),
    )?;
    hub.keep_requests_to_rerun(&tx, member_id)?;
    tx.commit()?;
    Ok(())
}

fn notify_new_rules(hub: &Hub, job: &AgentJob, rules_before: i64) {
    let id = job.member_id;
    // Interim approval permission for the agent to read the message (and then stop the message as instructed): call the next one.
    let loaded: Vec<i64> = job.turn_rules.iter().map(|r| r.id).collect();
    if let Err(error) = hub.notify_rules_granted_mid_turn(id, rules_before, &loaded) {
        tracing::warn!(target: super::LOG_TARGET, %error, "Could not notify agent of permission grants");
    }
}

#[cfg(test)]
mod tests;
