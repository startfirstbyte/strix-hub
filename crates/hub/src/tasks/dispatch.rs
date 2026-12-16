use std::collections::HashSet;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};

use super::stage_history::{self, Stage, WaitReason};
use super::status::{self, Actor, Event, Target};
use super::{PLAN_REPORT_PREFIX, one_line};
use crate::hub::{deliver, insert_message};

/// Destroying the unfinished business line (`status NOT IN ('done','cancelled')`) depends on the business in `seeds`.
pub(super) fn cascade_cancel_dependents(
    conn: &Connection,
    room_id: i64,
    seeds: &[i64],
) -> Result<usize> {
    let mut queue: Vec<i64> = seeds.to_vec();
    let mut seen: HashSet<i64> = seeds.iter().copied().collect();
    let mut cancelled = 0usize;
    let mut dep_stmt = conn.prepare(
        "SELECT t.id FROM task_deps d
         JOIN tasks t ON t.id = d.task_id
         JOIN plans p ON p.id = t.plan_id
         WHERE p.room_id = ?1 AND d.depends_on = ?2 AND t.status NOT IN ('done', 'cancelled')",
    )?;
    while let Some(parent_id) = queue.pop() {
        let children: Vec<i64> = dep_stmt
            .query_map(params![room_id, parent_id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for cid in children {
            if seen.insert(cid) {
                cancelled +=
                    status::apply(conn, Target::Task(cid), Actor::Hub, Event::Cancel(None))?;
                queue.push(cid);
            }
        }
    }
    Ok(cancelled)
}

/// Prepare per-connection task state.
pub(crate) fn prepare_task_state(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS pending_results (
             task_id INTEGER NOT NULL UNIQUE,
             member_id INTEGER NOT NULL
          );
          CREATE TEMP VIEW IF NOT EXISTS pending_assignments AS
              SELECT t.id AS task_id, i.member_id, i.wake
              FROM inbox i
              JOIN messages msg ON msg.id = i.message_id
              JOIN tasks t ON t.id = msg.task_id AND t.member_id = i.member_id
              WHERE i.wake = 1 AND msg.kind = 'event'
                 AND i.delivered_at IS NULL AND t.status = 'queued';",
    )?;
    Ok(())
}

pub(crate) fn settle_inbox_through(conn: &Connection, member_id: i64, through: i64) -> Result<()> {
    conn.execute(
        "UPDATE inbox SET delivered_at = unixepoch()
         WHERE member_id = ?1 AND message_id <= ?2 AND delivered_at IS NULL",
        params![member_id, through],
    )?;
    Ok(())
}

pub(crate) fn open_task_for_member(conn: &Connection, member_id: i64) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT t.id FROM tasks t
             WHERE t.member_id = ?1 AND t.status IN ('queued','running','failed')
             ORDER BY t.id LIMIT 1",
            [member_id],
            |r| r.get(0),
        )
        .optional()?)
}

pub(super) fn deliver_assignment(
    conn: &Connection,
    room_id: i64,
    message_id: i64,
    member_id: i64,
) -> Result<Vec<i64>> {
    deliver(conn, room_id, None, message_id, |member| {
        member.id == member_id
    })
}

/// The member who hits the nearest `done` in the running order (`rowid` keeps the order of record).
pub(crate) fn pending_result_for_member(conn: &Connection, member_id: i64) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT task_id FROM temp.pending_results WHERE member_id = ?1 ORDER BY rowid DESC LIMIT 1",
            [member_id],
            |r| r.get(0),
        )
        .optional()?)
}

struct Candidate {
    id: i64,
    member_id: i64,
    label_name: String,
    title: String,
    member_label: String,
    member_status: String,
    observer: bool,
    launched: bool,
    has_unfinished_dependency: bool,
}

fn dispatch_candidates(conn: &Connection, room_id: i64) -> Result<Vec<Candidate>> {
    Ok(conn
        .prepare(
            "SELECT t.id, t.member_id, l.name, t.title,
                    m.label, m.status, m.observer, m.launched_by_hub,
                    EXISTS(
                        SELECT 1 FROM task_deps d JOIN tasks dep ON dep.id = d.depends_on
                        WHERE d.task_id = t.id
                          AND (dep.status != 'done' OR dep.id IN (SELECT task_id FROM temp.pending_results))
                    )
             FROM tasks t
             JOIN plans p ON p.id = t.plan_id
             JOIN members m ON m.id = t.member_id
             JOIN labels l ON l.id = t.label_id
             WHERE p.room_id = ?1
               AND t.status = 'todo'
               AND m.status != 'removed'
             ORDER BY t.id ASC",
        )?
        .query_map([room_id], |r| {
            Ok(Candidate {
                id: r.get(0)?,
                member_id: r.get(1)?,
                label_name: r.get(2)?,
                title: r.get(3)?,
                member_label: r.get(4)?,
                member_status: r.get(5)?,
                observer: r.get::<_, i64>(6)? != 0,
                launched: r.get::<_, i64>(7)? != 0,
                has_unfinished_dependency: r.get(8)?,
            })
        })?
        .collect::<Result<_, _>>()?)
}

pub(super) fn dispatch_ready_tasks_for(
    conn: &Connection,
    room_id: i64,
    just_settled: Option<i64>,
) -> Result<Vec<i64>> {
    let mut busy_members: HashSet<i64> = conn
        .prepare(
            "SELECT DISTINCT t.member_id FROM tasks t
             JOIN plans p ON p.id = t.plan_id
             WHERE p.room_id = ?1 AND t.status IN ('queued', 'running', 'failed')",
        )?
        .query_map([room_id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;

    let candidates = dispatch_candidates(conn, room_id)?;

    let mut woken = Vec::new();
    for c in candidates {
        if c.observer {
            continue;
        }
        if c.has_unfinished_dependency {
            stage_history::record(conn, c.id, Stage::Wait(Some(WaitReason::Dependency)));
            continue;
        }
        if busy_members.contains(&c.member_id)
            || (c.launched && c.member_status == "working" && just_settled != Some(c.member_id))
        {
            stage_history::record(conn, c.id, Stage::Wait(Some(WaitReason::ProviderBusy)));
            continue;
        }
        busy_members.insert(c.member_id);
        let delivered = (|| {
            status::apply(conn, Target::Task(c.id), Actor::Hub, Event::Dispatch)?;
            let body = format!(
                "Task #{} cho @{} ({}): {}",
                c.id, c.member_label, c.label_name, c.title
            );
            let msg_id = insert_message(
                conn,
                room_id,
                None,
                "event",
                &body,
                None,
                "labels",
                Some(c.id),
            )?;
            deliver_assignment(conn, room_id, msg_id, c.member_id)
        })()
        .inspect_err(|error| {
            tracing::warn!(target: super::LOG_TARGET, room = room_id, member = c.member_id, task = c.id,
                %error, "Could not dispatch task");
        })?;
        tracing::debug!(
            target: super::LOG_TARGET,
            room = room_id,
            member = c.member_id,
            task = c.id,
            "Dispatched task"
        );
        for id in delivered {
            if !woken.contains(&id) {
                woken.push(id);
            }
        }
    }
    Ok(woken)
}

/// Check for unreported plans: if there's an interruption or everything's over
/// (`done` / `cancelled` / `blocked`), recording `reported_at` and reporting privately to the Master.
pub(crate) fn check_plan_completion(conn: &Connection, room_id: i64) -> Result<Vec<i64>> {
    let plan_ids: Vec<i64> = conn
        .prepare(
            "SELECT id FROM plans WHERE room_id = ?1 AND reported_at IS NULL
               AND NOT EXISTS(
                   SELECT 1 FROM tasks t JOIN temp.pending_results r ON r.task_id = t.id
                   WHERE t.plan_id = plans.id
               )
             ORDER BY id ASC",
        )?
        .query_map([room_id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    if plan_ids.is_empty() {
        return Ok(Vec::new());
    }
    let master_id: Option<i64> = conn
        .query_row(
            "SELECT master_member_id FROM rooms WHERE id = ?1",
            [room_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();

    struct PlanTaskRow {
        id: i64,
        title: String,
        status: String,
        note: Option<String>,
    }

    let mut task_stmt = conn
        .prepare("SELECT id, title, status, note FROM tasks WHERE plan_id = ?1 ORDER BY id ASC")?;
    let mut woken = Vec::new();
    for pid in plan_ids {
        let tasks: Vec<PlanTaskRow> = task_stmt
            .query_map([pid], |r| {
                Ok(PlanTaskRow {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    status: r.get(2)?,
                    note: r.get(3)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        if tasks.is_empty() {
            continue;
        }
        let any_blocked = tasks.iter().any(|t| t.status == "blocked");
        let all_terminal = tasks
            .iter()
            .all(|t| matches!(t.status.as_str(), "done" | "cancelled" | "blocked"));
        if !any_blocked && !all_terminal {
            continue;
        }
        conn.execute(
            "UPDATE plans SET reported_at = unixepoch() WHERE id = ?1",
            [pid],
        )?;
        let heading = if any_blocked {
            "blocked"
        } else if tasks.iter().all(|t| t.status == "cancelled") {
            "cancelled"
        } else {
            "complete"
        };
        let parts: Vec<String> = tasks
            .iter()
            .map(
                |t| match t.note.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
                    Some(n) if t.status == "blocked" => {
                        format!("#{} {} ({}: {})", t.id, t.title, t.status, one_line(n, 80))
                    }
                    _ => format!("#{} {} ({})", t.id, t.title, t.status),
                },
            )
            .collect();
        let body = format!("{PLAN_REPORT_PREFIX}{pid} {heading}: {}", parts.join(", "));
        let msg_id = insert_message(conn, room_id, None, "event", &body, None, "labels", None)?;
        let delivered = deliver(conn, room_id, None, msg_id, |rm| master_id == Some(rm.id))?;
        for id in delivered {
            if !woken.contains(&id) {
                woken.push(id);
            }
        }
    }
    Ok(woken)
}

pub(super) fn dispatch_and_report_for(
    conn: &Connection,
    room_id: i64,
    just_settled: Option<i64>,
) -> Result<Vec<i64>> {
    let mut woken = dispatch_ready_tasks_for(conn, room_id, just_settled)?;
    for id in check_plan_completion(conn, room_id)? {
        if !woken.contains(&id) {
            woken.push(id);
        }
    }
    Ok(woken)
}

pub(super) fn dispatch_and_report(conn: &Connection, room_id: i64) -> Result<Vec<i64>> {
    dispatch_and_report_for(conn, room_id, None)
}

/// Members leave the labeling room: cancel out any member openings, cancel out dependencies, and report plan results.
pub(crate) fn on_member_removed(
    conn: &Connection,
    room_id: i64,
    member_id: i64,
) -> Result<Vec<i64>> {
    let open_ids: Vec<i64> = conn
        .prepare(
            "SELECT t.id FROM tasks t JOIN plans p ON p.id = t.plan_id
             WHERE p.room_id = ?1 AND t.member_id = ?2 AND t.status NOT IN ('done', 'cancelled')",
        )?
        .query_map(params![room_id, member_id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    if !open_ids.is_empty() {
        for &tid in &open_ids {
            status::apply(conn, Target::Task(tid), Actor::Hub, Event::Cancel(None))?;
        }
        cascade_cancel_dependents(conn, room_id, &open_ids)?;
    }
    dispatch_and_report(conn, room_id)
}

/// Exchange member tags: the `todo` assignments to label members have just been removed to `blocked`.
pub(crate) fn on_member_labels_changed(
    conn: &Connection,
    room_id: i64,
    _member_id: i64,
    _label_ids: &[i64],
) -> Result<Vec<i64>> {
    dispatch_and_report(conn, room_id)
}
