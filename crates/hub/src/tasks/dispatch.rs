use std::collections::HashSet;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};

use super::assignment;
use super::stage_history::{self, Stage, WaitReason};
use super::status::{self, Actor, Event, Target};
use super::{PLAN_REPORT_PREFIX, one_line};
use crate::hub::{Hub, deliver, insert_event, insert_message};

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

struct PendingTask {
    id: i64,
    member_id: i64,
    label_id: i64,
    label_name: String,
    title: String,
    pinned: bool,
    has_unfinished_dependency: bool,
}

fn dispatch_candidates(conn: &Connection, room_id: i64) -> Result<Vec<PendingTask>> {
    Ok(conn
        .prepare(
            "SELECT t.id, t.member_id, t.label_id, l.name, t.title, t.provider_pinned,
                    EXISTS(
                        SELECT 1 FROM task_deps d JOIN tasks dep ON dep.id = d.depends_on
                        WHERE d.task_id = t.id
                          AND (dep.status != 'done' OR dep.id IN (SELECT task_id FROM temp.pending_results))
                    )
             FROM tasks t JOIN plans p ON p.id = t.plan_id
             JOIN labels l ON l.id = t.label_id
             WHERE p.room_id = ?1 AND t.status = 'todo'
             ORDER BY t.id",
        )?
        .query_map([room_id], |r| {
            Ok(PendingTask {
                id: r.get(0)?,
                member_id: r.get(1)?,
                label_id: r.get(2)?,
                label_name: r.get(3)?,
                title: r.get(4)?,
                pinned: r.get(5)?,
                has_unfinished_dependency: r.get(6)?,
            })
        })?
        .collect::<Result<_, _>>()?)
}

fn rebalance_task(
    conn: &Connection,
    room_id: i64,
    task: &PendingTask,
    members: &mut [assignment::Candidate],
    current: usize,
) -> Result<usize> {
    let from = &members[current];
    if !from.out_of_quota && (task.pinned || !from.busy) {
        return Ok(current);
    }
    let authors = if assignment::is_review(&task.label_name) {
        assignment::dependency_authors(conn, task.id)?
    } else {
        HashSet::new()
    };
    let Some((index, replacement)) = members
        .iter()
        .enumerate()
        .filter(|(_, member)| {
            !member.busy && !member.out_of_quota && member.labels.contains(&task.label_id)
        })
        .min_by_key(|(_, member)| assignment::rank(member, &authors))
    else {
        return Ok(current);
    };

    conn.execute(
        "UPDATE tasks SET member_id = ?1 WHERE id = ?2 AND status = 'todo' AND member_id = ?3",
        params![replacement.id, task.id, from.id],
    )?;
    if task.pinned {
        insert_event(
            conn,
            room_id,
            &format!(
                "Task #{} moved from @{} to @{} because the pinned provider reached its usage limit.",
                task.id, from.label, replacement.label
            ),
        )?;
    }
    tracing::info!(target: super::LOG_TARGET, room = room_id, task = task.id,
        previous_member = from.id, member = replacement.id, pinned = task.pinned,
        "Reassigned task before dispatch");
    members[current].open_tasks -= 1;
    members[index].open_tasks += 1;
    Ok(index)
}

fn dispatch_task(
    conn: &Connection,
    room_id: i64,
    task: &PendingTask,
    member: &assignment::Candidate,
) -> Result<Vec<i64>> {
    status::apply(conn, Target::Task(task.id), Actor::Hub, Event::Dispatch)?;
    let body = format!(
        "Task #{} cho @{} ({}): {}",
        task.id, member.label, task.label_name, task.title
    );
    let msg_id = insert_message(
        conn,
        room_id,
        None,
        "event",
        &body,
        None,
        "labels",
        Some(task.id),
    )?;
    deliver_assignment(conn, room_id, msg_id, member.id)
}

pub(super) fn dispatch_ready_tasks_for(
    conn: &Connection,
    room_id: i64,
    just_settled: Option<i64>,
) -> Result<Vec<i64>> {
    let tasks = dispatch_candidates(conn, room_id)?;
    if tasks.is_empty() {
        return Ok(Vec::new());
    }
    let mut members = assignment::load_candidates(conn, room_id, just_settled)?;
    let mut woken = Vec::new();
    for task in tasks {
        if task.has_unfinished_dependency {
            stage_history::record(conn, task.id, Stage::Wait(Some(WaitReason::Dependency)));
            continue;
        }
        let Some(current) = members
            .iter()
            .position(|member| member.id == task.member_id)
        else {
            continue;
        };
        let index = rebalance_task(conn, room_id, &task, &mut members, current)?;
        let member = &mut members[index];
        if member.out_of_quota {
            stage_history::record(conn, task.id, Stage::Wait(Some(WaitReason::Quota)));
            continue;
        }
        if member.busy {
            stage_history::record(conn, task.id, Stage::Wait(Some(WaitReason::ProviderBusy)));
            continue;
        }

        let delivered = dispatch_task(conn, room_id, &task, member).inspect_err(|error| {
            tracing::warn!(target: super::LOG_TARGET, room = room_id, member = member.id,
                task = task.id, %error, "Could not dispatch task");
        })?;
        tracing::debug!(target: super::LOG_TARGET, room = room_id, member = member.id,
            task = task.id, "Dispatched task");
        member.busy = true;
        for id in delivered {
            if !woken.contains(&id) {
                woken.push(id);
            }
        }
    }
    Ok(woken)
}

impl Hub {
    /// Recheck pending assignments when a provider quota expires.
    pub(crate) fn dispatch_expired_quotas(&self) -> Result<()> {
        let mut woken = Vec::new();
        {
            let conn = self.conn();
            let now: i64 = conn.query_row("SELECT unixepoch()", [], |r| r.get(0))?;
            let rooms: Vec<(i64, bool)> = conn
                .prepare(
                    "SELECT DISTINCT r.id, r.status = 'open' AND r.flow = 'labels'
                     FROM members m JOIN rooms r ON r.id = m.room_id
                     WHERE m.quota_until <= ?1",
                )?
                .query_map([now], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            if rooms.is_empty() {
                return Ok(());
            }
            let tx = conn.unchecked_transaction()?;
            tx.execute(
                "UPDATE members SET quota_until = NULL WHERE quota_until <= ?1",
                [now],
            )?;
            for (room, open_labels_room) in rooms {
                if open_labels_room {
                    woken.extend(dispatch_and_report(&tx, room)?);
                }
            }
            tx.commit()?;
        }
        if !woken.is_empty() {
            self.wake(&woken);
        }
        Ok(())
    }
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

/// Retry dispatch after a member’s labels change.
pub(crate) fn on_member_labels_changed(
    conn: &Connection,
    room_id: i64,
    _member_id: i64,
    _label_ids: &[i64],
) -> Result<Vec<i64>> {
    dispatch_and_report(conn, room_id)
}
