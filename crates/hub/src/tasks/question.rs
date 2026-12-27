//! The reply in which a task asked the user. A reply that asks is not stored under its task
//! (`messages.task_id` is null), so the turn that asked keeps its message id in `settings`.

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};

const KEY_PREFIX: &str = "task_question:";

/// Keeps `message_id` as the question of the task, if the task now waits for the user's answer.
/// A completion held by a gate or a review is not a question, so it is left out.
pub(super) fn remember(
    conn: &Connection,
    room_id: i64,
    member_id: i64,
    task_id: i64,
    message_id: i64,
) -> Result<()> {
    let saved = conn.execute(
        "INSERT INTO settings(key, value)
         SELECT ?1 || t.id, json_object('message_id', ?3, 'note', t.note) FROM tasks t
         WHERE t.id = ?2 AND t.status = 'running' AND t.waiting_on = 'user'
           AND NOT EXISTS(SELECT 1 FROM harness_completions c WHERE c.task_id = t.id)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![KEY_PREFIX, task_id, message_id],
    )?;
    if saved > 0 {
        tracing::debug!(
            target: super::LOG_TARGET,
            room = room_id,
            member = member_id,
            task = task_id,
            message_id,
            "Saved the question of a task"
        );
    }
    Ok(())
}

/// The id and full body of the kept reply, unless the task's note has changed since or the reply
/// is not from the task's assignee in this room.
pub(super) fn reply(
    conn: &Connection,
    room_id: i64,
    member_id: i64,
    task_id: i64,
    note: Option<&str>,
) -> Result<Option<(i64, String)>> {
    Ok(conn
        .query_row(
            "SELECT m.id, m.body
             FROM (SELECT CASE WHEN json_valid(value) THEN value END AS value
                   FROM settings WHERE key = ?1 || ?2) s
             JOIN messages m ON m.id = json_extract(s.value, '$.message_id')
             WHERE json_extract(s.value, '$.note') IS ?3 AND m.member_id = ?4 AND m.room_id = ?5",
            params![KEY_PREFIX, task_id, note, member_id, room_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

/// `settings` rows do not cascade from a room, so deleting one removes its kept questions here.
pub(crate) fn forget_room(conn: &Connection, room_id: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM settings WHERE key IN (
             SELECT ?1 || t.id FROM tasks t JOIN plans p ON p.id = t.plan_id WHERE p.room_id = ?2)",
        params![KEY_PREFIX, room_id],
    )?;
    Ok(())
}
