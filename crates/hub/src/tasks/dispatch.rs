use std::collections::HashSet;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};

use super::assignment;
use super::retry::MAX_TURN_ATTEMPTS;
use super::stage_history::{self, Stage, WaitReason};
use super::status::{self, Actor, Event, Target};
use super::{PLAN_REPORT_PREFIX, one_line};
use crate::{
    harness::{self, profiles::software::workflow},
    hub::{Hub, deliver, insert_event, insert_message},
};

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

/// Mark the member's messages up to `through` as delivered.
///
/// A read shows every waiting request and passes `None` as `wakes_at_start`. The end of a turn
/// passes the wakes the turn started with: a wake raised later, even on an older message, was not
/// in its view and stays pending.
pub(crate) fn settle_inbox_through(
    conn: &Connection,
    member_id: i64,
    through: i64,
    turn_read_mark: Option<i64>,
    wakes_at_start: Option<&[i64]>,
) -> Result<()> {
    let wakes_at_start = wakes_at_start.map(serde_json::to_string).transpose()?;
    conn.execute(
        "UPDATE inbox SET delivered_at = unixepoch(),
             turn_read_mark = CASE WHEN ?3 IS NOT NULL AND wake = 1 AND EXISTS (
                 SELECT 1 FROM messages msg
                 WHERE msg.id = inbox.message_id AND msg.member_id IS NULL AND msg.kind = 'chat'
             ) THEN ?3 END
         WHERE member_id = ?1 AND message_id <= ?2 AND delivered_at IS NULL
           AND (?4 IS NULL OR wake = 0 OR message_id IN (SELECT value FROM json_each(?4)))",
        params![member_id, through, turn_read_mark, wakes_at_start],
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

/// Text of the event of a deferred retry, after the task number. [`waiting_retry`] reads it back.
const DEFERRED_RETRY: &str = "will be retried after task #";

/// Move a stopped task to `blocked` so that the retried task `next` can take its place. A stopped
/// task never ends by itself.
fn set_aside(conn: &Connection, room_id: i64, task: i64, next: i64) -> Result<()> {
    status::apply(
        conn,
        Target::Known(task, status::TaskStatus::Failed),
        Actor::Hub,
        Event::SetAside,
    )?;
    insert_message(
        conn,
        room_id,
        None,
        "event",
        &format!(
            "Task #{task} is set aside so task #{next} can run. Choose Retry to run it again."
        ),
        None,
        Some(task),
    )?;
    Ok(())
}

/// The retried task of the member that still waits for another task to end.
fn waiting_retry(conn: &Connection, member_id: i64) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT t.id FROM tasks t
             WHERE t.member_id = ?1 AND t.status = 'todo'
               AND (SELECT m.body FROM messages m
                    WHERE m.task_id = t.id AND m.kind = 'event' AND m.member_id IS NULL
                    ORDER BY m.id DESC LIMIT 1) LIKE 'Task #' || t.id || ' ' || ?2 || '%'
             ORDER BY t.id LIMIT 1",
            params![member_id, DEFERRED_RETRY],
            |row| row.get(0),
        )
        .optional()?)
}

/// After `stopped` used up its attempts: set it aside if a retried task waits for the member.
pub(super) fn release_waiting_retry(
    conn: &Connection,
    room_id: i64,
    member_id: i64,
    stopped: i64,
) -> Result<()> {
    if let Some(next) = waiting_retry(conn, member_id)? {
        set_aside(conn, room_id, stopped, next)?;
    }
    Ok(())
}

/// Put a just retried task back to `todo` when its assignee has another open task, and pin it so
/// that dispatch keeps the assignee. A turn runs one task of its member, so a second assignment
/// would lose its wake. A stopped task is set aside instead of waited for. Returns the members to
/// wake, or `None` when the task can start now.
pub(super) fn defer_behind_open_task(
    conn: &Connection,
    room_id: i64,
    task_id: i64,
    member_id: i64,
    member_label: &str,
) -> Result<Option<Vec<i64>>> {
    let others: Vec<(i64, bool)> = conn
        .prepare(
            "SELECT id, status = 'failed' AND turn_failures >= ?3 FROM tasks
             WHERE member_id = ?1 AND id != ?2 AND status IN ('queued','running','failed')
             ORDER BY id",
        )?
        .query_map(params![member_id, task_id, MAX_TURN_ATTEMPTS], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut open = None;
    for (other, stopped) in others {
        if stopped {
            set_aside(conn, room_id, other, task_id)?;
        } else {
            open.get_or_insert(other);
        }
    }
    let Some(open) = open else {
        return Ok(None);
    };
    status::apply(
        conn,
        Target::Known(task_id, status::TaskStatus::Queued),
        Actor::Hub,
        Event::Defer,
    )?;
    conn.execute(
        "UPDATE tasks SET provider_pinned = 1 WHERE id = ?1",
        [task_id],
    )?;
    insert_message(
        conn,
        room_id,
        None,
        "event",
        &format!("Task #{task_id} {DEFERRED_RETRY}{open} of @{member_label} ends."),
        None,
        Some(task_id),
    )?;
    dispatch_and_report(conn, room_id).map(Some)
}

pub(crate) fn deliver_assignment(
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
    recovering_quota: bool,
}

fn dispatch_candidates(conn: &Connection, room_id: i64) -> Result<Vec<PendingTask>> {
    Ok(conn
        .prepare(
            "SELECT t.id, t.member_id, t.label_id, l.name, t.title, t.provider_pinned,
                    EXISTS(
                        SELECT 1 FROM task_deps d JOIN tasks dep ON dep.id = d.depends_on
                        WHERE d.task_id = t.id
                          AND (dep.status != 'done' OR dep.id IN (SELECT task_id FROM temp.pending_results))
                    ),
                    EXISTS(SELECT 1 FROM task_quota_failures f
                           WHERE f.task_id = t.id AND f.member_id = t.member_id) AS recovering_quota
             FROM tasks t JOIN plans p ON p.id = t.plan_id
             JOIN labels l ON l.id = t.label_id
             WHERE p.room_id = ?1 AND t.status = 'todo'
             ORDER BY recovering_quota DESC, t.id",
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
                recovering_quota: r.get(7)?,
            })
        })?
        .collect::<Result<_, _>>()?)
}

/// Say once per wait, since the last task assignment or event, that nobody can take a quota-limited task.
fn note_quota_wait(
    conn: &Connection,
    room_id: i64,
    task_id: i64,
    holder: &assignment::Candidate,
) -> Result<()> {
    let prefix = format!("Task #{task_id} is waiting for quota:");
    let noted: bool = conn
        .query_row(
            "SELECT body LIKE ?2 || '%'
             FROM messages
             WHERE task_id = ?1 AND kind = 'event' AND member_id IS NULL
             ORDER BY id DESC
             LIMIT 1",
            params![task_id, prefix],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false);
    if noted {
        return Ok(());
    }
    let next = if holder.out_of_quota {
        format!("It runs again when the quota of @{} resets.", holder.label)
    } else {
        format!(
            "The quota reset time of @{} is unknown. Resume or Restart a member, or add one.",
            holder.label
        )
    };
    insert_message(
        conn,
        room_id,
        None,
        "event",
        &format!("{prefix} no other member can take it over. {next}"),
        None,
        Some(task_id),
    )?;
    Ok(())
}

fn select_assignee(
    conn: &Connection,
    room_id: i64,
    task: &PendingTask,
    members: &[assignment::Candidate],
    current: usize,
) -> Result<Option<usize>> {
    let from = &members[current];
    if task.recovering_quota {
        let authors = review_dependency_authors(conn, task)?;
        let failures = super::quota::task_failures(conn, task.id)?;
        let alternatives = members.iter().enumerate().filter(|(_, member)| {
            member.id != from.id
                && match failures.get(&member.id) {
                    None => true,
                    Some(unknown_resets) => *unknown_resets == 0 && !member.out_of_quota,
                }
        });
        let has_label = alternatives
            .clone()
            .any(|(_, member)| member.labels.contains(&task.label_id));
        let preferred =
            alternatives.filter(|(_, member)| !has_label || member.labels.contains(&task.label_id));
        let available = preferred.clone().filter(|(_, member)| !member.out_of_quota);
        if let Some((index, _)) = available
            .clone()
            .filter(|(_, member)| !member.busy)
            .min_by_key(|(_, member)| assignment::rank(member, &authors))
        {
            return Ok(Some(index));
        }
        // Give a busy replacement the next chance. Fall back to the current
        // member after a known reset, or once with scheduler backoff if no
        // replacement or reset is available.
        let unknown_resets = failures.get(&from.id).copied().unwrap_or_default();
        let replacement_busy = available.count() > 0;
        let can_retry = !from.out_of_quota
            && !replacement_busy
            && (unknown_resets == 0 || (unknown_resets == 1 && preferred.count() == 0));
        if !can_retry && !replacement_busy {
            note_quota_wait(conn, room_id, task.id, from)?;
        }
        return Ok(can_retry.then_some(current));
    }
    if !from.out_of_quota && (task.pinned || !from.busy) {
        return Ok(Some(current));
    }
    let authors = review_dependency_authors(conn, task)?;
    let index = members
        .iter()
        .enumerate()
        .filter(|(_, member)| {
            !member.busy && !member.out_of_quota && member.labels.contains(&task.label_id)
        })
        .min_by_key(|(_, member)| assignment::rank(member, &authors))
        .map_or(current, |(index, _)| index);
    Ok(Some(index))
}

fn review_dependency_authors(conn: &Connection, task: &PendingTask) -> Result<HashSet<i64>> {
    if assignment::is_review(&task.label_name) {
        assignment::dependency_authors(conn, task.id)
    } else {
        Ok(HashSet::new())
    }
}

fn move_task(
    conn: &Connection,
    room_id: i64,
    task: &PendingTask,
    members: &mut [assignment::Candidate],
    current: usize,
    index: usize,
) -> Result<()> {
    let from = &members[current];
    let replacement = &members[index];
    conn.execute(
        "UPDATE tasks SET member_id = ?1 WHERE id = ?2 AND status = 'todo' AND member_id = ?3",
        params![replacement.id, task.id, from.id],
    )?;
    if task.recovering_quota || task.pinned {
        let provider = if task.recovering_quota {
            "previous"
        } else {
            "pinned"
        };
        insert_event(
            conn,
            room_id,
            &format!(
                "Task #{} moved from @{} to @{} because the {provider} provider reached its usage limit.",
                task.id, from.label, replacement.label
            ),
        )?;
    }
    tracing::info!(target: super::LOG_TARGET, room = room_id, task = task.id,
        previous_member = from.id, member = replacement.id, pinned = task.pinned,
        recovering_quota = task.recovering_quota, "Reassigned task");
    members[current].open_tasks -= 1;
    members[index].open_tasks += 1;
    Ok(())
}

fn dispatch_task(
    conn: &Connection,
    room_id: i64,
    task: &PendingTask,
    member: &assignment::Candidate,
    previous: Option<&str>,
) -> Result<Vec<i64>> {
    status::apply(conn, Target::Task(task.id), Actor::Hub, Event::Dispatch)?;
    let mut body = format!(
        "Task #{} for @{} ({}): {}",
        task.id, member.label, task.label_name, task.title
    );
    if let Some(previous) = previous {
        use std::fmt::Write;
        write!(
            body,
            "\nContinue the unfinished work from @{previous}. Review `git status` and `git diff` in the project before making changes."
        )?;
    }
    let msg_id = insert_message(conn, room_id, None, "event", &body, None, Some(task.id))?;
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
        let Some(index) = select_assignee(conn, room_id, &task, &members, current)? else {
            stage_history::record(conn, task.id, Stage::Wait(Some(WaitReason::Quota)));
            continue;
        };
        if index != current {
            move_task(conn, room_id, &task, &mut members, current, index)?;
        }
        let previous = task
            .recovering_quota
            .then_some(members[current].label.as_str());
        let delivered = {
            let member = &members[index];
            if member.out_of_quota {
                stage_history::record(conn, task.id, Stage::Wait(Some(WaitReason::Quota)));
                continue;
            }
            if member.busy {
                stage_history::record(conn, task.id, Stage::Wait(Some(WaitReason::ProviderBusy)));
                continue;
            }
            dispatch_task(conn, room_id, &task, member, previous).inspect_err(|error| {
                tracing::warn!(target: super::LOG_TARGET, room = room_id, member = member.id,
                    task = task.id, %error, "Could not dispatch task");
            })?
        };
        let member = &mut members[index];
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
                    "SELECT DISTINCT r.id, r.status = 'open'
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
        /// Nobody works on the task until the user or the Master acts.
        stopped: bool,
    }

    let mut task_stmt = conn.prepare(
        "SELECT id, title, status, note,
                status = 'blocked' OR (status = 'failed' AND turn_failures >= ?2)
         FROM tasks WHERE plan_id = ?1 ORDER BY id ASC",
    )?;
    let mut woken = Vec::new();
    for pid in plan_ids {
        let tasks: Vec<PlanTaskRow> = task_stmt
            .query_map(params![pid, MAX_TURN_ATTEMPTS], |r| {
                Ok(PlanTaskRow {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    status: r.get(2)?,
                    note: r.get(3)?,
                    stopped: r.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        if tasks.is_empty() {
            continue;
        }
        let any_blocked = tasks.iter().any(|t| t.stopped);
        let all_terminal = tasks
            .iter()
            .all(|t| t.stopped || matches!(t.status.as_str(), "done" | "cancelled"));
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
                    Some(n) if t.stopped => {
                        format!("#{} {} ({}: {})", t.id, t.title, t.status, one_line(n, 80))
                    }
                    _ => format!("#{} {} ({})", t.id, t.title, t.status),
                },
            )
            .collect();
        let body = format!("{PLAN_REPORT_PREFIX}{pid} {heading}: {}", parts.join(", "));
        let msg_id = insert_message(conn, room_id, None, "event", &body, None, None)?;
        let delivered = deliver(conn, room_id, None, msg_id, |rm| master_id == Some(rm.id))?;
        for id in delivered {
            if !woken.contains(&id) {
                woken.push(id);
            }
        }
    }
    Ok(woken)
}

/// What each task with a pending completion waits for.
fn gate_waits(conn: &Connection, room_id: i64) -> Result<Vec<(i64, Option<String>)>> {
    Ok(conn
        .prepare(
            "SELECT t.id, t.waiting_on FROM harness_completions c
             JOIN tasks t ON t.id = c.task_id JOIN plans p ON p.id = t.plan_id
             WHERE p.room_id = ?1 ORDER BY t.id",
        )?
        .query_map([room_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Run the gates of the pending completions again. Returns whether one passed or now waits for
/// something else, so the caller has to dispatch.
// A resolved completion can satisfy another gate in the same plan. Continue
// until a pass leaves every pending completion waiting.
pub(super) fn recheck_gates(conn: &Connection, room_id: i64) -> Result<bool> {
    let before = gate_waits(conn, room_id)?;
    loop {
        let mut resolved = false;
        for pending in harness::pending_in_room(conn, room_id)? {
            let task = pending.task_id;
            let pending = status::apply(
                conn,
                Target::Known(task, status::TaskStatus::Running),
                Actor::Hub,
                Event::Complete {
                    note: pending.note.as_deref(),
                    result: pending.result,
                },
            )
            .and_then(|_| harness::pending_completion(conn, task))
            .inspect_err(|_| {
                tracing::warn!(room = room_id, task, "Could not recheck task harness gates");
            })?;
            resolved |= pending.is_none();
        }
        if !resolved {
            return Ok(gate_waits(conn, room_id)? != before);
        }
    }
}

pub(super) fn dispatch_and_report_for(
    conn: &Connection,
    room_id: i64,
    just_settled: Option<i64>,
) -> Result<Vec<i64>> {
    recheck_gates(conn, room_id)?;
    let mut woken = dispatch_ready_tasks_for(conn, room_id, just_settled)?;
    for pending in harness::pending_in_room(conn, room_id)? {
        workflow::report_missing_reviewer(conn, pending.task_id)?;
        for reviewer in workflow::request_review(conn, room_id, pending.task_id)? {
            if !woken.contains(&reviewer) {
                woken.push(reviewer);
            }
        }
    }
    for id in check_plan_completion(conn, room_id)? {
        if !woken.contains(&id) {
            woken.push(id);
        }
    }
    Ok(woken)
}

pub(crate) fn dispatch_and_report(conn: &Connection, room_id: i64) -> Result<Vec<i64>> {
    dispatch_and_report_for(conn, room_id, None)
}

/// Block a running task whose permission request expired without an answer, and report it. Leaves
/// the task alone when it waits for something else or another request can still be answered.
/// Returns the members to wake.
pub(crate) fn block_after_expired_permission(
    conn: &Connection,
    room_id: i64,
    task: i64,
    member: i64,
    note: &str,
) -> Result<Vec<i64>> {
    let held: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE id = ?1 AND status = 'running' AND waiting_on IS NULL)",
        [task],
        |r| r.get(0),
    )?;
    if !held || crate::permissions::has_pending_for_task(conn, task)? {
        return Ok(Vec::new());
    }
    let blocked = status::apply(
        conn,
        Target::Assignment(task, member),
        Actor::Hub,
        Event::Block(Some(note)),
    )?;
    if blocked == 0 {
        return Ok(Vec::new());
    }
    dispatch_and_report(conn, room_id)
}

/// Members leave the labeling room: cancel out any member openings, cancel out dependencies, and report plan results.
pub(crate) fn on_member_removed(
    conn: &Connection,
    room_id: i64,
    member_id: i64,
    asked: &[i64],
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
    super::settlement::escalate_unanswered(conn, room_id, member_id, asked)?;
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

/// Offer work waiting after a quota failure to a newly launched member.
pub(crate) fn on_member_added(conn: &Connection, room_id: i64) -> Result<Vec<i64>> {
    let waiting: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks t JOIN plans p ON p.id = t.plan_id
         JOIN task_quota_failures f ON f.task_id = t.id AND f.member_id = t.member_id
         WHERE p.room_id = ?1 AND t.status = 'todo')",
        [room_id],
        |row| row.get(0),
    )?;
    if waiting {
        dispatch_and_report(conn, room_id)
    } else {
        Ok(Vec::new())
    }
}
