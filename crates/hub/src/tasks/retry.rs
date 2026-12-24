//! Automatic retries of turns that fail. A task or a member stops after [`MAX_TURN_ATTEMPTS`]
//! failed turns in a row, and the room is told what the user can do.
use crate::hub::MessageKind;
use anyhow::Result;
use rusqlite::{Connection, params};

use super::{
    dispatch::{deliver_assignment, release_waiting_retry},
    status::report_plan_again,
};
use crate::hub::{insert_event, insert_message};

/// Turns that may fail in a row before Strix stops retrying them by itself.
pub(crate) const MAX_TURN_ATTEMPTS: u32 = 3;

/// A task whose turn failed.
pub(super) struct FailedTask<'a> {
    pub(super) room: i64,
    pub(super) member: i64,
    pub(super) member_label: &'a str,
    pub(super) task: i64,
    pub(super) title: &'a str,
    pub(super) note: &'a str,
}

/// What happens after a failed task turn.
pub(super) struct Retry {
    /// Members to wake after the commit.
    pub(super) woken: Vec<i64>,
    /// The attempts are used up and the room was told so just now.
    pub(super) stopped: bool,
}

/// Count the failure, then wake the assignee again or stop. The scheduler delays the next turn.
pub(super) fn after_failure(conn: &Connection, failed: &FailedTask<'_>) -> Result<Retry> {
    let failures: u32 = conn.query_row(
        "UPDATE tasks SET turn_failures = turn_failures + 1 WHERE id = ?1 RETURNING turn_failures",
        [failed.task],
        |r| r.get(0),
    )?;
    if failures >= MAX_TURN_ATTEMPTS {
        // A Hub restart can add attempts for a message nobody read. Do not repeat the notice.
        let stopped = failures == MAX_TURN_ATTEMPTS;
        if stopped {
            report_plan_again(conn, failed.task)?;
            insert_event(
                conn,
                failed.room,
                &format!(
                    "Task #{} stopped after {MAX_TURN_ATTEMPTS} failed attempts: {}. Fix the cause, then choose Retry on the task or Resume for {}.",
                    failed.task,
                    failed.note.trim_end_matches('.'),
                    failed.member_label
                ),
            )?;
        }
        tracing::info!(target: super::LOG_TARGET, room = failed.room, member = failed.member,
            task = failed.task, failures, "Stopped retrying a failed task");
        release_waiting_retry(conn, failed.room, failed.member, failed.task)?;
        return Ok(Retry {
            woken: Vec::new(),
            stopped,
        });
    }
    let next = failures + 1;
    let woken = wake_assignee(
        conn,
        failed,
        &format!("Attempt {next} of {MAX_TURN_ATTEMPTS}."),
    )?;
    Ok(Retry {
        woken,
        stopped: false,
    })
}

/// Ask the assignee to continue, unless an unread message for the task will wake it anyway.
fn wake_assignee(conn: &Connection, failed: &FailedTask<'_>, attempt: &str) -> Result<Vec<i64>> {
    if has_unread_wake(conn, failed.task, failed.member)? {
        return Ok(Vec::new());
    }
    let body = format!(
        "Retrying task #{} for @{}: {}. {attempt} The last turn failed, so check for partial changes before continuing.",
        failed.task, failed.member_label, failed.title
    );
    let message = insert_message(
        conn,
        failed.room,
        None,
        MessageKind::Event,
        &body,
        None,
        Some(failed.task),
    )?;
    deliver_assignment(conn, failed.room, message, failed.member)
}

pub(super) fn has_unread_wake(conn: &Connection, task: i64, member: i64) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM inbox i JOIN messages m ON m.id = i.message_id
         WHERE i.member_id = ?2 AND i.wake = 1 AND i.delivered_at IS NULL AND m.task_id = ?1)",
        params![task, member],
        |r| r.get(0),
    )?)
}

/// A turn of the task ended without failing, or the user chose Retry.
pub(super) fn clear(conn: &Connection, task: i64) -> Result<()> {
    conn.execute(
        "UPDATE tasks SET turn_failures = 0 WHERE id = ?1 AND turn_failures <> 0",
        [task],
    )?;
    Ok(())
}

/// A user message or decision wakes these members. Tasks they have yet to read start a new count.
pub(crate) fn clear_unread(conn: &Connection, members: &[i64]) -> Result<()> {
    for member in members {
        conn.execute(
            "UPDATE tasks SET turn_failures = 0
             WHERE member_id = ?1 AND turn_failures <> 0 AND id IN (
                 SELECT m.task_id FROM inbox i JOIN messages m ON m.id = i.message_id
                 WHERE i.member_id = ?1 AND i.wake = 1 AND i.delivered_at IS NULL)",
            [member],
        )?;
    }
    Ok(())
}

/// Resume or Restart: start the member's failed tasks again with a new count.
pub(crate) fn restart_failed(conn: &Connection, room: i64, member: i64) -> Result<Vec<i64>> {
    let failed: Vec<(i64, String, String)> = conn
        .prepare(
            "UPDATE tasks SET turn_failures = 0 WHERE member_id = ?1 AND status = 'failed'
             RETURNING id, title, (SELECT label FROM members WHERE id = ?1)",
        )?
        .query_map([member], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut woken = Vec::new();
    for (task, title, member_label) in &failed {
        let task = FailedTask {
            room,
            member,
            member_label,
            task: *task,
            title,
            note: "",
        };
        woken.extend(wake_assignee(conn, &task, "")?);
    }
    Ok(woken)
}
