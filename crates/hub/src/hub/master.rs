//! Moving the Master role away from a member that reached its usage limit, with the work that
//! waits for the Master.

use crate::hub::MessageKind;
use std::collections::HashSet;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};

use super::{Hub, TurnStart, deliver, insert_event, insert_message};
use crate::agents::{discard_continue_notices, reopen_read_requests};
use crate::tasks::{LEGACY_PLAN_REPORT_PREFIX, PLAN_REPORT_PREFIX};

/// A limit that resets later than this exhausts a member. A shorter one is waited out.
const SHORT_LIMIT_SECS: i64 = 15 * 60;

const EXHAUSTED: &str = "COALESCE(quota_until, 0) > unixepoch() + ?2
     OR COALESCE(exhausted_until, 0) > unixepoch()";

/// The marks of a running turn that tell which messages it had in view.
pub(crate) struct TurnMarks {
    wakes: Vec<i64>,
    message_mark: i64,
    plan_mark: i64,
}

impl TurnMarks {
    /// The wake messages the turn started with.
    pub(crate) fn wakes(&self) -> &[i64] {
        &self.wakes
    }

    fn from_turn(turn: &TurnStart) -> Self {
        Self {
            wakes: turn.wakes.clone(),
            message_mark: turn.message_mark,
            plan_mark: turn.plan_mark,
        }
    }
}

/// What a check of an exhausted Master did.
enum Handoff {
    NotNeeded,
    NoCandidate { label: String },
    Moved { old: i64, woken: Vec<i64> },
}

/// A message that waits for the exhausted Master.
struct Waiting {
    message: i64,
    attempted: bool,
    plan: Option<i64>,
}

impl Hub {
    /// The marks of the member's running turn. Call it before locking the database.
    pub(crate) fn turn_marks(&self, member_id: i64) -> Option<TurnMarks> {
        crate::lock_or_recover(&self.active_turns, "active_turns")
            .get(&member_id)
            .map(TurnMarks::from_turn)
    }

    /// Move the Master role in every open room whose Master is exhausted and has a successor. This
    /// covers the changes that no failed turn reports: a member joins, leaves or resumes, a quota
    /// resets, or the Hub restarts.
    pub(crate) fn check_exhausted_masters(&self) -> Result<()> {
        let stopped = self.stopped_members();
        let mut woken = Vec::new();
        {
            let conn = self.conn();
            let rooms: Vec<(i64, i64)> = conn
                .prepare_cached(
                    "SELECT r.id, m.id FROM rooms r JOIN members m ON m.id = r.master_member_id
                     WHERE r.status = 'open'
                       AND (COALESCE(m.quota_until, 0) > unixepoch() + ?1
                            OR COALESCE(m.exhausted_until, 0) > unixepoch())",
                )?
                .query_map([SHORT_LIMIT_SECS], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (room, master) in rooms {
                let tx = conn.unchecked_transaction()?;
                if self.is_mode_restarting(master) {
                    reopen_read_requests(&tx, master)?;
                }
                let handoff = move_master(&tx, room, &stopped)?;
                tx.commit()?;
                if let Handoff::Moved { old, woken: moved } = handoff {
                    self.forget_write_requests(old);
                    self.forget_mode_restart(old);
                    woken.extend(moved);
                }
            }
        }
        if !woken.is_empty() {
            self.wake_for_user(&woken);
        }
        Ok(())
    }
}

/// Whether the member is out of quota for longer than the Hub waits.
pub(crate) fn is_exhausted(conn: &Connection, member_id: i64) -> Result<bool> {
    Ok(conn.query_row(
        &format!("SELECT {EXHAUSTED} FROM members WHERE id = ?1"),
        params![member_id, SHORT_LIMIT_SECS],
        |r| r.get(0),
    )?)
}

/// When an exhausted member can be used again, for the user who picks it.
pub(crate) fn limit_hint(conn: &Connection, member_id: i64) -> Result<String> {
    let minutes: Option<i64> = conn.query_row(
        "SELECT CASE WHEN quota_until > unixepoch() THEN (quota_until - unixepoch() + 59) / 60 END
         FROM members WHERE id = ?1",
        [member_id],
        |r| r.get(0),
    )?;
    Ok(match minutes {
        Some(minutes) => format!("Its limit resets in {minutes} minutes."),
        None => "Resume it to try it again.".to_owned(),
    })
}

/// A turn of `member_id` failed. Record a usage limit and what the turn had taken. Call it before
/// the read requests go back to pending and their marks are cleared. Returns whether this failure
/// is what exhausted the member.
pub(crate) fn record_failed_turn(
    conn: &Connection,
    member_id: i64,
    error: &str,
    marks: Option<&TurnMarks>,
) -> Result<bool> {
    let Some(room_id) = conn
        .query_row(
            "SELECT room_id FROM members WHERE id = ?1 AND status != 'removed'",
            [member_id],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
    else {
        return Ok(false);
    };
    let was_exhausted = is_exhausted(conn, member_id)?;
    crate::tasks::quota::record_failure(conn, room_id, member_id, error)?;
    let exhausted = is_exhausted(conn, member_id)?;
    let Some(marks) = marks else {
        return Ok(exhausted && !was_exhausted);
    };
    let wakes = serde_json::to_string(&marks.wakes)?;
    record_attempt(conn, room_id, member_id, &wakes, marks.plan_mark)?;
    let is_master: bool = conn.query_row(
        "SELECT master_member_id IS ?2 FROM rooms WHERE id = ?1",
        params![room_id, member_id],
        |r| r.get(0),
    )?;
    if is_master && exhausted {
        reopen_read_messages(conn, member_id, &wakes, marks.message_mark)?;
    }
    Ok(exhausted && !was_exhausted)
}

/// After a failed turn: hand the role on when the failed member is an exhausted Master. Returns
/// the members to wake when the role moved.
pub(crate) fn hand_off_after_failure(
    conn: &Connection,
    member_id: i64,
    newly_exhausted: bool,
    stopped: &HashSet<i64>,
) -> Result<Option<Vec<i64>>> {
    let Some(room_id) = conn
        .query_row(
            "SELECT id FROM rooms WHERE master_member_id = ?1",
            [member_id],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
    else {
        return Ok(None);
    };
    match move_master(conn, room_id, stopped)? {
        Handoff::Moved { woken, .. } => Ok(Some(woken)),
        // Said once for each exhausted period, not on every retry.
        Handoff::NoCandidate { label } if newly_exhausted => {
            insert_event(
                conn,
                room_id,
                &format!(
                    "@{label} reached its usage limit and no other agent can take the Master role. The role moves when one can."
                ),
            )?;
            Ok(None)
        }
        Handoff::NoCandidate { .. } | Handoff::NotNeeded => Ok(None),
    }
}

/// Remember which user requests a failed turn had taken, and the plan it created for them.
fn record_attempt(
    conn: &Connection,
    room_id: i64,
    member_id: i64,
    wakes: &str,
    plan_mark: i64,
) -> Result<()> {
    conn.execute(
        "INSERT INTO attempted_requests(message_id, plan_id)
         SELECT i.message_id,
                (SELECT max(id) FROM plans WHERE room_id = ?1 AND id > ?4)
         FROM inbox i JOIN messages msg ON msg.id = i.message_id
         WHERE i.member_id = ?2 AND msg.member_id IS NULL AND msg.kind = 'chat'
           AND (i.turn_read_mark IS NOT NULL
                OR i.message_id IN (SELECT value FROM json_each(?3)))
         ON CONFLICT(message_id) DO UPDATE SET plan_id = COALESCE(plan_id, excluded.plan_id)",
        params![room_id, member_id, wakes, plan_mark],
    )?;
    Ok(())
}

/// Plan reports and agent messages carry no read mark. Make the ones the turn had in view pending
/// again, so they can move with the role. User requests go back through their read marks.
fn reopen_read_messages(
    conn: &Connection,
    member_id: i64,
    wakes: &str,
    message_mark: i64,
) -> Result<()> {
    conn.execute(
        "UPDATE inbox SET delivered_at = NULL
         WHERE member_id = ?1 AND wake = 1 AND delivered_at IS NOT NULL
           AND (message_id > ?3 OR message_id IN (SELECT value FROM json_each(?2)))
           AND EXISTS (
               SELECT 1 FROM messages msg WHERE msg.id = inbox.message_id
                 AND (msg.member_id IS NOT NULL
                      OR (msg.kind = 'event'
                          AND (instr(msg.body, ?4) = 1 OR instr(msg.body, ?5) = 1))))",
        params![
            member_id,
            wakes,
            message_mark,
            PLAN_REPORT_PREFIX,
            LEGACY_PLAN_REPORT_PREFIX
        ],
    )?;
    Ok(())
}

/// Move the role of one room when its Master is exhausted. The new Master is a Strix-launched
/// member that is not out of quota or stopped, with the `Planning` label first.
fn move_master(conn: &Connection, room_id: i64, stopped: &HashSet<i64>) -> Result<Handoff> {
    let Some((old, old_label)) = conn
        .query_row(
            "SELECT m.id, m.label FROM rooms r JOIN members m ON m.id = r.master_member_id
             WHERE r.id = ?1 AND r.status = 'open' AND m.status != 'removed'",
            [room_id],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
    else {
        return Ok(Handoff::NotNeeded);
    };
    if !is_exhausted(conn, old)? {
        return Ok(Handoff::NotNeeded);
    }
    let candidates: Vec<(i64, String)> = conn
        .prepare(
            "SELECT m.id, m.label FROM members m
             WHERE m.room_id = ?1 AND m.id != ?2 AND m.launched_by_hub = 1
               AND m.status != 'removed'
               AND COALESCE(m.quota_until, 0) <= unixepoch()
               AND COALESCE(m.exhausted_until, 0) <= unixepoch()
             ORDER BY EXISTS(
                 SELECT 1 FROM member_labels ml JOIN labels l ON l.id = ml.label_id
                 WHERE ml.member_id = m.id AND l.name = 'Planning') DESC, m.id",
        )?
        .query_map(params![room_id, old], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let Some((new, new_label)) = candidates.into_iter().find(|(id, _)| !stopped.contains(id))
    else {
        return Ok(Handoff::NoCandidate { label: old_label });
    };
    conn.execute(
        "UPDATE rooms SET master_member_id = ?3 WHERE id = ?1 AND master_member_id = ?2",
        params![room_id, old, new],
    )?;
    conn.execute(
        "UPDATE members SET summary_seen_version = -1 WHERE room_id = ?1 AND status != 'removed'",
        [room_id],
    )?;
    let waiting = waiting_for_master(conn, old, new)?;
    let mut notes = String::new();
    for item in &waiting {
        forward(conn, old, new, item)?;
        notes.push_str(&item.note());
    }
    // The user requests of a stopped turn moved too, so nothing is left to continue.
    discard_continue_notices(conn, old)?;
    crate::permissions::expire_room_permissions(conn, old)?;
    let body = format!("@{old_label} reached its usage limit. @{new_label} is now Master.{notes}");
    let message = insert_message(conn, room_id, None, MessageKind::Event, &body, None, None)?;
    let has_work = !waiting.is_empty();
    let woken = deliver(conn, room_id, None, message, |m| m.id == new && has_work)?;
    tracing::info!(target: super::LOG_TARGET, room = room_id, previous_member = old,
        member = new, forwarded = waiting.len(), "Moved the Master role after a usage limit");
    Ok(Handoff::Moved { old, woken })
}

/// What only the Master would act on: user requests that woke nobody else, plan reports, and
/// messages of other agents. An answer about the old Master's own task stays with the task.
fn waiting_for_master(conn: &Connection, old: i64, new: i64) -> Result<Vec<Waiting>> {
    Ok(conn
        .prepare(
            "SELECT i.message_id, a.message_id IS NOT NULL, a.plan_id
             FROM inbox i JOIN messages msg ON msg.id = i.message_id
             LEFT JOIN attempted_requests a ON a.message_id = i.message_id
             WHERE i.member_id = ?1 AND i.wake = 1 AND i.delivered_at IS NULL
               AND (
                   (msg.member_id IS NULL AND msg.kind = 'chat' AND msg.task_id IS NULL
                    AND NOT EXISTS (
                        SELECT 1 FROM inbox other JOIN members om ON om.id = other.member_id
                        WHERE other.message_id = i.message_id AND other.member_id != ?1
                          AND other.wake = 1 AND om.status != 'removed'))
                   OR (msg.member_id IS NULL AND msg.kind = 'event'
                       AND (instr(msg.body, ?3) = 1 OR instr(msg.body, ?4) = 1))
                   OR (msg.member_id IS NOT NULL AND msg.member_id != ?2
                       AND NOT EXISTS (
                           SELECT 1 FROM tasks t WHERE t.id = msg.task_id AND t.member_id = ?1)))
             ORDER BY i.message_id",
        )?
        .query_map(
            params![old, new, PLAN_REPORT_PREFIX, LEGACY_PLAN_REPORT_PREFIX],
            |r| {
                Ok(Waiting {
                    message: r.get(0)?,
                    attempted: r.get(1)?,
                    plan: r.get(2)?,
                })
            },
        )?
        .collect::<rusqlite::Result<_>>()?)
}

/// Take the wake from the old Master and give it to the new one. A request that already has a plan
/// is not sent again as new work.
fn forward(conn: &Connection, old: i64, new: i64, item: &Waiting) -> Result<()> {
    conn.execute(
        "UPDATE inbox SET wake = 0, delivered_at = unixepoch(), turn_read_mark = NULL
         WHERE member_id = ?1 AND message_id = ?2",
        params![old, item.message],
    )?;
    if item.plan.is_none() {
        conn.execute(
            "INSERT INTO inbox(member_id, message_id, wake, delivered_at, turn_read_mark)
             VALUES (?1, ?2, 1, NULL, NULL)
             ON CONFLICT(member_id, message_id) DO UPDATE
             SET wake = 1, delivered_at = NULL, turn_read_mark = NULL",
            params![new, item.message],
        )?;
    }
    Ok(())
}

impl Waiting {
    /// What the new Master has to know before it acts on the message.
    fn note(&self) -> String {
        match (self.plan, self.attempted) {
            (Some(plan), _) => format!(
                " Plan #{plan} already covers request #{}, so do not create it again.",
                self.message
            ),
            (None, true) => format!(
                " Request #{} may be partly done: check before repeating work.",
                self.message
            ),
            (None, false) => String::new(),
        }
    }
}
