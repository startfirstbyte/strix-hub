//! Plans and tasks for label-based rooms (`flow = 'labels'`, #63).
//! The Master breaks requests into tasks through `hub_tasks`. The Hub dispatches ready
//! tasks to the assigned providers, records turn activity on each task, and notifies
//! the Master when the plan completes or is blocked.

use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    time::Instant,
};

use anyhow::{Result, anyhow, bail};
use rmcp::schemars;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::{
    activity::{DoneTool, MAX_RECENT, Step},
    agents::Provider,
    hub::{
        Hub, TurnStart, deliver, insert_message, mentioned, room_id, room_members,
        starts_with_keyword,
    },
    permissions::{REQUEST_TTL_SECS, has_pending_for_task},
    text,
};

/// Maximum number of unfinished jobs in a room.
pub const MAX_OPEN_TASKS: usize = 20;
/// Open the messages event to summarize the Master's plans.
pub const PLAN_REPORT_PREFIX: &str = "Plan #";
pub(crate) const LEGACY_PLAN_REPORT_PREFIX: &str = "Kế hoạch #";

const MAX_NOTE_CHARS: usize = 200;

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
pub struct TaskSpec {
    /// Short reference mark in the same `hub_tasks` phase, for the other to be written in `after`.
    #[serde(rename = "ref")]
    pub ref_id: Option<String>,
    /// The name of the job (planning, code, design...).
    pub label: String,
    /// Provider designates (claude or antigravity); leave blank for the Hub to select by label.
    pub provider: Option<String>,
    /// A brief summary of the case.
    pub title: String,
    /// Request details from the provider.
    pub brief: Option<String>,
    /// The list of `ref` in phase or `#id`/`id` of existing in the room must be completed first.
    pub after: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TaskView {
    pub id: i64,
    pub member_id: i64,
    pub provider: String,
    pub label: String,
    pub title: String,
    pub brief: String,
    pub state: String,
    pub waiting_for: Option<String>,
    pub note: Option<String>,
    pub run_seconds: i64,
    pub tool_count: i64,
    pub steps: Vec<Step>,
    pub tools: Vec<DoneTool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanView {
    pub id: i64,
    pub message_id: Option<i64>,
    pub created_at: i64,
    pub tasks: Vec<TaskView>,
}

fn one_line(s: &str, max_chars: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        flat
    } else {
        let mut cut: String = flat.chars().take(max_chars.saturating_sub(1)).collect();
        cut = cut.trim_end().to_string();
        cut.push('…');
        cut
    }
}

fn short_summary(s: &str) -> Option<String> {
    let out = one_line(s, MAX_NOTE_CHARS);
    (!out.is_empty()).then_some(out)
}

/// Final data used to determine the agent's current working status.
pub(crate) struct TaskTurnInput<'a> {
    /// Sliding stopped (Restart, Resume, delete from the room) or the user reopened the agent.
    pub stopped: bool,
    /// The fault of the turn (if any).
    pub error: Option<&'a str>,
    /// The agent also requested permission pending approval.
    pub has_pending_permission: bool,
    /// In turn, the agent called `hub_task_update` for this very thing.
    pub mcp_updated_this_task: bool,
    pub woken_by_user: bool,
    pub manual_edit_denied: bool,
    /// The final answer of the turn.
    pub reply: Option<&'a str>,
}

/// How to move the work state after the turn (result of `decide_task_turn`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TaskTurnDecision {
    /// Sliding stopped: take the case to `queued` and call the agent back.
    Requeue,
    /// Missing or empty response: `failed` with notes.
    Fail { note: String },
    /// The waiting permission request: hold `running`, the user will run again.
    KeepRunningPendingPermission,
    /// An explicit update stands, and a chat reply alone cannot change the task.
    KeepTaskState,
    /// The answer starts with `ASK`: the `running` and wait for the other (see `ask_waiting_on`).
    Ask { note: Option<String> },
    /// The answer starts with `BLOCKED`: the `blocked`.
    Blocked { note: Option<String> },
    /// The normal answer is `done`.
    Done { note: Option<String> },
}

/// Only turns without a user chat wake may infer an outcome from the reply.
pub(crate) fn decide_task_turn(input: &TaskTurnInput) -> TaskTurnDecision {
    if input.stopped {
        return TaskTurnDecision::Requeue;
    }
    if let Some(err) = input.error {
        return TaskTurnDecision::Fail {
            note: short_summary(err).unwrap_or_else(|| "Agent turn failed".into()),
        };
    }
    if input.has_pending_permission {
        return TaskTurnDecision::KeepRunningPendingPermission;
    }
    if input.mcp_updated_this_task || input.woken_by_user {
        return TaskTurnDecision::KeepTaskState;
    }
    match decide_task_reply(input.reply) {
        TaskTurnDecision::Done { .. } if input.manual_edit_denied => TaskTurnDecision::Blocked {
            note: Some("Claude Code Manual edit declined".into()),
        },
        decision => decision,
    }
}

fn decide_task_reply(reply: Option<&str>) -> TaskTurnDecision {
    let Some(r) = reply.filter(|s| !s.trim().is_empty()) else {
        return TaskTurnDecision::Fail {
            note: "Empty response".into(),
        };
    };
    let note = short_summary(r);
    if starts_with_keyword(r, "ASK") {
        TaskTurnDecision::Ask { note }
    } else if starts_with_keyword(r, "BLOCKED") {
        TaskTurnDecision::Blocked { note }
    } else {
        TaskTurnDecision::Done { note }
    }
}

/// What `ASK` is waiting for: another provider if the @ question is mentioned, not the user.
fn ask_waiting_on(mentions_other_provider: bool) -> &'static str {
    if mentions_other_provider {
        "provider"
    } else {
        "user"
    }
}

#[derive(Clone)]
enum DepTarget {
    InBatch(usize),
    Existing(i64),
}

struct PreparedTask {
    member_id: i64,
    label_id: i64,
    ref_tag: String,
    title: String,
    brief: String,
    deps: Vec<DepTarget>,
}

/// Check the cycles in the graph depending on the internal of a job creation cycle.
fn has_cycle(deps: &[Vec<usize>]) -> bool {
    // 0 is not yet visited, 1 is visiting, 2 is done.
    fn visit(u: usize, deps: &[Vec<usize>], state: &mut [u8]) -> bool {
        state[u] = 1;
        for &v in &deps[u] {
            if state[v] == 1 || (state[v] == 0 && visit(v, deps, state)) {
                return true;
            }
        }
        state[u] = 2;
        false
    }
    let mut state = vec![0u8; deps.len()];
    (0..deps.len()).any(|i| state[i] == 0 && visit(i, deps, &mut state))
}

/// Destroying the unfinished business line (`status NOT IN ('done','cancelled')`) depends on the business in `seeds`.
fn cascade_cancel_dependents(conn: &Connection, room_id: i64, seeds: &[i64]) -> Result<usize> {
    let mut queue: Vec<i64> = seeds.to_vec();
    let mut seen: HashSet<i64> = seeds.iter().copied().collect();
    let mut cancelled = 0usize;
    let mut dep_stmt = conn.prepare(
        "SELECT t.id FROM task_deps d
         JOIN tasks t ON t.id = d.task_id
         JOIN plans p ON p.id = t.plan_id
         WHERE p.room_id = ?1 AND d.depends_on = ?2 AND t.status NOT IN ('done', 'cancelled')",
    )?;
    let mut upd_stmt = conn.prepare(
        "UPDATE tasks
         SET status = 'cancelled', waiting_on = NULL, finished_at = COALESCE(finished_at, unixepoch())
         WHERE id = ?1 AND status NOT IN ('done', 'cancelled')",
    )?;
    while let Some(parent_id) = queue.pop() {
        let children: Vec<i64> = dep_stmt
            .query_map(params![room_id, parent_id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for cid in children {
            if seen.insert(cid) {
                cancelled += upd_stmt.execute([cid])?;
                queue.push(cid);
            }
        }
    }
    Ok(cancelled)
}

const DEFERRED_ASSIGNMENT_WAKE: i64 = 2;
const DEFERRED_CHAT_WAKE: i64 = 3;

/// Prepare per-connection task state. Deferred inbox entries persist across restarts.
pub(crate) fn prepare_task_state(conn: &Connection) -> Result<()> {
    conn.execute_batch(&format!(
        "CREATE TEMP TABLE IF NOT EXISTS pending_results (
             task_id INTEGER NOT NULL UNIQUE,
             member_id INTEGER NOT NULL
          );
          CREATE TEMP VIEW IF NOT EXISTS pending_assignments AS
              SELECT t.id AS task_id, i.member_id, i.wake
              FROM inbox i
              JOIN messages msg ON msg.id = i.message_id
              JOIN tasks t ON t.id = msg.task_id AND t.member_id = i.member_id
              WHERE i.wake IN (1, {DEFERRED_ASSIGNMENT_WAKE}) AND msg.kind = 'event'
                 AND i.delivered_at IS NULL AND t.status = 'queued';
          CREATE TEMP VIEW IF NOT EXISTS deferred_assignments AS
              SELECT task_id, member_id FROM pending_assignments
              WHERE wake = {DEFERRED_ASSIGNMENT_WAKE};",
    ))?;
    Ok(())
}

pub(crate) fn defer_plan_assignments(conn: &Connection, member_id: i64) -> Result<()> {
    conn.execute(
        "UPDATE inbox SET wake = ?2
         WHERE member_id = ?1 AND wake = 1 AND delivered_at IS NULL
           AND message_id IN (
               SELECT msg.id FROM messages msg JOIN tasks t ON t.id = msg.task_id
               WHERE msg.kind = 'event' AND t.member_id = ?1 AND t.status = 'queued'
           )",
        params![member_id, DEFERRED_ASSIGNMENT_WAKE],
    )?;
    Ok(())
}

pub(crate) fn settle_inbox_through(conn: &Connection, member_id: i64, through: i64) -> Result<()> {
    conn.execute(
        "UPDATE inbox SET delivered_at = unixepoch()
         WHERE member_id = ?1 AND message_id <= ?2 AND delivered_at IS NULL AND wake != ?3",
        params![member_id, through, DEFERRED_ASSIGNMENT_WAKE],
    )?;
    Ok(())
}

pub(crate) fn open_task_for_member(conn: &Connection, member_id: i64) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT t.id FROM tasks t
             WHERE t.member_id = ?1 AND t.status IN ('queued','running','failed')
               AND NOT EXISTS (
                   SELECT 1 FROM temp.deferred_assignments deferred
                   WHERE deferred.member_id = t.member_id AND deferred.task_id = t.id
               )
             ORDER BY t.id LIMIT 1",
            [member_id],
            |r| r.get(0),
        )
        .optional()?)
}

fn deliver_assignment(
    conn: &Connection,
    room_id: i64,
    message_id: i64,
    member_id: i64,
) -> Result<Vec<i64>> {
    let woken = deliver(conn, room_id, None, message_id, |member| {
        member.id == member_id
    })?;
    let deferred = conn.execute(
        "UPDATE inbox SET wake = ?3 WHERE member_id = ?1 AND message_id = ?2 AND wake = 1
         AND EXISTS (
             SELECT 1 FROM rooms WHERE id = ?4
             AND (permission_mode = 'plan' OR plan_follow_up_required = 1)
         )",
        params![member_id, message_id, DEFERRED_ASSIGNMENT_WAKE, room_id],
    )?;
    Ok(if deferred == 0 { woken } else { Vec::new() })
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

fn dispatch_ready_tasks_for(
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

    struct Candidate {
        id: i64,
        member_id: i64,
        label_name: String,
        title: String,
        member_label: String,
        member_status: String,
        observer: bool,
        launched: bool,
    }

    let candidates: Vec<Candidate> = conn
        .prepare(
            "SELECT t.id, t.member_id, l.name, t.title,
                    m.label, m.status, m.observer, m.launched_by_hub
             FROM tasks t
             JOIN plans p ON p.id = t.plan_id
             JOIN members m ON m.id = t.member_id
             JOIN labels l ON l.id = t.label_id
             WHERE p.room_id = ?1
               AND t.status = 'todo'
               AND m.status != 'removed'
               AND NOT EXISTS(
                   SELECT 1 FROM task_deps d JOIN tasks dep ON dep.id = d.depends_on
                   WHERE d.task_id = t.id
                     AND (dep.status != 'done' OR dep.id IN (SELECT task_id FROM temp.pending_results))
               )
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
            })
        })?
        .collect::<Result<_, _>>()?;

    let mut woken = Vec::new();
    for c in candidates {
        if c.observer {
            continue;
        }
        if c.launched && c.member_status == "working" && just_settled != Some(c.member_id) {
            continue;
        }
        if busy_members.contains(&c.member_id) {
            continue;
        }
        busy_members.insert(c.member_id);
        conn.execute(
            "UPDATE tasks SET status = 'queued', waiting_on = NULL WHERE id = ?1",
            [c.id],
        )?;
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
        let delivered = deliver_assignment(conn, room_id, msg_id, c.member_id)?;
        for id in delivered {
            if !woken.contains(&id) {
                woken.push(id);
            }
        }
    }
    Ok(woken)
}

pub(crate) fn awaiting_plan_follow_up(conn: &Connection, room_id: i64) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT plan_follow_up_required FROM rooms WHERE id = ?1",
        [room_id],
        |row| row.get(0),
    )?)
}

pub(crate) fn defer_plan_work(conn: &Connection, room_id: i64) -> Result<()> {
    conn.execute(
        "UPDATE inbox SET wake = CASE WHEN msg.kind = 'chat' THEN ?2 ELSE ?3 END
         FROM messages msg LEFT JOIN tasks t ON t.id = msg.task_id
         WHERE inbox.message_id = msg.id AND msg.room_id = ?1
           AND inbox.wake = 1 AND inbox.delivered_at IS NULL
           AND inbox.member_id IN (SELECT id FROM members WHERE room_id = ?1 AND launched_by_hub = 1)
           AND (msg.kind = 'chat' OR
                (msg.kind = 'event' AND t.member_id = inbox.member_id AND t.status = 'queued'))",
        params![room_id, DEFERRED_CHAT_WAKE, DEFERRED_ASSIGNMENT_WAKE],
    )?;
    Ok(())
}

pub(crate) fn resume_plan_chats(conn: &Connection, room_id: i64) -> Result<Vec<i64>> {
    let mut stmt = conn.prepare(
        "UPDATE inbox SET wake = 1
         WHERE wake = ?2 AND delivered_at IS NULL
           AND member_id IN (SELECT id FROM members WHERE room_id = ?1 AND status != 'removed')
         RETURNING member_id",
    )?;
    Ok(stmt
        .query_map(params![room_id, DEFERRED_CHAT_WAKE], |row| row.get(0))?
        .collect::<Result<_, _>>()?)
}

pub(crate) fn resume_plan_work(conn: &Connection, room_id: i64) -> Result<Vec<i64>> {
    let released = conn.execute(
        "UPDATE rooms SET plan_follow_up_required = 0
         WHERE id = ?1 AND plan_follow_up_required = 1 AND permission_mode IS NOT 'plan'",
        [room_id],
    )?;
    if released == 0 {
        return Ok(Vec::new());
    }
    let mut woken = resume_plan_chats(conn, room_id)?;
    woken.extend(resume_plan_assignments(conn, room_id)?);
    Ok(woken)
}

fn resume_plan_assignments(conn: &Connection, room_id: i64) -> Result<Vec<i64>> {
    let assignments = conn
        .prepare(
            "SELECT DISTINCT t.id, t.member_id, m.label, t.title
         FROM temp.deferred_assignments deferred
         JOIN tasks t ON t.id = deferred.task_id
         JOIN members m ON m.id = deferred.member_id
         WHERE m.room_id = ?1 AND m.status != 'removed'
         ORDER BY t.id",
        )?
        .query_map([room_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut woken = Vec::new();
    for (task_id, member_id, label, title) in assignments {
        conn.execute(
            "UPDATE inbox SET wake = 0, delivered_at = unixepoch()
             WHERE member_id = ?1 AND wake = ?3 AND delivered_at IS NULL
               AND message_id IN (SELECT id FROM messages WHERE task_id = ?2)",
            params![member_id, task_id, DEFERRED_ASSIGNMENT_WAKE],
        )?;
        let body = format!("Resuming task #{task_id} for @{label}: {title}");
        let id = insert_message(
            conn,
            room_id,
            None,
            "event",
            &body,
            None,
            "labels",
            Some(task_id),
        )?;
        woken.extend(deliver(conn, room_id, None, id, |member| {
            member.id == member_id
        })?);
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

fn dispatch_and_report_for(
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

fn dispatch_and_report(conn: &Connection, room_id: i64) -> Result<Vec<i64>> {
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
        let mut upd = conn.prepare(
            "UPDATE tasks
             SET status = 'cancelled', waiting_on = NULL, finished_at = COALESCE(finished_at, unixepoch())
             WHERE id = ?1",
        )?;
        for &tid in &open_ids {
            upd.execute([tid])?;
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

fn find_target_provider(
    conn: &Connection,
    room_id: i64,
    task_id: i64,
    owner_id: i64,
    note: Option<&str>,
) -> Result<Option<String>> {
    let members = room_members(conn, room_id)?;
    let match_in = |text: &str| -> Option<String> {
        let mentions = text::mentions(text);
        for name in &mentions {
            if let Some(rm) = members.iter().find(|rm| {
                rm.id != owner_id
                    && !rm.observer
                    && rm.role.as_deref().is_some_and(|r| text::same_name(name, r))
            }) {
                return rm.role.clone();
            }
        }
        None
    };
    if let Some(n) = note
        && let Some(found) = match_in(n)
    {
        return Ok(Some(found));
    }
    let last_body: Option<String> = conn
        .query_row(
            "SELECT body FROM messages WHERE task_id = ?1 AND member_id = ?2 ORDER BY id DESC LIMIT 1",
            params![task_id, owner_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(last_body.as_deref().and_then(match_in))
}

/// Active (non-observer) members of the room, accompanied by holding labels.
struct TaskCandidate {
    id: i64,
    provider: Option<Provider>,
    is_master: bool,
    label_ids: Vec<i64>,
}

/// Room data needed to sort out a job creation process: labels and candidate members.
struct TaskRoom {
    labels: Vec<(i64, String)>,
    members: Vec<TaskCandidate>,
}

/// Number of unfinished business (`done`/`cancelled` not counted) in the room.
fn count_open_tasks(conn: &Connection, room_id: i64) -> Result<usize> {
    let n: i64 = conn.query_row(
        "SELECT count(*) FROM tasks t JOIN plans p ON p.id = t.plan_id
         WHERE p.room_id = ?1 AND t.status NOT IN ('done', 'cancelled')",
        [room_id],
        |r| r.get(0),
    )?;
    Ok(n as usize)
}

/// Step 1: upload the labels and the candidate members (tick their labels, one query for the whole room).
fn load_task_room(conn: &Connection, room_id: i64) -> Result<TaskRoom> {
    let labels: Vec<(i64, String)> = conn
        .prepare("SELECT id, name FROM labels ORDER BY id ASC")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;

    let mut members: Vec<TaskCandidate> = conn
        .prepare(
            "SELECT mb.id, mb.app, r.master_member_id IS mb.id
             FROM members mb JOIN rooms r ON r.id = mb.room_id
             WHERE mb.room_id = ?1 AND mb.status != 'removed' AND mb.observer = 0
             ORDER BY mb.id ASC",
        )?
        .query_map([room_id], |r| {
            Ok(TaskCandidate {
                id: r.get(0)?,
                provider: Provider::parse(&r.get::<_, String>(1)?).ok(),
                is_master: r.get(2)?,
                label_ids: Vec::new(),
            })
        })?
        .collect::<Result<_, _>>()?;

    let member_labels: Vec<(i64, i64)> = conn
        .prepare(
            "SELECT ml.member_id, ml.label_id FROM member_labels ml
             JOIN members mb ON mb.id = ml.member_id
             WHERE mb.room_id = ?1 AND mb.status != 'removed' AND mb.observer = 0",
        )?
        .query_map([room_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (member_id, label_id) in member_labels {
        if let Some(c) = members.iter_mut().find(|c| c.id == member_id) {
            c.label_ids.push(label_id);
        }
    }
    Ok(TaskRoom { labels, members })
}

/// Step 2: Check the workflow and break down the employee, dependency; don't write anything into the DB.
fn prepare_tasks(
    conn: &Connection,
    room_id: i64,
    specs: &[TaskSpec],
    room: &TaskRoom,
) -> Result<Vec<PreparedTask>> {
    // Slide 1: title, ref, label, person (message in order of work).
    let mut ref_to_idx: HashMap<String, usize> = HashMap::new();
    let mut prepared: Vec<PreparedTask> = Vec::with_capacity(specs.len());
    for (idx, spec) in specs.iter().enumerate() {
        let title = spec.title.trim();
        if title.is_empty() {
            bail!("A task must have a title");
        }
        let ref_opt = spec
            .ref_id
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty());
        if let Some(r) = ref_opt
            && ref_to_idx.insert(r.to_string(), idx).is_some()
        {
            bail!("Duplicate task reference \"{r}\"");
        }

        let raw_label = spec.label.trim();
        let Some((label_id, label_name)) = room
            .labels
            .iter()
            .find(|(_, name)| text::same_name(raw_label, name))
            .cloned()
        else {
            bail!("Unknown label \"{raw_label}\"");
        };

        let provider_opt = spec
            .provider
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty());
        let member_id = if let Some(p_str) = provider_opt {
            let wanted = Provider::parse(p_str)?;
            let of_provider = || room.members.iter().filter(|c| c.provider == Some(wanted));
            of_provider()
                .find(|c| c.label_ids.contains(&label_id))
                .or_else(|| of_provider().next())
                .map(|c| c.id)
                .ok_or_else(|| anyhow!("{p_str} is not an active member of this room"))?
        } else {
            let matches: Vec<&TaskCandidate> = room
                .members
                .iter()
                .filter(|c| c.label_ids.contains(&label_id))
                .collect();
            if matches.is_empty() {
                room.members
                    .iter()
                    .find(|c| !c.is_master)
                    .or_else(|| room.members.first())
                    .map(|c| c.id)
                    .ok_or_else(|| anyhow!("No active member in this room"))?
            } else {
                matches
                    .iter()
                    .find(|c| !c.is_master)
                    .unwrap_or(&matches[0])
                    .id
            }
        };

        prepared.push(PreparedTask {
            member_id,
            label_id,
            ref_tag: ref_opt.unwrap_or(&label_name).to_string(),
            title: title.to_string(),
            brief: spec
                .brief
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .to_string(),
            deps: Vec::new(),
        });
    }

    // `ref` is in the preferred range over `#N`/`N` of availability.
    let mut batch_edges: Vec<Vec<usize>> = vec![Vec::new(); specs.len()];
    // Availability status is tracked by ID (None = Not in the room), each ID tracked once.
    let mut existing_cache: HashMap<i64, Option<String>> = HashMap::new();
    let mut existing_stmt = conn.prepare(
        "SELECT t.status FROM tasks t JOIN plans p ON p.id = t.plan_id
         WHERE t.id = ?1 AND p.room_id = ?2",
    )?;
    for (idx, (spec, task)) in specs.iter().zip(prepared.iter_mut()).enumerate() {
        let Some(after) = &spec.after else { continue };
        let mut seen_existing: HashSet<i64> = HashSet::new();
        for raw in after {
            let item = raw.trim();
            if item.is_empty() {
                continue;
            }
            if let Some(&dep_idx) = ref_to_idx.get(item) {
                if dep_idx == idx {
                    bail!("Task \"{}\" cannot depend on itself", task.title);
                }
                if !batch_edges[idx].contains(&dep_idx) {
                    batch_edges[idx].push(dep_idx);
                    task.deps.push(DepTarget::InBatch(dep_idx));
                }
            } else {
                let parsed = item
                    .strip_prefix('#')
                    .unwrap_or(item)
                    .parse::<i64>()
                    .map_err(|_| anyhow!("Dependency \"{item}\" does not exist in this room"))?;
                let status = match existing_cache.entry(parsed) {
                    Entry::Occupied(e) => e.into_mut(),
                    Entry::Vacant(e) => e.insert(
                        existing_stmt
                            .query_row(params![parsed, room_id], |r| r.get::<_, String>(0))
                            .optional()?,
                    ),
                };
                let Some(st) = status else {
                    bail!("Dependency \"{item}\" does not exist in this room");
                };
                if st == "cancelled" {
                    bail!("Dependency #{parsed} was cancelled");
                }
                if seen_existing.insert(parsed) {
                    task.deps.push(DepTarget::Existing(parsed));
                }
            }
        }
    }
    drop(existing_stmt);

    // Just check the edge of the cycle: the existing one exists, so there's no going back to the new one.
    if has_cycle(&batch_edges) {
        bail!("The task list contains a dependency cycle");
    }
    Ok(prepared)
}

/// Step 3: A transaction records the plans, tasks and dependencies and commits.
/// If the transaction is rollback, the DB remains unchanged.
fn insert_plan(conn: &Connection, room_id: i64, prepared: &[PreparedTask]) -> Result<String> {
    let tx = conn.unchecked_transaction()?;
    tx.execute("INSERT INTO plans(room_id) VALUES (?1)", [room_id])?;
    let plan_id = tx.last_insert_rowid();
    let mut task_ids = Vec::with_capacity(prepared.len());
    let mut summary_parts = Vec::with_capacity(prepared.len());
    for p in prepared {
        tx.execute(
            "INSERT INTO tasks(plan_id, member_id, label_id, title, brief, status)
             VALUES (?1, ?2, ?3, ?4, ?5, 'todo')",
            params![plan_id, p.member_id, p.label_id, p.title, p.brief],
        )?;
        let tid = tx.last_insert_rowid();
        task_ids.push(tid);
        summary_parts.push(format!("#{tid} ({})", p.ref_tag));
    }
    for (idx, p) in prepared.iter().enumerate() {
        let tid = task_ids[idx];
        for dep in &p.deps {
            let dep_id = match dep {
                DepTarget::InBatch(didx) => task_ids[*didx],
                DepTarget::Existing(eid) => *eid,
            };
            tx.execute(
                "INSERT OR IGNORE INTO task_deps(task_id, depends_on) VALUES (?1, ?2)",
                params![tid, dep_id],
            )?;
        }
    }
    // Master opened by Strix: The Hub assigns the task when the Master's turn is over.
    tx.commit()?;
    Ok(format!("Created tasks {}", summary_parts.join(", ")))
}

impl Hub {
    /// MCP tool `hub_tasks`: Master creates a plan consisting of one or more labelled tasks.
    pub fn create_tasks(&self, key: &str, specs: &[TaskSpec]) -> Result<String> {
        let m = self.member(key)?;
        self.require_execution_mode(m.id)?;
        if m.flow != "labels" {
            bail!("Tasks can only be created in label-based rooms");
        }
        if !m.is_master {
            bail!("Only the Master can create tasks");
        }
        if specs.is_empty() {
            bail!("Provide at least one task");
        }
        // Once hold the DB key for all three steps: check and write uninterrupted.
        let conn = self.conn();
        let open_count = count_open_tasks(&conn, m.room_id)?;
        if open_count + specs.len() > MAX_OPEN_TASKS {
            bail!(
                "The room has {open_count} unfinished tasks. At most {MAX_OPEN_TASKS} can be open at a time"
            );
        }
        let room = load_task_room(&conn, m.room_id)?;
        let prepared = prepare_tasks(&conn, m.room_id, specs, &room)?;
        insert_plan(&conn, m.room_id, &prepared)
    }

    /// MCP tool `hub_task_update`: update the status of a work in progress.
    pub fn update_task(
        &self,
        key: &str,
        task_id: i64,
        state: &str,
        waiting_on: Option<&str>,
        note: Option<&str>,
    ) -> Result<String> {
        let m = self.member(key)?;
        self.require_execution_mode(m.id)?;
        if !matches!(state, "done" | "waiting" | "blocked" | "cancelled") {
            bail!("State must be done, waiting, blocked, or cancelled");
        }
        let waiting_on = if state == "waiting" {
            let w = waiting_on.map(str::trim).unwrap_or("");
            if !matches!(w, "user" | "provider") {
                bail!("The waiting state requires waiting_on to be user or provider");
            }
            Some(w)
        } else {
            None
        };
        let clean_note = note.map(str::trim).filter(|n| !n.is_empty());

        let woken = {
            let conn = self.conn();
            let tx = conn.unchecked_transaction()?;
            let found: Option<(i64, String, i64)> = tx
                .query_row(
                    "SELECT t.member_id, t.status, p.room_id
                     FROM tasks t JOIN plans p ON p.id = t.plan_id
                     WHERE t.id = ?1",
                    [task_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((owner_id, current_status, task_room_id)) = found else {
                bail!("Task #{task_id} does not exist");
            };
            if task_room_id != m.room_id {
                bail!("Task #{task_id} is not in this room");
            }
            if state == "cancelled" {
                if !m.is_master {
                    bail!("Only the Master can cancel tasks");
                }
            } else if owner_id != m.id {
                bail!("Only the assignee can set this status");
            }
            if current_status == "cancelled" {
                bail!("Task #{task_id} was cancelled");
            }

            match state {
                "done" => {
                    tx.execute(
                        "UPDATE tasks
                         SET status = 'done', waiting_on = NULL,
                             finished_at = COALESCE(finished_at, unixepoch()),
                             note = COALESCE(?2, note)
                         WHERE id = ?1",
                        params![task_id, clean_note],
                    )?;
                    let in_turn = self
                        .active_turns
                        .lock()
                        .expect("active_turns")
                        .contains_key(&m.id);
                    if in_turn && current_status != "done" {
                        tx.execute(
                            "INSERT OR REPLACE INTO temp.pending_results (task_id, member_id) VALUES (?1, ?2)",
                            params![task_id, m.id],
                        )?;
                    }
                }
                "waiting" => {
                    tx.execute(
                        "UPDATE tasks
                         SET status = 'running', waiting_on = ?2, note = COALESCE(?3, note),
                             result_msg_id = NULL
                         WHERE id = ?1",
                        params![task_id, waiting_on, clean_note],
                    )?;
                }
                "blocked" => {
                    tx.execute(
                        "UPDATE tasks
                         SET status = 'blocked', waiting_on = NULL, note = COALESCE(?2, note),
                             result_msg_id = NULL
                         WHERE id = ?1",
                        params![task_id, clean_note],
                    )?;
                }
                "cancelled" => {
                    tx.execute(
                        "UPDATE tasks
                         SET status = 'cancelled', waiting_on = NULL,
                             finished_at = COALESCE(finished_at, unixepoch()),
                             note = COALESCE(?2, note)
                         WHERE id = ?1",
                        params![task_id, clean_note],
                    )?;
                    cascade_cancel_dependents(&tx, m.room_id, &[task_id])?;
                }
                _ => unreachable!(),
            }
            if state != "done" {
                tx.execute(
                    "DELETE FROM temp.pending_results WHERE task_id = ?1",
                    [task_id],
                )?;
            }
            let woken = dispatch_and_report(&tx, m.room_id)?;
            tx.commit()?;
            // The assignee reporting on its own task keeps its turn to post the explanation.
            if matches!(state, "blocked" | "cancelled") && owner_id != m.id {
                self.cancel_task_turn(owner_id, task_id);
            }
            // Write the marker after commit but still hold the key `conn` : `settle_task_turn` read the marker
            // also under `conn` (self-keyed conn -> marker) so as not to go about between the two steps.
            self.task_updated_in_turn
                .lock()
                .expect("task_updated_in_turn")
                .insert(m.id, task_id);
            woken
        };
        if !woken.is_empty() {
            self.wake(&woken);
        }
        Ok(format!("Updated task #{task_id} to {state}"))
    }

    /// Sign up to start an agent turn: save `TurnStart`, delete the `task_updated_in_turn` flag,
    /// And if it's not just a reading of the plan report, then take the opening to `running`.
    #[cfg(test)]
    pub(crate) fn begin_task_turn(&self, member_id: i64, turn: &TurnStart) -> Result<()> {
        self.register_turn(&self.conn(), member_id, turn)
    }

    // Call while holding the connection so admission cannot replace the matched turn.
    fn cancel_task_turn(&self, member: i64, task: i64) {
        if self.exec_task(member) == Some(task)
            && let Some(token) = self.agent_runs.lock().expect("agent runs").get(&member)
        {
            token.cancel();
        }
    }

    pub(crate) fn register_turn(
        &self,
        conn: &Connection,
        member_id: i64,
        turn: &TurnStart,
    ) -> Result<()> {
        let mut active = turn.clone();
        if let Some(task_id) = turn.exec_task_id {
            // A resumed writer needs the wait cleared during execution. Restore it for chat alone.
            if turn.woken_by_user {
                active.prior_waiting_on = conn
                    .query_row(
                        "SELECT waiting_on FROM tasks WHERE id = ?1 AND member_id = ?2",
                        params![task_id, member_id],
                        |r| r.get(0),
                    )
                    .optional()?
                    .flatten();
            }
            conn.execute(
                "UPDATE tasks SET status = 'running', waiting_on = NULL
                 WHERE id = ?1 AND member_id = ?2 AND status IN ('queued','running','failed')",
                params![task_id, member_id],
            )?;
        }
        self.active_turns
            .lock()
            .expect("active_turns")
            .insert(member_id, active);
        self.task_updated_in_turn
            .lock()
            .expect("task_updated_in_turn")
            .remove(&member_id);
        Ok(())
    }

    /// Record the running time, number of calls to the tool, the steps, and the last 20 tools of the turn on the opening.
    pub(crate) fn record_turn_activity(&self, member_id: i64, turn: &TurnStart) {
        if turn.exec_task_id.is_none()
            || turn.is_plan_report_only
            || turn.permission_mode == Some(crate::permissions::RoomPermissionMode::Plan)
        {
            return;
        }
        let Some(snap) = self.snapshot_activity(member_id) else {
            return;
        };
        let conn = self.conn();
        let found: Option<(i64, String)> = conn
            .query_row(
                "SELECT id, tools_json FROM tasks
                 WHERE member_id = ?1 AND status IN ('queued','running','failed')
                 ORDER BY id LIMIT 1",
                [member_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten();
        let Some((task_id, existing_tools_json)) = found else {
            return;
        };
        let mut tools: Vec<DoneTool> =
            serde_json::from_str(&existing_tools_json).unwrap_or_default();
        tools.extend(snap.recent);
        if tools.len() > MAX_RECENT {
            let drop_count = tools.len() - MAX_RECENT;
            tools.drain(..drop_count);
        }
        let tools_json = serde_json::to_string(&tools).unwrap_or_else(|_| "[]".into());
        let elapsed = snap.elapsed_secs.max(0);
        let tool_count = snap.total_tools.max(0);
        if !snap.steps.is_empty() {
            let steps_json = serde_json::to_string(&snap.steps).unwrap_or_else(|_| "[]".into());
            let _ = conn.execute(
                "UPDATE tasks
                 SET run_seconds = run_seconds + ?2, tool_count = tool_count + ?3,
                     steps_json = ?4, tools_json = ?5
                 WHERE id = ?1",
                params![task_id, elapsed, tool_count, steps_json, tools_json],
            );
        } else {
            let _ = conn.execute(
                "UPDATE tasks
                 SET run_seconds = run_seconds + ?2, tool_count = tool_count + ?3,
                     tools_json = ?4
                 WHERE id = ?1",
                params![task_id, elapsed, tool_count, tools_json],
            );
        }
    }

    /// The following working state keys (stopped, faulty, waiting, `hub_task_update`, `ASK`, `BLOCKED`, empty or finished),
    /// Then hand over the newly qualified jobs and report the plan if it's finished/blocked.
    pub(crate) fn settle_task_turn(
        &self,
        member_id: i64,
        started: Instant,
        cancelled: bool,
        turn: &TurnStart,
        reply: Option<(&str, Option<i64>)>,
        error: Option<&str>,
    ) -> Result<()> {
        let active = self
            .active_turns
            .lock()
            .expect("active_turns")
            .remove(&member_id);
        let manual_edit_denied = active.as_ref().is_some_and(|turn| turn.manual_edit_denied);
        // Read it. `resumed_at` Before you keep `conn` (Self-titled) resumed_at ->
        // conn, like `finish_turn_since` ). `agent_loop` I'm off the hook
        // `resumed_at` After you've finished writing it, just read it again.
        let stopped = cancelled
            || self
                .resumed_at
                .lock()
                .expect("resumed at")
                .get(&member_id)
                .is_some_and(|t| *t >= started);
        let (reply, result_msg_id) = match reply {
            Some((body, id)) => (Some(body), id),
            None => (None, None),
        };

        let mut woken = Vec::new();
        {
            let conn = self.conn();
            // Take the marker while holding `conn` (conn -> marker); take it even when leaving early below.
            let updated_task = self
                .task_updated_in_turn
                .lock()
                .expect("task_updated_in_turn")
                .remove(&member_id);
            let member_meta: Option<(i64, String, String, String)> = conn
                .query_row(
                    "SELECT m.room_id, r.flow, m.label, m.status
                     FROM members m JOIN rooms r ON r.id = m.room_id
                     WHERE m.id = ?1",
                    [member_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((room_id, flow, member_label, member_status)) = member_meta else {
                return Ok(());
            };
            if flow != "labels" {
                return Ok(());
            }

            let tx = conn.unchecked_transaction()?;
            // The result is a completed response, the same transaction as the dependency release.
            if !stopped
                && error.is_none()
                && let Some(msg_id) = result_msg_id
                && matches!(decide_task_reply(reply), TaskTurnDecision::Done { .. })
            {
                tx.execute(
                    "UPDATE tasks SET result_msg_id = ?2
                     WHERE member_id = ?1 AND status = 'done'
                       AND id IN (SELECT task_id FROM temp.pending_results WHERE member_id = ?1)",
                    params![member_id, msg_id],
                )?;
            }
            // The last posted response (or no turn): release the dependent, assign at the bottom.
            tx.execute(
                "DELETE FROM temp.pending_results WHERE member_id = ?1",
                [member_id],
            )?;
            if member_status != "removed"
                && let Some(turn_task_id) = turn.exec_task_id
                && let Some((task_id, label_name, title)) = tx
                    .query_row(
                        "SELECT t.id, l.name, t.title
                         FROM tasks t JOIN labels l ON l.id = t.label_id
                         WHERE t.id = ?1 AND t.member_id = ?2 AND t.status IN ('queued','running','failed')",
                        params![turn_task_id, member_id],
                        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
                    )
                    .optional()?
            {
                // The right to question is only necessary if the decision has not been determined by the stop/error.
                let has_pending_permission =
                    !stopped && error.is_none() && has_pending_for_task(&tx, task_id)?;
                let decision = decide_task_turn(&TaskTurnInput {
                    stopped,
                    error,
                    has_pending_permission,
                    mcp_updated_this_task: updated_task == Some(task_id),
                    woken_by_user: turn.woken_by_user,
                    manual_edit_denied,
                    reply,
                });
                match decision {
                    TaskTurnDecision::Requeue => {
                        tx.execute(
                            "UPDATE tasks SET status = 'queued', waiting_on = NULL WHERE id = ?1",
                            [task_id],
                        )?;
                        let has_wake: bool = tx.query_row(
                            "SELECT EXISTS(SELECT 1 FROM temp.pending_assignments WHERE task_id = ?1)",
                            [task_id],
                            |r| r.get(0),
                        )?;
                        if !has_wake {
                            let body = format!(
                                "Resuming task #{task_id} for @{member_label} ({label_name}): {title}"
                            );
                            let msg_id = insert_message(
                                &tx,
                                room_id,
                                None,
                                "event",
                                &body,
                                None,
                                "labels",
                                Some(task_id),
                            )?;
                            woken.extend(deliver_assignment(&tx, room_id, msg_id, member_id)?);
                        }
                    }
                    TaskTurnDecision::Fail { note } => {
                        tx.execute(
                            "UPDATE tasks SET status = 'failed', waiting_on = NULL, note = ?2 WHERE id = ?1",
                            params![task_id, note],
                        )?;
                    }
                    TaskTurnDecision::KeepRunningPendingPermission => {
                        tx.execute(
                            "UPDATE tasks SET status = 'running', waiting_on = NULL WHERE id = ?1",
                            [task_id],
                        )?;
                    }
                    TaskTurnDecision::KeepTaskState => {
                        if updated_task != Some(task_id)
                            && let Some(wait) = active.and_then(|turn| turn.prior_waiting_on)
                        {
                            tx.execute("UPDATE tasks SET waiting_on = ?2 WHERE id = ?1", params![task_id, wait])?;
                        }
                    }
                    TaskTurnDecision::Ask { note } => {
                        // `reply` I'm sure there's a decision to be made. `Ask`.
                        let mentions = text::mentions(reply.unwrap_or_default());
                        let mentions_other_provider =
                            room_members(&tx, room_id)?.into_iter().any(|rm| {
                                rm.id != member_id
                                    && !rm.observer
                                    && rm.role.is_some()
                                    && mentioned(&mentions, &rm)
                            });
                        tx.execute(
                            "UPDATE tasks SET status = 'running', waiting_on = ?2, note = ?3 WHERE id = ?1",
                            params![task_id, ask_waiting_on(mentions_other_provider), note],
                        )?;
                    }
                    TaskTurnDecision::Blocked { note } => {
                        tx.execute(
                            "UPDATE tasks SET status = 'blocked', waiting_on = NULL, note = ?2 WHERE id = ?1",
                            params![task_id, note],
                        )?;
                    }
                    TaskTurnDecision::Done { note } => {
                        tx.execute(
                            "UPDATE tasks
                             SET status = 'done', waiting_on = NULL,
                                 finished_at = COALESCE(finished_at, unixepoch()), note = ?2,
                                 result_msg_id = ?3
                             WHERE id = ?1",
                            params![task_id, note, result_msg_id],
                        )?;
                    }
                }
            }

            let dispatch_woken = dispatch_and_report_for(&tx, room_id, Some(member_id))?;
            for id in dispatch_woken {
                if !woken.contains(&id) {
                    woken.push(id);
                }
            }
            tx.commit()?;
        }
        if !woken.is_empty() {
            self.wake(&woken);
        }
        Ok(())
    }

    /// When the Hub starts: bring the current `running` of Agent Strix open to `queued`,
    /// And make sure everything that `queued` hasn't got a wake-up call in the inbox has a callback.
    pub fn reset_interrupted_tasks(&self) -> Result<usize> {
        let (reset_count, woken) = {
            let conn = self.conn();
            let tx = conn.unchecked_transaction()?;
            let reset_count = tx.execute(
                "UPDATE tasks SET status = 'queued', waiting_on = NULL
                 WHERE status = 'running'
                   AND NOT EXISTS (
                       SELECT 1 FROM permission_requests p
                       WHERE p.task_id = tasks.id AND p.member_id = tasks.member_id
                         AND p.provider = 'antigravity' AND p.status = 'pending'
                         AND p.created_at >= unixepoch() - ?1
                         AND json_extract(p.input_json, '$.provider_approval') IS NOT 1
                   )
                   AND member_id IN (SELECT id FROM members WHERE launched_by_hub = 1 AND status != 'removed')",
                [REQUEST_TTL_SECS],
            )?;
            let need_wake: Vec<(i64, i64, i64, String, String, String)> = tx
                .prepare(
                    "SELECT t.id, t.member_id, p.room_id, m.label, l.name, t.title
                     FROM tasks t
                     JOIN plans p ON p.id = t.plan_id
                     JOIN members m ON m.id = t.member_id
                     JOIN labels l ON l.id = t.label_id
                     WHERE t.status = 'queued'
                       AND m.launched_by_hub = 1
                       AND m.status != 'removed'
                       AND NOT EXISTS(
                           SELECT 1 FROM temp.pending_assignments WHERE task_id = t.id
                       )
                     ORDER BY t.id ASC",
                )?
                .query_map([], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                })?
                .collect::<Result<_, _>>()?;
            let mut woken = Vec::new();
            // The hub shut down in the middle of the turn has hit `done` so the dependencies are not assigned: assign now.
            let rooms: Vec<i64> = tx
                .prepare(
                    "SELECT DISTINCT p.room_id FROM plans p JOIN tasks t ON t.plan_id = p.id
                     WHERE t.status = 'todo' OR p.reported_at IS NULL",
                )?
                .query_map([], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            for rid in rooms {
                woken.extend(dispatch_and_report(&tx, rid)?);
            }
            let mut seen_members: HashSet<i64> = HashSet::new();
            for (tid, mid, rid, mlabel, lname, title) in need_wake {
                if !seen_members.insert(mid) {
                    continue;
                }
                let body = format!("Resuming task #{tid} for @{mlabel} ({lname}): {title}");
                let msg_id =
                    insert_message(&tx, rid, None, "event", &body, None, "labels", Some(tid))?;
                for id in deliver_assignment(&tx, rid, msg_id, mid)? {
                    if !woken.contains(&id) {
                        woken.push(id);
                    }
                }
            }
            tx.commit()?;
            (reset_count, woken)
        };
        if !woken.is_empty() {
            self.wake(&woken);
        }
        Ok(reset_count)
    }

    /// A list of plans and tasks of a room to display on the interface.
    pub fn room_tasks(&self, code: &str) -> Result<Vec<PlanView>> {
        let conn = self.conn();
        let rid = room_id(&conn, code)?;
        let raw_plans: Vec<(i64, Option<i64>, i64)> = conn
            .prepare(
                "SELECT id, message_id, created_at FROM plans WHERE room_id = ?1 ORDER BY id ASC",
            )?
            .query_map([rid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        if raw_plans.is_empty() {
            return Ok(Vec::new());
        }

        let mut incomplete_deps: HashMap<i64, Vec<String>> = HashMap::new();
        let mut dep_stmt = conn.prepare(
            "SELECT d.task_id, l.name
             FROM task_deps d
             JOIN tasks t ON t.id = d.task_id
             JOIN plans p ON p.id = t.plan_id
             JOIN tasks dep ON dep.id = d.depends_on
             JOIN labels l ON l.id = dep.label_id
             WHERE p.room_id = ?1
               AND (dep.status != 'done' OR dep.id IN (SELECT task_id FROM temp.pending_results))
             ORDER BY dep.id ASC",
        )?;
        for row in
            dep_stmt.query_map([rid], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?
        {
            let (tid, label) = row?;
            incomplete_deps.entry(tid).or_default().push(label);
        }

        let pending_perm_tasks: HashSet<i64> = conn
            .prepare(
                "SELECT DISTINCT task_id FROM permission_requests
                 WHERE room_id = ?1 AND task_id IS NOT NULL AND status = 'pending' AND created_at >= unixepoch() - ?2",
            )?
            .query_map(params![rid, REQUEST_TTL_SECS], |r| r.get(0))?
            .collect::<Result<_, _>>()?;

        struct RawTask {
            id: i64,
            plan_id: i64,
            member_id: i64,
            provider: String,
            label: String,
            title: String,
            brief: String,
            status: String,
            waiting_on: Option<String>,
            note: Option<String>,
            run_seconds: i64,
            tool_count: i64,
            steps_json: String,
            tools_json: String,
        }
        let raw_tasks: Vec<RawTask> = conn
            .prepare(
                "SELECT t.id, t.plan_id, t.member_id, m.label, l.name, t.title, t.brief,
                        t.status, t.waiting_on, t.note, t.run_seconds, t.tool_count,
                        t.steps_json, t.tools_json
                 FROM tasks t
                 JOIN plans p ON p.id = t.plan_id
                 JOIN members m ON m.id = t.member_id
                 JOIN labels l ON l.id = t.label_id
                 WHERE p.room_id = ?1
                 ORDER BY t.id ASC",
            )?
            .query_map([rid], |r| {
                Ok(RawTask {
                    id: r.get(0)?,
                    plan_id: r.get(1)?,
                    member_id: r.get(2)?,
                    provider: r.get(3)?,
                    label: r.get(4)?,
                    title: r.get(5)?,
                    brief: r.get(6)?,
                    status: r.get(7)?,
                    waiting_on: r.get(8)?,
                    note: r.get(9)?,
                    run_seconds: r.get(10)?,
                    tool_count: r.get(11)?,
                    steps_json: r.get(12)?,
                    tools_json: r.get(13)?,
                })
            })?
            .collect::<Result<_, _>>()?;

        let mut by_plan: HashMap<i64, Vec<TaskView>> = HashMap::new();
        for rt in raw_tasks {
            let (state, waiting_for) = match rt.status.as_str() {
                "todo" => match incomplete_deps.get(&rt.id) {
                    Some(labels) if !labels.is_empty() => {
                        ("waiting_dep".to_string(), Some(labels.join(", ")))
                    }
                    _ => ("todo".to_string(), None),
                },
                "running" => {
                    if pending_perm_tasks.contains(&rt.id)
                        || rt.waiting_on.as_deref() == Some("user")
                    {
                        ("needs_user".to_string(), None)
                    } else if rt.waiting_on.as_deref() == Some("provider") {
                        let target = find_target_provider(
                            &conn,
                            rid,
                            rt.id,
                            rt.member_id,
                            rt.note.as_deref(),
                        )?;
                        ("waiting_provider".to_string(), target)
                    } else {
                        ("running".to_string(), None)
                    }
                }
                other => (other.to_string(), None),
            };
            let steps: Vec<Step> = serde_json::from_str(&rt.steps_json).unwrap_or_default();
            let tools: Vec<DoneTool> = serde_json::from_str(&rt.tools_json).unwrap_or_default();
            by_plan.entry(rt.plan_id).or_default().push(TaskView {
                id: rt.id,
                member_id: rt.member_id,
                provider: rt.provider,
                label: rt.label,
                title: rt.title,
                brief: rt.brief,
                state,
                waiting_for,
                note: rt.note,
                run_seconds: rt.run_seconds,
                tool_count: rt.tool_count,
                steps,
                tools,
            });
        }

        Ok(raw_plans
            .into_iter()
            .map(|(id, message_id, created_at)| PlanView {
                id,
                message_id,
                created_at,
                tasks: by_plan.remove(&id).unwrap_or_default(),
            })
            .collect())
    }

    /// User interaction on one thing: `retry`, `cancel` or `done`.
    pub fn task_action(&self, task_id: i64, action: &str) -> Result<()> {
        if !matches!(action, "retry" | "cancel" | "done") {
            bail!("Action must be retry, cancel, or done");
        }
        let woken = {
            let conn = self.conn();
            let tx = conn.unchecked_transaction()?;
            let found: Option<(i64, i64, i64, String, String, String, String)> = tx
                .query_row(
                    "SELECT t.plan_id, t.member_id, p.room_id, t.status, m.label, m.status, l.name
                     FROM tasks t
                     JOIN plans p ON p.id = t.plan_id
                     JOIN members m ON m.id = t.member_id
                     JOIN labels l ON l.id = t.label_id
                     WHERE t.id = ?1",
                    [task_id],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                        ))
                    },
                )
                .optional()?;
            let Some((plan_id, member_id, room_id, status, m_label, m_status, label_name)) = found
            else {
                bail!("Task #{task_id} does not exist");
            };
            let title: String =
                tx.query_row("SELECT title FROM tasks WHERE id = ?1", [task_id], |r| {
                    r.get(0)
                })?;

            let woken = match action {
                "retry" => {
                    if !matches!(status.as_str(), "failed" | "blocked") {
                        bail!("Only failed or blocked tasks can be retried");
                    }
                    if m_status == "removed" {
                        bail!("{m_label} has left the room");
                    }
                    tx.execute(
                        "UPDATE tasks
                         SET status = 'queued', note = NULL, waiting_on = NULL, finished_at = NULL
                         WHERE id = ?1",
                        [task_id],
                    )?;
                    tx.execute(
                        "UPDATE plans SET reported_at = NULL WHERE id = ?1",
                        [plan_id],
                    )?;
                    let body =
                        format!("Retrying task #{task_id} for @{m_label} ({label_name}): {title}");
                    let msg_id = insert_message(
                        &tx,
                        room_id,
                        None,
                        "event",
                        &body,
                        None,
                        "labels",
                        Some(task_id),
                    )?;
                    deliver_assignment(&tx, room_id, msg_id, member_id)?
                }
                "cancel" => {
                    if matches!(status.as_str(), "done" | "cancelled") {
                        bail!("Task #{task_id} already has status {status}");
                    }
                    tx.execute(
                        "UPDATE tasks
                         SET status = 'cancelled', waiting_on = NULL,
                             finished_at = COALESCE(finished_at, unixepoch())
                         WHERE id = ?1",
                        [task_id],
                    )?;
                    cascade_cancel_dependents(&tx, room_id, &[task_id])?;
                    dispatch_and_report(&tx, room_id)?
                }
                "done" => {
                    if status == "cancelled" {
                        bail!("Task #{task_id} was cancelled");
                    }
                    tx.execute(
                        "UPDATE tasks
                         SET status = 'done', waiting_on = NULL,
                             finished_at = COALESCE(finished_at, unixepoch())
                         WHERE id = ?1",
                        [task_id],
                    )?;
                    dispatch_and_report(&tx, room_id)?
                }
                _ => unreachable!(),
            };
            tx.commit()?;
            if action == "cancel" {
                self.cancel_task_turn(member_id, task_id);
            }
            woken
        };
        if !woken.is_empty() {
            self.wake(&woken);
        }
        Ok(())
    }
}

/// Test: assign the task as soon as the Master's turn ends.
#[cfg(test)]
impl Hub {
    pub(crate) fn dispatch_for_test(&self, code: &str) {
        let room_id = self.room_info(code).unwrap().id;
        dispatch_and_report(&self.conn(), room_id).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::{db, hub::NewRoomProvider};

    fn hub() -> Hub {
        Hub::new(db::open_in_memory().unwrap(), "http://127.0.0.1:7777")
    }

    /// Default input: no stops, no errors, no waiting for permissions, no updates to the MCP, no answers.
    fn input<'a>(reply: Option<&'a str>) -> TaskTurnInput<'a> {
        TaskTurnInput {
            stopped: false,
            error: None,
            has_pending_permission: false,
            mcp_updated_this_task: false,
            woken_by_user: false,
            manual_edit_denied: false,
            reply,
        }
    }

    #[test]
    fn decide_stopped_beats_everything() {
        let i = TaskTurnInput {
            stopped: true,
            error: Some("failed"),
            has_pending_permission: true,
            mcp_updated_this_task: true,
            ..input(Some("DONE"))
        };
        assert_eq!(decide_task_turn(&i), TaskTurnDecision::Requeue);
    }

    #[test]
    fn decide_error_beats_pending_mcp_and_reply() {
        let i = TaskTurnInput {
            error: Some("timed out\ndetails"),
            has_pending_permission: true,
            mcp_updated_this_task: true,
            ..input(Some("DONE"))
        };
        assert_eq!(
            decide_task_turn(&i),
            TaskTurnDecision::Fail {
                note: "timed out details".into()
            }
        );
        // There are no letters: default note.
        let blank = TaskTurnInput {
            error: Some("  "),
            ..input(None)
        };
        assert_eq!(
            decide_task_turn(&blank),
            TaskTurnDecision::Fail {
                note: "Agent turn failed".into()
            }
        );
    }

    #[test]
    fn decide_pending_permission_beats_mcp_update_and_reply() {
        let i = TaskTurnInput {
            has_pending_permission: true,
            mcp_updated_this_task: true,
            ..input(Some("DONE"))
        };
        assert_eq!(
            decide_task_turn(&i),
            TaskTurnDecision::KeepRunningPendingPermission
        );
    }

    #[test]
    fn decide_mcp_update_beats_reply() {
        for reply in [
            Some("DONE by mistake"),
            Some("ASK what now?"),
            Some("BLOCKED"),
            Some(" "),
            None,
        ] {
            let i = TaskTurnInput {
                mcp_updated_this_task: true,
                ..input(reply)
            };
            assert_eq!(decide_task_turn(&i), TaskTurnDecision::KeepTaskState);
        }
    }

    #[test]
    fn decide_reply_branches() {
        assert_eq!(
            decide_task_turn(&input(Some("ASK which color should I use?"))),
            TaskTurnDecision::Ask {
                note: Some("ASK which color should I use?".into())
            }
        );
        assert_eq!(
            decide_task_turn(&input(Some("**BLOCKED** API is missing"))),
            TaskTurnDecision::Blocked {
                note: Some("**BLOCKED** API is missing".into())
            }
        );
        assert_eq!(
            decide_task_turn(&input(Some("DONE finished"))),
            TaskTurnDecision::Done {
                note: Some("DONE finished".into())
            }
        );
        // The keyword only counts when standing alone: "ASKING" is the usual answer.
        assert!(matches!(
            decide_task_turn(&input(Some("ASKING again later"))),
            TaskTurnDecision::Done { .. }
        ));
        // Empty or blank or no answer -> failed.
        let empty = TaskTurnDecision::Fail {
            note: "Empty response".into(),
        };
        assert_eq!(decide_task_turn(&input(None)), empty);
        assert_eq!(decide_task_turn(&input(Some(""))), empty);
        assert_eq!(decide_task_turn(&input(Some("  \n "))), empty);
    }

    #[test]
    fn ask_waiting_on_follows_mentions() {
        assert_eq!(ask_waiting_on(true), "provider");
        assert_eq!(ask_waiting_on(false), "user");
    }

    fn label_id(h: &Hub, name: &str) -> i64 {
        h.list_labels()
            .unwrap()
            .into_iter()
            .find(|l| l.name == name)
            .unwrap()
            .id
    }

    fn member_key(h: &Hub, id: i64) -> String {
        h.conn()
            .query_row("SELECT session_key FROM members WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .unwrap()
    }

    fn setup_room(h: &Hub) -> (String, i64, String, i64, String) {
        setup_room_with_worker(h, "antigravity")
    }

    fn setup_room_with_worker(h: &Hub, provider: &str) -> (String, i64, String, i64, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_string_lossy().into_owned();
        // Keep the path existing in the DB: Temporary directory needed only to create space.
        let room = h
            .create_labels_room(
                &path,
                &[
                    NewRoomProvider {
                        provider: "claude".into(),
                        master: true,
                        label_ids: vec![
                            label_id(h, "Planning"),
                            label_id(h, "Code"),
                            label_id(h, "Testing"),
                        ],
                        model: None,
                        effort: None,
                    },
                    NewRoomProvider {
                        provider: provider.into(),
                        master: false,
                        label_ids: vec![label_id(h, "Design"), label_id(h, "Design review")],
                        model: None,
                        effort: None,
                    },
                ],
            )
            .unwrap();
        let ms = h.members(&room.code).unwrap();
        let claude = ms.iter().find(|m| m.label == "Claude").unwrap().id;
        let worker = ms.iter().find(|m| !m.master).unwrap().id;
        let ck = member_key(h, claude);
        let wk = member_key(h, worker);
        h.read(&ck).unwrap();
        h.read(&wk).unwrap();
        (room.code, claude, ck, worker, wk)
    }

    fn spec(ref_id: Option<&str>, label: &str, title: &str, after: Option<Vec<&str>>) -> TaskSpec {
        TaskSpec {
            ref_id: ref_id.map(str::to_string),
            label: label.to_string(),
            provider: None,
            title: title.to_string(),
            brief: Some(format!("Details for {title}")),
            after: after.map(|a| a.into_iter().map(str::to_string).collect()),
        }
    }

    fn assigned_worker(h: &Hub, label: &str) -> (String, i64, i64, String) {
        let (room, master, key, worker, wk) = setup_room_with_worker(h, "codex");
        let mut task = spec(None, label, "Work", None);
        task.provider = Some("codex".into());
        h.create_tasks(&key, &[task]).unwrap();
        h.dispatch_for_test(&room);
        (room, master, worker, wk)
    }

    #[tokio::test]
    async fn editing_turn_reserves_writer_only_after_admission_and_releases_on_cancel() {
        let h = hub();
        let (room, master, worker, _) = assigned_worker(&h, "Code");
        let sem = tokio::sync::Semaphore::new(2);
        let running = std::sync::Mutex::new(std::collections::HashMap::new());
        let token = tokio_util::sync::CancellationToken::new();
        let other = tokio_util::sync::CancellationToken::new();
        let rid = h.agent_job(worker).unwrap().unwrap().room_id;
        running.lock().unwrap().insert(master, (rid, true));
        let admit = || crate::agents::acquire_agent_turn(&h, &sem, &running, worker, &token);
        assert!(admit().await.unwrap().is_none());
        assert_eq!(task_status(&h, 1), "queued");
        running.lock().unwrap().clear();
        let (_permit, job, turn) = admit().await.unwrap().unwrap();
        assert_eq!(turn.exec_task_id, Some(1));
        assert!(job.can_write);
        let policy = || h.write_policy(&h.conn(), rid, worker).unwrap();
        assert_eq!(policy(), crate::permissions::WritePolicy::Full);
        assert!(
            h.members(&room)
                .unwrap()
                .iter()
                .any(|m| m.id == worker && m.writer)
        );
        assert!(
            crate::agents::acquire_agent_turn(&h, &sem, &running, master, &other)
                .await
                .unwrap()
                .is_none()
        );
        h.agent_runs
            .lock()
            .unwrap()
            .extend([(worker, token.clone()), (master, other.clone())]);
        h.task_action(1, "cancel").unwrap();
        assert!(token.is_cancelled());
        assert!(!other.is_cancelled());
        assert!(matches!(
            policy(),
            crate::permissions::WritePolicy::StrixOnly { .. }
        ));
        assert!(!h.agent_job(worker).unwrap().unwrap().can_write);
    }

    #[test]
    fn side_mentions_preserve_waiting_and_failed_tasks_and_user_answers_resume() {
        for label in ["Code", "Testing"] {
            for (reply, resumes) in [
                ("ASK @Claude help", false),
                ("ASK which color?", true),
                ("", false),
            ] {
                let h = hub();
                let (room, _, worker, key) = assigned_worker(&h, label);
                let turn = h.turn_start(worker).unwrap();
                h.begin_task_turn(worker, &turn).unwrap();
                assert_eq!(
                    h.agent_job(worker).unwrap().unwrap().can_write,
                    label == "Code"
                );
                h.read(&key).unwrap();
                h.settle_task_turn(
                    worker,
                    Instant::now(),
                    false,
                    &turn,
                    Some((reply, None)),
                    None,
                )
                .unwrap();
                let state = || {
                    h.conn()
                        .query_row(
                            "SELECT status,waiting_on,note FROM tasks WHERE id=1",
                            [],
                            |r| {
                                Ok((
                                    r.get::<_, String>(0)?,
                                    r.get::<_, Option<String>>(1)?,
                                    r.get::<_, Option<String>>(2)?,
                                ))
                            },
                        )
                        .unwrap()
                };
                let before = state();
                h.post_user(&room, "@Codex blue").unwrap();
                let next = h.turn_start(worker).unwrap();
                assert_eq!(next.exec_task_id, resumes.then_some(1));
                h.begin_task_turn(worker, &next).unwrap();
                assert_eq!(
                    h.agent_job(worker).unwrap().unwrap().can_write,
                    resumes && label == "Code"
                );
                h.read(&key).unwrap();
                h.settle_task_turn(
                    worker,
                    Instant::now(),
                    false,
                    &next,
                    Some(("DONE answered", None)),
                    None,
                )
                .unwrap();
                assert_eq!(state(), before);
                if reply.is_empty() {
                    h.task_action(1, "retry").unwrap();
                    assert_eq!(h.turn_start(worker).unwrap().exec_task_id, Some(1));
                }
            }
        }
    }

    #[test]
    fn assignee_blocking_its_own_task_keeps_its_turn() {
        let h = hub();
        let (_, _, worker, key) = assigned_worker(&h, "Code");
        let turn = h.turn_start(worker).unwrap();
        h.begin_task_turn(worker, &turn).unwrap();
        let token = tokio_util::sync::CancellationToken::new();
        h.agent_runs.lock().unwrap().insert(worker, token.clone());
        h.update_task(&key, 1, "blocked", None, Some("need API key"))
            .unwrap();
        assert!(!token.is_cancelled());
    }

    #[test]
    fn provider_reply_resumes_task_waiting_on_provider() {
        let h = hub();
        let (room, master, worker, key) = assigned_worker(&h, "Code");
        let turn = h.turn_start(worker).unwrap();
        h.begin_task_turn(worker, &turn).unwrap();
        h.update_task(&key, 1, "waiting", Some("provider"), Some("which schema?"))
            .unwrap();
        h.read(&key).unwrap();
        let reply = Some(("ASK @Claude which schema?", None));
        h.settle_task_turn(worker, Instant::now(), false, &turn, reply, None)
            .unwrap();
        h.post_agent(&member_key(&h, master), "@Codex use v2", None)
            .unwrap();
        assert!(h.room_tasks(&room).is_ok());
        assert_eq!(h.turn_start(worker).unwrap().exec_task_id, Some(1));
    }

    #[test]
    fn user_wake_resumes_task_after_its_permission_request_expires() {
        let h = hub();
        let (room, _, worker, key) = assigned_worker(&h, "Code");
        let turn = h.turn_start(worker).unwrap();
        h.begin_task_turn(worker, &turn).unwrap();
        h.read(&key).unwrap();
        h.add_permission_requests(
            worker,
            &[crate::permissions::Denial {
                tool_name: "Bash".into(),
                input: serde_json::json!({"command":"cargo test"}),
            }],
        )
        .unwrap();
        let reply = Some(("waiting", None));
        h.settle_task_turn(worker, Instant::now(), false, &turn, reply, None)
            .unwrap();
        h.post_user(&room, "@Codex continue").unwrap();
        assert_eq!(h.turn_start(worker).unwrap().exec_task_id, None);
        h.conn()
            .execute(
                "UPDATE permission_requests SET created_at = created_at - ?1",
                [REQUEST_TTL_SECS + 60],
            )
            .unwrap();
        assert_eq!(h.turn_start(worker).unwrap().exec_task_id, Some(1));
    }

    #[test]
    fn waiting_inside_the_turn_ends_the_write_grant() {
        let h = hub();
        let (_, _, worker, key) = assigned_worker(&h, "Code");
        let turn = h.turn_start(worker).unwrap();
        assert_eq!(turn.exec_task_id, Some(1));
        h.begin_task_turn(worker, &turn).unwrap();
        assert!(h.agent_job(worker).unwrap().unwrap().can_write);
        h.update_task(&key, 1, "waiting", Some("user"), Some("which color?"))
            .unwrap();
        assert!(!h.agent_job(worker).unwrap().unwrap().can_write);
    }

    #[test]
    fn permission_decision_resumes_same_task_but_side_mention_does_not() {
        let h = hub();
        let (room, _, worker, key) = assigned_worker(&h, "Code");
        let turn = h.turn_start(worker).unwrap();
        h.begin_task_turn(worker, &turn).unwrap();
        h.read(&key).unwrap();
        let req = h
            .add_permission_requests(
                worker,
                &[crate::permissions::Denial {
                    tool_name: "Bash".into(),
                    input: serde_json::json!({"command":"cargo test"}),
                }],
            )
            .unwrap()[0];
        h.settle_task_turn(
            worker,
            Instant::now(),
            false,
            &turn,
            Some(("waiting", None)),
            None,
        )
        .unwrap();
        h.post_user(&room, "@Codex status?").unwrap();
        let side = h.turn_start(worker).unwrap();
        assert_eq!(side.exec_task_id, None);
        h.begin_task_turn(worker, &side).unwrap();
        assert!(!h.agent_job(worker).unwrap().unwrap().can_write);
        h.read(&key).unwrap();
        h.settle_task_turn(
            worker,
            Instant::now(),
            false,
            &side,
            Some(("waiting", None)),
            None,
        )
        .unwrap();
        h.decide_permission(req, "once", None, None).unwrap();
        let resumed = h.turn_start(worker).unwrap();
        assert_eq!(resumed.exec_task_id, Some(1));
        h.begin_task_turn(worker, &resumed).unwrap();
        assert!(h.agent_job(worker).unwrap().unwrap().can_write);
    }

    #[tokio::test]
    async fn review_regression_plan_assignment_alone_skips_admission() {
        use crate::permissions::RoomPermissionMode;
        let h = hub();
        let (code, _, key, worker, _) = setup_room_with_worker(&h, "codex");
        h.create_tasks(&key, &[spec(None, "Design", "Prepare UI", None)])
            .unwrap();
        h.dispatch_for_test(&code);
        assert!(h.has_wake(worker).unwrap());
        h.set_room_permission_mode(&code, RoomPermissionMode::Plan)
            .unwrap();
        h.conn()
            .execute(
                "UPDATE members SET cli_session_id = 'old-thread', session_tokens = ?2,
                 session_context_window = 128000 WHERE id = ?1",
                rusqlite::params![worker, crate::agents::session_rollover_limit()],
            )
            .unwrap();
        let session_state = || {
            h.conn()
                .query_row(
                    "SELECT cli_session_id, session_tokens, session_context_window, read_upto_msg_id,
                            summary_seen_version, (SELECT count(*) FROM messages WHERE kind = 'event')
                     FROM members WHERE id = ?1",
                    [worker],
                    |r| {
                        Ok((
                            r.get::<_, Option<String>>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, Option<i64>>(2)?,
                            r.get::<_, Option<i64>>(3)?,
                            r.get::<_, i64>(4)?,
                            r.get::<_, i64>(5)?,
                        ))
                    },
                )
                .unwrap()
        };
        let before = session_state();
        let sem = tokio::sync::Semaphore::new(1);
        let running = Default::default();
        let cancel = tokio_util::sync::CancellationToken::new();
        let admit = || crate::agents::acquire_agent_turn(&h, &sem, &running, worker, &cancel);
        assert!(admit().await.unwrap().is_none());
        assert_eq!(session_state(), before);
        assert!(!h.has_wake(worker).unwrap());
        assert_eq!(task_status(&h, 1), "queued");
        assert_eq!(sem.available_permits(), 1);
        h.post_user(&code, "@Codex outline the design").unwrap();
        let (_, job, plan) = admit().await.unwrap().unwrap();
        assert!(plan.woken_by_user && plan.task_id.is_none());
        assert!(job.session.is_none());
        assert_eq!(session_state().1, 0);
    }

    #[test]
    fn review_regression_final_manual_denial_blocks_dependents() {
        let h = hub();
        let (code, master, key, _, _) = setup_room_with_worker(&h, "codex");
        h.set_room_permission_mode(&code, crate::permissions::RoomPermissionMode::Manual)
            .unwrap();
        h.create_tasks(
            &key,
            &[
                spec(Some("code"), "Code", "Implement", None),
                spec(None, "Design", "Review", Some(vec!["code"])),
            ],
        )
        .unwrap();
        h.dispatch_for_test(&code);
        let turn = h.turn_start(master).unwrap();
        h.begin_task_turn(master, &turn).unwrap();
        h.read(&key).unwrap();
        let denial = crate::permissions::Denial {
            tool_name: "Write".into(),
            input: serde_json::json!({"file_path":"ui.txt","content":"change"}),
        };
        assert!(h.add_turn_denials(master, &[denial], 0).unwrap().is_empty());
        h.settle_task_turn(
            master,
            Instant::now(),
            false,
            &turn,
            Some(("The file could not be changed.", None)),
            None,
        )
        .unwrap();
        assert_eq!(task_status(&h, turn.task_id.unwrap()), "blocked");
        assert_eq!(task_status(&h, 2), "todo");
    }

    #[test]
    fn review_regression_plan_freezes_task_briefing() {
        use crate::permissions::RoomPermissionMode;
        let h = hub();
        let (code, _, key, worker, worker_key) = setup_room_with_worker(&h, "codex");
        let execution = h.turn_start(worker).unwrap();
        h.begin_task_turn(worker, &execution).unwrap();
        h.set_room_permission_mode(&code, RoomPermissionMode::Plan)
            .unwrap();
        h.create_tasks(&key, &[spec(None, "Design", "Late task", None)])
            .unwrap();
        h.dispatch_for_test(&code);
        assert!(!h.read(&worker_key).unwrap().contains("Late task"));
        let plan = h.turn_start(worker).unwrap();
        h.begin_task_turn(worker, &plan).unwrap();
        h.conn()
            .execute("UPDATE tasks SET brief = 'Later revision'", [])
            .unwrap();
        let text = h.read(&worker_key).unwrap();
        assert!(
            text.contains("Late task") && !text.contains("Later revision"),
            "{text}"
        );
        assert!(
            !h.preview_isolated_briefing(&worker_key)
                .unwrap()
                .text
                .contains("Later revision")
        );
        h.set_room_permission_mode(&code, RoomPermissionMode::Auto)
            .unwrap();
        h.post_user(&code, "Proceed").unwrap();
        h.begin_task_turn(worker, &h.turn_start(worker).unwrap())
            .unwrap();
        assert!(h.read(&worker_key).unwrap().contains("Later revision"));
    }

    #[tokio::test]
    async fn review_regression_manual_invalid_edits_keep_dependents_waiting() {
        for input in [
            serde_json::json!({"file_path":"ui.txt"}),
            serde_json::json!({"file_path":"ui.txt","content":"x".repeat(20_001)}),
        ] {
            check_manual_denial(input, false, "Code").await;
        }
    }

    #[tokio::test]
    async fn review_regression_manual_denial_keeps_dependents_waiting() {
        check_manual_denial(
            serde_json::json!({"file_path":"ui.txt","content":"change"}),
            true,
            "Code",
        )
        .await;
    }

    #[tokio::test]
    async fn manual_writer_policy_denial_keeps_dependents_waiting() {
        check_manual_denial(
            serde_json::json!({"file_path":"ui.txt","content":"change"}),
            false,
            "Testing",
        )
        .await;
    }

    async fn check_manual_denial(input: serde_json::Value, expect_card: bool, label: &str) {
        use crate::permissions::{PromptOutcome, RoomPermissionMode};
        let h = hub();
        let (code, master, key, _, _) = setup_room_with_worker(&h, "codex");
        h.set_room_permission_mode(&code, RoomPermissionMode::Manual)
            .unwrap();
        h.create_tasks(
            &key,
            &[
                spec(Some("code"), label, "Implement", None),
                spec(None, "Design", "Review", Some(vec!["code"])),
            ],
        )
        .unwrap();
        h.dispatch_for_test(&code);
        let turn = h.turn_start(master).unwrap();
        h.begin_task_turn(master, &turn).unwrap();
        h.read(&key).unwrap();
        if label == "Testing" {
            h.update_member_labels(master, &[label_id(&h, "Testing")], None, None)
                .unwrap();
        }
        let request =
            h.ask_permission_in_turn(&key, "Write", &input, std::time::Duration::from_secs(2));
        let deny = async {
            if !expect_card {
                return;
            }
            loop {
                if let Some(card) = h.permission_requests(&code).unwrap().first() {
                    h.decide_permission(card.id, "deny", None, None).unwrap();
                    break;
                }
                tokio::task::yield_now().await;
            }
        };
        let (answer, ()) = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            tokio::join!(request, deny)
        })
        .await
        .unwrap();
        assert!(matches!(answer.unwrap(), PromptOutcome::Deny(_)));
        assert_eq!(
            h.permission_requests(&code).unwrap().is_empty(),
            !expect_card
        );
        h.settle_task_turn(
            master,
            Instant::now(),
            false,
            &turn,
            Some(("The edit was declined.", None)),
            None,
        )
        .unwrap();
        assert_eq!(task_status(&h, turn.task_id.unwrap()), "blocked");
        assert_eq!(task_status(&h, 2), "todo");
    }

    #[test]
    fn review_regression_plan_chat_cannot_consume_interrupted_assignment() {
        use crate::permissions::RoomPermissionMode;
        for restart in [false, true] {
            let h = hub();
            let (code, _, key, worker, worker_key) = setup_room_with_worker(&h, "codex");
            h.create_tasks(&key, &[spec(None, "Design", "Prepare UI", None)])
                .unwrap();
            h.dispatch_for_test(&code);
            let turn = h.turn_start(worker).unwrap();
            h.begin_task_turn(worker, &turn).unwrap();
            h.read(&worker_key).unwrap();
            h.set_room_permission_mode(&code, RoomPermissionMode::Plan)
                .unwrap();
            h.post_user(&code, "@Codex outline the design").unwrap();
            assert!(h.has_wake(worker).unwrap());
            if restart {
                h.reset_interrupted_tasks().unwrap();
            } else {
                h.settle_task_turn(worker, Instant::now(), true, &turn, None, None)
                    .unwrap();
            }
            let plan = h.turn_start(worker).unwrap();
            h.begin_task_turn(worker, &plan).unwrap();
            h.read(&worker_key).unwrap();
            h.settle_task_turn(
                worker,
                Instant::now(),
                false,
                &plan,
                Some(("Plan", None)),
                None,
            )
            .unwrap();
            assert!(!h.has_wake(worker).unwrap());
            h.set_room_permission_mode(&code, RoomPermissionMode::Auto)
                .unwrap();
            h.post_user(&code, "@Claude proceed").unwrap();
            assert!(h.has_wake(worker).unwrap(), "restart={restart}");
            assert_eq!(h.turn_start(worker).unwrap().task_id, turn.task_id);
        }
    }

    #[test]
    fn plan_defers_an_assignment_until_the_next_execution_message() {
        use crate::permissions::RoomPermissionMode;
        let h = hub();
        let (code, _, master_key, worker, worker_key) = setup_room_with_worker(&h, "codex");
        h.create_tasks(&master_key, &[spec(None, "Design", "Prepare UI", None)])
            .unwrap();
        h.dispatch_for_test(&code);
        h.conn().execute(
            "UPDATE tasks SET run_seconds = 17, tool_count = 4, steps_json = '[{\"title\":\"Existing step\"}]' WHERE member_id = ?1",
            [worker],
        ).unwrap();
        let stats = || {
            h.conn().query_row(
            "SELECT status, run_seconds, tool_count, steps_json FROM tasks WHERE member_id = ?1",
            [worker],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?, row.get::<_, String>(3)?)),
        ).unwrap()
        };
        let original = stats();
        h.set_room_permission_mode(&code, RoomPermissionMode::Plan)
            .unwrap();
        assert!(h.has_wake(worker).unwrap());
        let plan = h.turn_start(worker).unwrap();
        assert!(plan.task_id.is_none());
        h.begin_task_turn(worker, &plan).unwrap();
        let _activity = h.begin_activity(worker);
        h.note_agent_output(worker, br#"{"type":"item.completed","item":{"id":"r","type":"command_execution","command":"ls"}}"#);
        assert_eq!(h.snapshot_activity(worker).unwrap().total_tools, 1);
        h.record_turn_activity(worker, &plan);
        assert_eq!(stats(), original);
        h.read(&worker_key).unwrap();
        assert!(!h.has_wake(worker).unwrap());

        h.set_room_permission_mode(&code, RoomPermissionMode::Auto)
            .unwrap();
        for _ in 0..2 {
            h.reset_interrupted_turns().unwrap();
            assert!(!h.has_wake(worker).unwrap());
        }
        let worker_label = h.agent_job(worker).unwrap().unwrap().label;
        h.post_agent(&master_key, &format!("@{worker_label} Any updates?"), None)
            .unwrap();
        assert!(h.has_wake(worker).unwrap());
        assert!(!h.agents_with_work_after(0).unwrap().contains(&worker));
        assert!(h.turn_start(worker).unwrap().task_id.is_none());
        assert_eq!(stats(), original);

        h.post_user(&code, "Implement the proposed plan").unwrap();
        assert!(h.agents_with_work_after(0).unwrap().contains(&worker));
        h.post_user(&code, "Use the current layout").unwrap();
        // A Plan process still running when the message arrives must leave the execution wake pending.
        h.read(&worker_key).unwrap();
        assert!(h.has_wake(worker).unwrap());
        let resumed = h.conn().query_row(
            "SELECT count(*) FROM messages WHERE kind = 'event' AND body LIKE 'Resuming task %'",
            [], |row| row.get::<_, i64>(0),
        ).unwrap();
        assert_eq!(resumed, 1);
        h.settle_task_turn(
            worker,
            Instant::now(),
            false,
            &plan,
            Some(("Plan ready", None)),
            None,
        )
        .unwrap();
        let execution = h.turn_start(worker).unwrap();
        assert!(execution.task_id.is_some());
        h.begin_task_turn(worker, &execution).unwrap();
        assert_eq!(stats().0, "running");
    }

    #[test]
    fn assignment_waiting_for_a_plan_slot_survives_exit_and_restart() {
        use crate::permissions::RoomPermissionMode;
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("hub.db");
        let open = || Hub::new(crate::db::open(&db).unwrap(), "http://127.0.0.1:7777");
        let h = open();
        let (code, _, master_key, worker, _) = setup_room_with_worker(&h, "codex");
        h.create_tasks(&master_key, &[spec(None, "Design", "Prepare UI", None)])
            .unwrap();
        h.dispatch_for_test(&code);
        assert!(h.agents_with_work_after(0).unwrap().contains(&worker));
        h.set_room_permission_mode(&code, RoomPermissionMode::Plan)
            .unwrap();
        // The worker has not reached turn admission yet.
        h.set_room_permission_mode(&code, RoomPermissionMode::Auto)
            .unwrap();
        assert!(!h.agents_with_work_after(0).unwrap().contains(&worker));
        drop(h);

        for _ in 0..2 {
            let h = open();
            h.reset_interrupted_turns().unwrap();
            assert!(!h.agents_with_work_after(0).unwrap().contains(&worker));
        }
        let h = open();
        h.post_user(&code, "Implement the design").unwrap();
        h.post_user(&code, "Keep the layout").unwrap();
        assert!(h.agents_with_work_after(0).unwrap().contains(&worker));
        assert!(h.turn_start(worker).unwrap().task_id.is_some());
        let resumed: i64 = h.conn().query_row(
            "SELECT count(*) FROM messages WHERE kind = 'event' AND body LIKE 'Resuming task %'",
            [],
            |row| row.get(0),
        ).unwrap();
        assert_eq!(resumed, 1);
    }

    #[test]
    fn a_retry_during_plan_waits_for_an_execution_follow_up() {
        use crate::permissions::RoomPermissionMode;
        for (follow_up_during_plan, retry_after_follow_up) in
            [(false, false), (true, false), (true, true)]
        {
            let h = hub();
            let (code, _, master_key, worker, worker_key) = setup_room_with_worker(&h, "codex");
            h.create_tasks(&master_key, &[spec(None, "Design", "Prepare UI", None)])
                .unwrap();
            h.dispatch_for_test(&code);
            let initial = h.turn_start(worker).unwrap();
            h.begin_task_turn(worker, &initial).unwrap();
            h.read(&worker_key).unwrap();
            h.settle_task_turn(
                worker,
                Instant::now(),
                false,
                &initial,
                Some(("BLOCKED: Waiting for design", None)),
                None,
            )
            .unwrap();
            let task_id = initial.task_id.unwrap();

            h.set_room_permission_mode(&code, RoomPermissionMode::Plan)
                .unwrap();
            let plan = h.turn_start(worker).unwrap();
            h.begin_task_turn(worker, &plan).unwrap();
            if !retry_after_follow_up {
                h.task_action(task_id, "retry").unwrap();
                assert!(!h.has_wake(worker).unwrap());
            }
            h.set_room_permission_mode(&code, RoomPermissionMode::Auto)
                .unwrap();

            if follow_up_during_plan {
                h.post_user(&code, "Implement the design").unwrap();
                if retry_after_follow_up {
                    h.task_action(task_id, "retry").unwrap();
                }
                assert!(h.has_wake(worker).unwrap());
            }
            h.read(&worker_key).unwrap();
            h.settle_task_turn(
                worker,
                Instant::now(),
                false,
                &plan,
                Some(("Plan ready", None)),
                None,
            )
            .unwrap();
            if !follow_up_during_plan {
                h.reset_interrupted_turns().unwrap();
                assert!(!h.agents_with_work_after(0).unwrap().contains(&worker));
                assert!(h.turn_start(worker).unwrap().task_id.is_none());
                h.post_user(&code, "Implement the design").unwrap();
            }
            assert!(h.has_wake(worker).unwrap());
            assert_eq!(h.turn_start(worker).unwrap().task_id, Some(task_id));
        }
    }

    #[test]
    fn sequential_dependency_chain_runs_and_reports_master_once() {
        let h = hub();
        let (code, claude, ck, agy, ak) = setup_room(&h);
        // It's not Master who doesn't create jobs.
        assert!(
            h.create_tasks(&ak, &[spec(None, "Design", "x", None)])
                .unwrap_err()
                .to_string()
                .contains("Only the Master can create tasks")
        );

        // The master takes user feedback and creates a three-step process: Design (Agy) -> Code (Claude) -> Design review (Agy).
        h.post_user(&code, "Redesign the login page").unwrap();
        let m_turn = h.turn_start(claude).unwrap();
        h.begin_task_turn(claude, &m_turn).unwrap();
        h.read(&ck).unwrap();

        let created = h
            .create_tasks(
                &ck,
                &[
                    spec(Some("ui"), "Design", "Design login", None),
                    spec(Some("code"), "Code", "Code Login", Some(vec!["ui"])),
                    spec(
                        Some("rev"),
                        "Design review",
                        "Review login",
                        Some(vec!["code"]),
                    ),
                ],
            )
            .unwrap();
        assert!(
            created.contains("(ui)") && created.contains("(code)") && created.contains("(rev)"),
            "{created}"
        );
        // The Master is an open Strix agent, so he hasn't been assigned until the end of his tour.
        let plans = h.room_tasks(&code).unwrap();
        assert_eq!(
            plans[0]
                .tasks
                .iter()
                .map(|t| t.state.as_str())
                .collect::<Vec<_>>(),
            ["todo", "waiting_dep", "waiting_dep"]
        );
        assert_eq!(plans[0].tasks[1].waiting_for.as_deref(), Some("Design"));

        let master_msg = h
            .post_turn_reply(claude, &m_turn, "I created three tasks.")
            .unwrap()
            .unwrap();
        h.settle_task_turn(
            claude,
            Instant::now(),
            false,
            &m_turn,
            Some(("I created three tasks.", None)),
            None,
        )
        .unwrap();

        // The Master's message has no task_id and plans.message_id points to it.
        let msgs = h.messages(&code, 0).unwrap();
        let m_view = msgs.iter().find(|m| m.id == master_msg).unwrap();
        assert_eq!(m_view.task_id, None);
        let plans = h.room_tasks(&code).unwrap();
        assert_eq!(plans[0].message_id, Some(master_msg));
        assert_eq!(plans[0].tasks[0].state, "queued");
        assert!(!h.has_wake(claude).unwrap());
        assert!(h.has_wake(agy).unwrap());

        // Thing one: Antigravity does the design, attach the file and then responds -> assignment two to Claude, Master is not awake.
        let t1_turn = h.turn_start(agy).unwrap();
        assert!(!t1_turn.woken_by_user);
        h.begin_task_turn(agy, &t1_turn).unwrap();
        let brief1 = h.read(&ak).unwrap();
        assert!(
            brief1.contains("## Your task") && brief1.contains("#1 (Design): Design login"),
            "{brief1}"
        );
        h.post_turn_reply(
            agy,
            &t1_turn,
            "DONE design complete .strix/canvas/login/Main.html",
        )
        .unwrap();
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &t1_turn,
            Some(("DONE design complete .strix/canvas/login/Main.html", None)),
            None,
        )
        .unwrap();
        assert!(!h.has_wake(agy).unwrap());
        assert!(h.has_wake(claude).unwrap());

        // Thing 2: Claude makes the Code; briefing must depend on the #1+ note.
        let t2_turn = h.turn_start(claude).unwrap();
        h.begin_task_turn(claude, &t2_turn).unwrap();
        let brief2 = h.read(&ck).unwrap();
        assert!(
            brief2.contains("## Your task") && brief2.contains("#2 (Code): Code Login"),
            "{brief2}"
        );
        assert!(
            brief2.contains("- Depends on #1 (Design): Design login"),
            "{brief2}"
        );
        assert!(brief2.contains("DONE design complete"), "{brief2}");
        h.post_turn_reply(claude, &t2_turn, "DONE implementation complete")
            .unwrap();
        h.settle_task_turn(
            claude,
            Instant::now(),
            false,
            &t2_turn,
            Some(("DONE implementation complete", None)),
            None,
        )
        .unwrap();
        assert!(h.has_wake(agy).unwrap());
        assert!(!h.has_wake(claude).unwrap());

        // Action 3: Antigravity control completed -> plan completed, reported_at is set and only mastered once.
        let t3_turn = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t3_turn).unwrap();
        h.read(&ak).unwrap();
        h.post_turn_reply(agy, &t3_turn, "DONE meets requirements")
            .unwrap();
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &t3_turn,
            Some(("DONE meets requirements", None)),
            None,
        )
        .unwrap();
        assert!(h.has_wake(claude).unwrap());
        assert!(!h.has_wake(agy).unwrap());
        let reported: Option<i64> = h
            .conn()
            .query_row("SELECT reported_at FROM plans WHERE id = 1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(reported.is_some());
        let report_msgs: Vec<_> = h
            .messages(&code, 0)
            .unwrap()
            .into_iter()
            .filter(|m| m.body.starts_with(PLAN_REPORT_PREFIX))
            .collect();
        assert_eq!(report_msgs.len(), 1);
        assert_eq!(report_msgs[0].task_id, None);
    }

    #[test]
    fn rejects_cycles_duplicate_refs_and_missing_labels() {
        let h = hub();
        let (code, _, ck, _, _) = setup_room(&h);

        let err_cycle = h
            .create_tasks(
                &ck,
                &[
                    spec(Some("a"), "Code", "A", Some(vec!["b"])),
                    spec(Some("b"), "Design", "B", Some(vec!["a"])),
                ],
            )
            .unwrap_err()
            .to_string();
        assert!(err_cycle.contains("cycle"), "{err_cycle}");

        let err_dup = h
            .create_tasks(
                &ck,
                &[
                    spec(Some("a"), "Code", "A", None),
                    spec(Some("a"), "Design", "B", None),
                ],
            )
            .unwrap_err()
            .to_string();
        assert!(err_dup.contains("Duplicate"), "{err_dup}");

        let err_label = h
            .create_tasks(&ck, &[spec(None, "Nonexistent", "Review", None)])
            .unwrap_err()
            .to_string();
        assert!(err_label.contains("Unknown label"), "{err_label}");
        assert!(h.room_tasks(&code).unwrap().is_empty());
    }

    #[test]
    fn assigns_without_label_holder_to_active_member() {
        let h = hub();
        let (code, claude, ck, agy, _) = setup_room(&h);
        // Neither member holds "Code review" -> falls back to non-Master active member (agy).
        h.create_tasks(&ck, &[spec(None, "Code review", "Review", None)])
            .unwrap();
        // Explicit provider without the label -> assigns to that active member (claude).
        h.create_tasks(
            &ck,
            &[TaskSpec {
                ref_id: None,
                label: "Design".into(),
                provider: Some("claude".into()),
                title: "Explicit provider".into(),
                brief: None,
                after: None,
            }],
        )
        .unwrap();
        let plans = h.room_tasks(&code).unwrap();
        assert_eq!(plans[0].tasks[0].member_id, agy);
        assert_eq!(plans[1].tasks[0].member_id, claude);
    }

    fn count_rows(h: &Hub, table: &str) -> i64 {
        h.conn()
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    /// The number of plans/tasks/task_deps rows, to compare before and after a rejected command.
    fn db_counts(h: &Hub) -> (i64, i64, i64) {
        (
            count_rows(h, "plans"),
            count_rows(h, "tasks"),
            count_rows(h, "task_deps"),
        )
    }

    fn err_of(h: &Hub, key: &str, specs: &[TaskSpec]) -> String {
        h.create_tasks(key, specs).unwrap_err().to_string()
    }

    #[test]
    fn rejects_cross_room_cancelled_self_and_unknown_dependencies() {
        let h = hub();
        let (_, claude, ck, agy, _) = setup_room(&h);
        // Second room has a job #1; first room has no job yet.
        let (_, _, ck2, _, _) = setup_room(&h);
        h.create_tasks(&ck2, &[spec(None, "Design", "Task in another room", None)])
            .unwrap();
        let before = db_counts(&h);

        // Depends on the other room's function -> "not found" (both #N and N).
        for item in ["#1", "1"] {
            let e = err_of(&h, &ck, &[spec(None, "Code", "A", Some(vec![item]))]);
            assert!(e.contains("Dependency") && e.contains(item), "{e}");
        }
        // The ID doesn't exist and the non-number string is the same error.
        for item in ["#999", "abc"] {
            let e = err_of(&h, &ck, &[spec(None, "Code", "A", Some(vec![item]))]);
            assert!(e.contains("Dependency"), "{e}");
        }
        // Self-reliance (qua ref).
        let e = err_of(
            &h,
            &ck,
            &[spec(Some("a"), "Code", "Self-reference", Some(vec!["a"]))],
        );
        assert!(
            e.contains("cannot depend on itself") && e.contains("Self-reference"),
            "{e}"
        );
        assert_eq!(db_counts(&h), before);
        assert!(!h.has_wake(claude).unwrap() && !h.has_wake(agy).unwrap());

        // Depending on whether it's been rejected, it's not.
        h.create_tasks(
            &ck,
            &[
                spec(None, "Design", "Will cancel", None),
                spec(None, "Code", "Keep", None),
            ],
        )
        .unwrap();
        let tasks_of_room: Vec<i64> = h
            .conn()
            .prepare(
                "SELECT t.id FROM tasks t JOIN plans p ON p.id = t.plan_id
                 WHERE p.room_id = (SELECT room_id FROM members WHERE id = ?1) ORDER BY t.id",
            )
            .unwrap()
            .query_map([claude], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let (cancelled, kept) = (tasks_of_room[0], tasks_of_room[1]);
        h.update_task(&ck, cancelled, "cancelled", None, None)
            .unwrap();
        let before = db_counts(&h);
        let item = format!("#{cancelled}");
        let e = err_of(
            &h,
            &ck,
            &[spec(None, "Code", "B", Some(vec![item.as_str()]))],
        );
        assert!(e.contains("was cancelled") && e.contains(&item), "{e}");
        assert_eq!(db_counts(&h), before);
        h.create_tasks(
            &ck,
            &[spec(
                None,
                "Code",
                "C",
                Some(vec![format!("#{kept}").as_str()]),
            )],
        )
        .unwrap();
    }

    #[test]
    fn batch_ref_beats_existing_task_id() {
        let h = hub();
        let (_, _, ck, _, _) = setup_room(&h);
        // I'm ready for the #1... #3.
        h.create_tasks(
            &ck,
            &[
                spec(None, "Design", "Old 1", None),
                spec(None, "Design", "Old 2", None),
                spec(None, "Design", "Old 3", None),
            ],
        )
        .unwrap();
        // The batch has a ref "3" (fact #4) and the dependent #5 is "3": it must indicate #4 rather than #3 available.
        // The #6 depends on the "#3" -> indicates the available work (ref only matches the "3" string).
        h.create_tasks(
            &ck,
            &[
                spec(Some("3"), "Design", "Ref ba", None),
                spec(None, "Code", "Theo ref", Some(vec!["3"])),
                spec(None, "Code", "Theo id", Some(vec!["#3"])),
            ],
        )
        .unwrap();
        let deps: Vec<(i64, i64)> = h
            .conn()
            .prepare("SELECT task_id, depends_on FROM task_deps ORDER BY task_id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(deps, [(5, 4), (6, 3)]);
    }

    #[test]
    fn duplicate_after_entries_and_repeated_existing_id_insert_one_edge() {
        let h = hub();
        let (_, _, ck, _, _) = setup_room(&h);
        h.create_tasks(&ck, &[spec(None, "Design", "Old", None)])
            .unwrap();
        h.create_tasks(
            &ck,
            &[
                spec(Some("a"), "Design", "A", None),
                spec(None, "Code", "B", Some(vec!["a", " a ", "#1", "1", ""])),
            ],
        )
        .unwrap();
        assert_eq!(count_rows(&h, "task_deps"), 2);
    }

    #[test]
    fn failed_validation_leaves_db_untouched() {
        let h = hub();
        let (_, claude, ck, agy, _) = setup_room(&h);
        h.create_tasks(&ck, &[spec(None, "Design", "Existing", None)])
            .unwrap();
        let before = db_counts(&h);
        // Cycle on the second and third, the first is valid: no missteps on the first.
        let e = err_of(
            &h,
            &ck,
            &[
                spec(None, "Design", "Valid", None),
                spec(Some("a"), "Code", "A", Some(vec!["b"])),
                spec(Some("b"), "Design", "B", Some(vec!["a"])),
            ],
        );
        assert!(e.contains("cycle"), "{e}");
        assert_eq!(db_counts(&h), before);
        assert!(!h.has_wake(claude).unwrap() && !h.has_wake(agy).unwrap());
    }

    #[test]
    fn insert_failure_rolls_back_plan_and_tasks() {
        let h = hub();
        let (_, claude, ck, agy, _) = setup_room(&h);
        h.create_tasks(&ck, &[spec(None, "Design", "Existing", None)])
            .unwrap();
        let before = db_counts(&h);
        h.conn()
            .execute_batch(
                "CREATE TRIGGER fail_dep BEFORE INSERT ON task_deps
                 BEGIN SELECT RAISE(ABORT, 'x'); END;",
            )
            .unwrap();
        let e = err_of(
            &h,
            &ck,
            &[
                spec(Some("a"), "Design", "A", None),
                spec(None, "Code", "B", Some(vec!["a"])),
            ],
        );
        assert!(e.contains('x'), "{e}");
        // Plans and actions were inserted before the error was completed.
        assert_eq!(db_counts(&h), before);
        assert!(!h.has_wake(claude).unwrap() && !h.has_wake(agy).unwrap());

        // The trigger is the same as normal: the lock and the connection are still in use.
        h.conn().execute_batch("DROP TRIGGER fail_dep").unwrap();
        h.create_tasks(
            &ck,
            &[
                spec(Some("a"), "Design", "A", None),
                spec(None, "Code", "B", Some(vec!["a"])),
            ],
        )
        .unwrap();
        assert_eq!(count_rows(&h, "plans"), before.0 + 1);
    }

    #[test]
    fn cascade_cancel_and_member_remove_and_label_loss() {
        let h = hub();
        let (code, claude, ck, agy, _) = setup_room(&h);
        h.create_tasks(
            &ck,
            &[
                spec(Some("t1"), "Design", "UI", None),
                spec(Some("t2"), "Code", "Code", Some(vec!["t1"])),
                spec(Some("t3"), "Testing", "Test", Some(vec!["t2"])),
            ],
        )
        .unwrap();
        // Destroy t1 -> t2 and t3 are disconnected, reporting plan complete.
        h.update_task(&ck, 1, "cancelled", None, Some("drop"))
            .unwrap();
        let tasks = &h.room_tasks(&code).unwrap()[0].tasks;
        assert_eq!(tasks[0].state, "cancelled");
        assert_eq!(tasks[1].state, "cancelled");
        assert_eq!(tasks[2].state, "cancelled");
        h.read(&ck).unwrap();

        // Create Plan 2: Miss the Design label -> todo task stays with its assignee.
        h.create_tasks(
            &ck,
            &[
                spec(Some("a1"), "Code", "Step 1", None),
                spec(Some("a2"), "Design", "Step 2", Some(vec!["a1"])),
            ],
        )
        .unwrap();
        h.read(&ck).unwrap();
        h.update_member_labels(agy, &[label_id(&h, "Design review")], None, None)
            .unwrap();
        let plan2 = &h.room_tasks(&code).unwrap()[1].tasks;
        assert_eq!(plan2[1].state, "waiting_dep");
        assert_eq!(plan2[1].note, None);
        assert_eq!(plan2[1].member_id, agy);

        // Members are still open -> open are cancelled and dependencies are cancelled.
        h.update_member_labels(agy, &[label_id(&h, "Design")], None, None)
            .unwrap();
        h.read(&ck).unwrap();
        h.create_tasks(
            &ck,
            &[
                spec(Some("b1"), "Design", "New 1", None),
                spec(Some("b2"), "Code", "New 2", Some(vec!["b1"])),
            ],
        )
        .unwrap();
        h.read(&ck).unwrap();
        h.remove_member(agy).unwrap();
        let plan3 = &h.room_tasks(&code).unwrap()[2].tasks;
        assert_eq!(plan3[0].state, "cancelled");
        assert_eq!(plan3[1].state, "cancelled");
        assert!(h.has_wake(claude).unwrap());
    }

    #[test]
    fn turn_status_table_covers_every_outcome() {
        let h = hub();
        let (code, _claude, ck, agy, ak) = setup_room(&h);
        h.create_tasks(&ck, &[spec(None, "Design", "Task 1", None)])
            .unwrap();
        h.dispatch_for_test(&code);
        h.read(&ak).unwrap();

        // Reports in either language leave the plan's queued tasks alone.
        let rid = h.room_info(&code).unwrap().id;
        for prefix in [PLAN_REPORT_PREFIX, LEGACY_PLAN_REPORT_PREFIX] {
            let report = insert_message(
                &h.conn(),
                rid,
                None,
                "event",
                &format!("{prefix}99 complete: ok"),
                None,
                "labels",
                None,
            )
            .unwrap();
            h.conn()
                .execute(
                    "INSERT INTO inbox(member_id, message_id, wake) VALUES (?1, ?2, 1)",
                    params![agy, report],
                )
                .unwrap();
        }
        let report_turn = h.turn_start(agy).unwrap();
        assert!(report_turn.is_plan_report_only);
        h.begin_task_turn(agy, &report_turn).unwrap();
        assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "queued");
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &report_turn,
            Some(("ok", None)),
            None,
        )
        .unwrap();
        assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "queued");
        h.read(&ak).unwrap();

        h.reset_interrupted_tasks().unwrap();
        // 2. stopped (cancelled) -> return to queued and have a wake message.
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "running");
        h.settle_task_turn(agy, Instant::now(), true, &t, None, None)
            .unwrap();
        assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "queued");
        assert!(h.has_wake(agy).unwrap());

        // 3. error -> failed.
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.read(&ak).unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &t, None, Some("timed out"))
            .unwrap();
        let view = &h.room_tasks(&code).unwrap()[0].tasks[0];
        assert_eq!(view.state, "failed");
        assert_eq!(view.note.as_deref(), Some("timed out"));

        // 4. pending permission -> running / needs_user.
        h.task_action(1, "retry").unwrap();
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.read(&ak).unwrap();
        h.request_permission(&ak, "Bash", "npm test", None).unwrap();
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &t,
            Some(("waiting for approval", None)),
            None,
        )
        .unwrap();
        let view = &h.room_tasks(&code).unwrap()[0].tasks[0];
        assert_eq!(view.state, "needs_user");
        h.decide_permission(1, "deny", None, None).unwrap();

        // 5. ASK no @ -> running + needs_user (waiting_on = user).
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &t,
            Some(("ASK which color should I use?", None)),
            None,
        )
        .unwrap();
        assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "needs_user");

        h.read(&ak).unwrap();
        h.post_user(&code, "@Antigravity blue").unwrap();
        // A user-triggered turn explicitly changes the wait from user to provider.
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.read(&ak).unwrap();
        h.update_task(
            &ak,
            1,
            "waiting",
            Some("provider"),
            Some("ASK @Claude which API?"),
        )
        .unwrap();
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &t,
            Some(("ASK @Claude which API?", None)),
            None,
        )
        .unwrap();
        let view = &h.room_tasks(&code).unwrap()[0].tasks[0];
        assert_eq!(view.state, "waiting_provider");
        assert_eq!(view.waiting_for.as_deref(), Some("Claude"));

        // hub_task_update is respected at the end of the turn.
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.update_task(&ak, 1, "blocked", None, Some("missing documentation"))
            .unwrap();
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &t,
            Some(("DONE by mistake", None)),
            None,
        )
        .unwrap();
        let view = &h.room_tasks(&code).unwrap()[0].tasks[0];
        assert_eq!(view.state, "blocked");
        assert_eq!(view.note.as_deref(), Some("missing documentation"));

        // BLOCKED from answer -> blocked.
        h.task_action(1, "retry").unwrap();
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.read(&ak).unwrap();
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &t,
            Some(("BLOCKED API is missing", None)),
            None,
        )
        .unwrap();
        assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "blocked");

        // Nine, empty response -> failed.
        h.task_action(1, "retry").unwrap();
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.read(&ak).unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &t, Some(("   ", None)), None)
            .unwrap();
        let view = &h.room_tasks(&code).unwrap()[0].tasks[0];
        assert_eq!(view.state, "failed");
        assert_eq!(view.note.as_deref(), Some("Empty response"));

        // 10. Normal response after an explicit retry -> done.
        h.task_action(1, "retry").unwrap();
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &t,
            Some(("DONE finished", None)),
            None,
        )
        .unwrap();
        assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "done");
    }

    fn task_status(h: &Hub, id: i64) -> String {
        h.conn()
            .query_row("SELECT status FROM tasks WHERE id = ?1", [id], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn settle_skips_removed_member_but_still_dispatches_and_consumes_marker() {
        let h = hub();
        let (code, claude, ck, agy, ak) = setup_room(&h);
        h.create_tasks(&ck, &[spec(None, "Design", "Task A", None)])
            .unwrap();
        h.dispatch_for_test(&code);
        // Claude's B was not delivered (todo) until the next delivery.
        h.create_tasks(&ck, &[spec(None, "Code", "Task B", None)])
            .unwrap();
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.read(&ak).unwrap();
        assert_eq!(task_status(&h, 1), "running");
        assert_eq!(task_status(&h, 2), "todo");

        // Members are marked removed at the end of the turn: their jobs remain intact.
        h.conn()
            .execute("UPDATE members SET status = 'removed' WHERE id = ?1", [agy])
            .unwrap();
        h.task_updated_in_turn.lock().unwrap().insert(agy, 1);
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &t,
            Some(("DONE xong", None)),
            None,
        )
        .unwrap();
        assert_eq!(task_status(&h, 1), "running");
        // ...but the Hub still hands over the next task to the other members and wakes them up.
        assert_eq!(task_status(&h, 2), "queued");
        assert!(h.has_wake(claude).unwrap());
        // Marker is consumed even if the update is ignored.
        assert!(h.task_updated_in_turn.lock().unwrap().get(&agy).is_none());
    }

    #[test]
    fn restart_waits_for_antigravity_card_decision() {
        for decision in ["once", "deny"] {
            let h = hub();
            let (code, _, ck, agy, ak) = setup_room(&h);
            h.create_tasks(&ck, &[spec(None, "Design", "Task 1", None)])
                .unwrap();
            h.dispatch_for_test(&code);
            let turn = h.turn_start(agy).unwrap();
            h.begin_task_turn(agy, &turn).unwrap();
            h.read(&ak).unwrap();
            h.request_permission(&ak, "Bash", "gh issue create", None)
                .unwrap();
            let id = h.permission_requests(&code).unwrap()[0].id;
            h.reset_interrupted_turns().unwrap();
            assert_eq!(task_status(&h, 1), "running");
            assert!(!h.has_wake(agy).unwrap());
            h.decide_permission(id, decision, None, None).unwrap();
            assert!(h.has_wake(agy).unwrap());
        }
    }

    #[test]
    fn settle_ignores_permission_request_older_than_ttl() {
        let h = hub();
        let (code, _claude, ck, agy, ak) = setup_room(&h);
        h.create_tasks(&ck, &[spec(None, "Design", "Task 1", None)])
            .unwrap();
        h.dispatch_for_test(&code);
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.read(&ak).unwrap();
        h.request_permission(&ak, "Bash", "npm test", None).unwrap();
        assert!(has_pending_for_task(&h.conn(), 1).unwrap());
        // 24 hour deadline: no more waiting, treatment as usual.
        h.conn()
            .execute(
                "UPDATE permission_requests SET created_at = unixepoch() - ?1",
                [REQUEST_TTL_SECS + 10],
            )
            .unwrap();
        assert!(!has_pending_for_task(&h.conn(), 1).unwrap());
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &t,
            Some(("DONE finished", None)),
            None,
        )
        .unwrap();
        assert_eq!(task_status(&h, 1), "done");
    }

    #[test]
    fn settle_ignores_marker_pointing_to_other_task() {
        let h = hub();
        let (code, _claude, ck, agy, ak) = setup_room(&h);
        h.create_tasks(&ck, &[spec(None, "Design", "Task 1", None)])
            .unwrap();
        h.dispatch_for_test(&code);
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.read(&ak).unwrap();
        // Marker refers to the other thing being chosen: ignore, deal with the answer.
        h.task_updated_in_turn.lock().unwrap().insert(agy, 999);
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &t,
            Some(("BLOCKED API is missing", None)),
            None,
        )
        .unwrap();
        assert_eq!(task_status(&h, 1), "blocked");
        assert!(h.task_updated_in_turn.lock().unwrap().get(&agy).is_none());
    }

    #[test]
    fn message_grouping_and_asker_wake_follow_section_5() {
        let h = hub();
        let (code, claude, ck, agy, ak) = setup_room(&h);
        h.create_tasks(&ck, &[spec(None, "Design", "Design the home page", None)])
            .unwrap();
        h.dispatch_for_test(&code);
        h.read(&ck).unwrap();

        // Antigravity is running to #1.
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.read(&ak).unwrap();

        // messages is usually in turn -> receive task_id = Some(1).
        h.post_agent(&ak, "WIP working on the design", None)
            .unwrap();
        let last = h.messages(&code, 0).unwrap().pop().unwrap();
        assert_eq!(last.task_id, Some(1));

        // BLOCKED no @ -> task_id = None (now in main chat), and does not wake up the Master according to the old rules.
        let mid = h
            .post_turn_reply(agy, &t, "BLOCKED missing font")
            .unwrap()
            .unwrap();
        let msg = h.messages(&code, mid - 1).unwrap().remove(0);
        assert_eq!(msg.task_id, None);
        assert!(!h.has_wake(claude).unwrap());

        // ASK @Claude -> hold task_id = Some(1) and set waiting_on = 'provider'.
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &t,
            Some(("ASK @Claude which font?", None)),
            None,
        )
        .unwrap();
        // Put the one back to waiting_on = provider.
        let t2 = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t2).unwrap();
        let ask_id = h
            .post_turn_reply(agy, &t2, "ASK @Claude which font should I use?")
            .unwrap()
            .unwrap();
        assert_eq!(h.messages(&code, ask_id - 1).unwrap()[0].task_id, Some(1));
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &t2,
            Some(("ASK @Claude which font should I use?", None)),
            None,
        )
        .unwrap();

        // Claude answers the question in #1 without @Antigravity -> still waking up Antigravity and inheriting task_id = Some(1).
        let ct = h.turn_start(claude).unwrap();
        assert_eq!(ct.inherited_task_id, Some(1));
        assert_eq!(ct.ask_asker_member_id, Some(agy));
        h.begin_task_turn(claude, &ct).unwrap();
        h.read(&ck).unwrap();
        h.read(&ak).unwrap();
        let ans_id = h
            .post_turn_reply(claude, &ct, "Use Be Vietnam Pro.")
            .unwrap()
            .unwrap();
        assert_eq!(h.messages(&code, ans_id - 1).unwrap()[0].task_id, Some(1));
        assert!(h.has_wake(agy).unwrap());
        h.settle_task_turn(
            claude,
            Instant::now(),
            false,
            &ct,
            Some(("Use Be Vietnam Pro.", None)),
            None,
        )
        .unwrap();

        // Pass the user call -> task_id = None even if it is open.
        h.read(&ak).unwrap();
        h.post_user(&code, "@Antigravity briefly explain").unwrap();
        let ut = h.turn_start(agy).unwrap();
        assert!(ut.woken_by_user);
        h.begin_task_turn(agy, &ut).unwrap();
        h.read(&ak).unwrap();
        let ureply = h
            .post_turn_reply(agy, &ut, "Brief explanation.")
            .unwrap()
            .unwrap();
        assert_eq!(h.messages(&code, ureply - 1).unwrap()[0].task_id, None);
    }

    #[test]
    fn reset_interrupted_tasks_requeues_running_and_adds_missing_wake() {
        let h = hub();
        let (code, _claude, ck, agy, ak) = setup_room(&h);
        h.create_tasks(
            &ck,
            &[
                spec(Some("a"), "Design", "Task A", None),
                spec(Some("b"), "Code", "Task B", None),
            ],
        )
        .unwrap();
        h.dispatch_for_test(&code);
        let t = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t).unwrap();
        h.read(&ak).unwrap();
        assert!(!h.has_wake(agy).unwrap());
        assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "running");

        // Reset: the running of the agent Strix opens in queued, creating wake notifications if missing; the running of the other session remains the same.
        let count = h.reset_interrupted_tasks().unwrap();
        assert_eq!(count, 1);
        assert_eq!(h.reset_interrupted_tasks().unwrap(), 0);
        assert_eq!(h.room_tasks(&code).unwrap()[0].tasks[0].state, "queued");
        assert!(h.has_wake(agy).unwrap());
    }

    #[test]
    fn attach_and_provider_selection_and_limit_and_activity_work() {
        let proj = tempfile::tempdir().unwrap();
        let h = hub();
        let room = h
            .create_labels_room(
                proj.path().to_str().unwrap(),
                &[
                    NewRoomProvider {
                        provider: "claude".into(),
                        master: true,
                        label_ids: vec![label_id(&h, "Planning"), label_id(&h, "Code")],
                        model: None,
                        effort: None,
                    },
                    NewRoomProvider {
                        provider: "antigravity".into(),
                        master: false,
                        label_ids: vec![label_id(&h, "Design"), label_id(&h, "Code")],
                        model: None,
                        effort: None,
                    },
                ],
            )
            .unwrap();
        let ms = h.members(&room.code).unwrap();
        let claude = ms.iter().find(|m| m.label == "Claude").unwrap().id;
        let agy = ms.iter().find(|m| m.label == "Antigravity").unwrap().id;
        let ck = member_key(&h, claude);
        let ak = member_key(&h, agy);
        h.read(&ck).unwrap();
        h.read(&ak).unwrap();

        h.create_tasks(
            &ck,
            &[
                spec(Some("d"), "Design", "Design the UI", None),
                spec(Some("c"), "Code", "Implement", Some(vec!["d"])),
            ],
        )
        .unwrap();
        h.dispatch_for_test(&room.code);
        let plans = h.room_tasks(&room.code).unwrap();
        assert_eq!(plans[0].tasks[1].member_id, agy);

        // Antigravity runs the task 1, records the activity and sends the attachment file -> install task_id = 1.
        std::fs::write(proj.path().join("ui.html"), "<div>ok</div>").unwrap();
        let t1 = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &t1).unwrap();
        h.read(&ak).unwrap();
        {
            let _act = h.begin_activity(agy);
            h.plan(&ak, &[("Write HTML".into(), "done".into())])
                .unwrap();
            h.note_agent_output(
                agy,
                br#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"1","name":"Write","input":{"file_path":"ui.html"}}]}}"#,
            );
            h.note_agent_output(
                agy,
                br#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"1","content":"ok"}]}}"#,
            );
            h.record_turn_activity(agy, &t1);
        }
        h.attach(&ak, "ui.html", Some("design")).unwrap();
        let file_msg = h.messages(&room.code, 0).unwrap().pop().unwrap();
        assert_eq!(file_msg.task_id, Some(1));
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &t1,
            Some(("DONE ui.html", None)),
            None,
        )
        .unwrap();

        let view1 = &h.room_tasks(&room.code).unwrap()[0].tasks[0];
        assert_eq!(view1.tool_count, 1);
        assert_eq!(view1.steps.len(), 1);
        assert_eq!(view1.tools.len(), 1);
        assert_eq!(view1.tools[0].tool, "Write");

        // The 2 receipts depend on the #1+ file attached in the briefing.
        let brief2 = h.read(&ak).unwrap();
        assert!(
            brief2.contains("- Depends on #1 (Design): Design the UI"),
            "{brief2}"
        );
        assert!(brief2.contains("[Attachments: ui.html]"), "{brief2}");

        h.create_tasks(
            &ck,
            &[TaskSpec {
                ref_id: None,
                label: "Design".into(),
                provider: Some("claude".into()),
                title: "Assigned without label".into(),
                brief: None,
                after: None,
            }],
        )
        .unwrap();

        assert_eq!(
            h.room_tasks(&room.code).unwrap()[1].tasks[0].member_id,
            claude
        );

        // Over MAX_OPEN_TASKS was rejected.
        let many: Vec<TaskSpec> = (0..MAX_OPEN_TASKS)
            .map(|i| spec(None, "Planning", &format!("V{i}"), None))
            .collect();
        assert!(h.create_tasks(&ck, &many).is_err());
    }

    #[test]
    fn dependent_task_receives_the_final_reply_of_its_dependency() {
        let proj = tempfile::tempdir().unwrap();
        let h = hub();
        let provider = |name: &str, master: bool, label: &str| NewRoomProvider {
            provider: name.into(),
            master,
            label_ids: vec![label_id(&h, label)],
            model: None,
            effort: None,
        };
        let room = h
            .create_labels_room(
                proj.path().to_str().unwrap(),
                &[
                    provider("claude", true, "Code"),
                    provider("antigravity", false, "Design"),
                    provider("codex", false, "Design review"),
                ],
            )
            .unwrap();
        let ms = h.members(&room.code).unwrap();
        let id_of = |label: &str| ms.iter().find(|m| m.label == label).unwrap().id;
        let (claude, agy, codex) = (id_of("Claude"), id_of("Antigravity"), id_of("Codex"));
        let (bk, ak, ck) = (
            member_key(&h, claude),
            member_key(&h, agy),
            member_key(&h, codex),
        );
        // A (Antigravity) -> B (Claude); C (Codex) is independent.
        h.create_tasks(
            &bk,
            &[
                spec(Some("a"), "Design", "Research", None),
                spec(Some("b"), "Code", "Implement", Some(vec!["a"])),
                spec(None, "Design review", "Unrelated task", None),
            ],
        )
        .unwrap();
        h.dispatch_for_test(&room.code);
        let turn = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &turn).unwrap();
        h.read(&ak).unwrap();
        h.read(&bk).unwrap();
        h.read(&ck).unwrap();
        let reply = format!(
            "DONE research complete.\n{}\nConclusion: see docs/research.md",
            "details ".repeat(40)
        );
        let msg = h.post_turn_reply(agy, &turn, &reply).unwrap().unwrap();
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &turn,
            Some((&reply, Some(msg))),
            None,
        )
        .unwrap();
        let dep_section = |brief: &str| brief[brief.find("- Depends on #1").unwrap()..].to_string();

        // The messages was in "messages": no repetition of content.
        let brief = h.read(&bk).unwrap();
        assert_eq!(
            brief.matches("Conclusion: see docs/research.md").count(),
            1,
            "{brief}"
        );
        let dep = dep_section(&brief);
        assert!(dep.contains(&format!("see #{msg} above")), "{dep}");
        assert!(!dep.contains("details"), "{dep}");

        // I've read: the dependent part has the answer, not the self-cut note.
        let brief = h.read(&bk).unwrap();
        let dep = dep_section(&brief);
        assert!(dep.contains(&format!("Result (#{msg}): {reply}")), "{dep}");
        assert_eq!(dep.matches("DONE research complete").count(), 1, "{dep}");
        assert!(!dep.contains(" — "), "{dep}");

        // Independence doesn't take away from A.
        let brief = h.read(&ck).unwrap();
        let brief_again = h.read(&ck).unwrap();
        assert!(
            brief.contains("Unrelated task") && !brief.contains("- Depends on"),
            "{brief}"
        );
        assert!(!brief_again.contains("docs/khao-sat.md"), "{brief_again}");

        // Note agent self-writing remains in print; message file sent afterwards does not replace the answer; too long is cut.
        h.update_task(&ak, 1, "done", None, Some("remember port 8080"))
            .unwrap();
        std::fs::write(proj.path().join("a.md"), "a").unwrap();
        h.attach(&ak, "a.md", None).unwrap();
        h.conn()
            .execute(
                "UPDATE messages SET task_id = 1 WHERE body = 'FILE a.md'",
                [],
            )
            .unwrap();
        h.conn()
            .execute(
                "UPDATE messages SET body = ?2 WHERE id = ?1",
                params![msg, "long ".repeat(4000)],
            )
            .unwrap();
        h.read(&bk).unwrap();
        let dep = dep_section(&h.read(&bk).unwrap());
        assert!(
            dep.contains(" — remember port 8080 [Attachments: a.md]"),
            "{dep}"
        );
        assert!(dep.contains(&format!("Result (#{msg}): long")), "{dep}");
        assert!(
            dep.contains(&format!("hub_history message_id={msg}")),
            "{dep}"
        );
        assert!(
            text::estimate_tokens(&dep) < 2300,
            "{}",
            text::estimate_tokens(&dep)
        );
    }

    fn chained_tasks(h: &Hub) -> (String, i64, String, String) {
        let (code, _claude, ck, agy, ak) = setup_room(h);
        h.create_tasks(
            &ck,
            &[
                spec(Some("a"), "Design", "Design", None),
                spec(Some("b"), "Code", "Implement", Some(vec!["a"])),
            ],
        )
        .unwrap();
        h.dispatch_for_test(&code);
        (code, agy, ak, ck)
    }

    fn chained_turn(h: &Hub) -> (String, i64, String, String, TurnStart) {
        let (code, agy, ak, ck) = chained_tasks(h);
        let turn = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &turn).unwrap();
        h.read(&ak).unwrap();
        (code, agy, ak, ck, turn)
    }

    #[test]
    fn user_chat_requires_explicit_completion_even_with_an_assignment_wake() {
        for complete_on_first_turn in [false, true] {
            let h = hub();
            let (code, worker, key, next) = chained_tasks(&h);
            for complete in [complete_on_first_turn, true] {
                h.post_user(&code, "@Antigravity Have you found the cause?")
                    .unwrap();
                let turn = h.turn_start(worker).unwrap();
                assert!(turn.woken_by_user);
                assert_eq!(turn.exec_task_id, Some(1));
                h.begin_task_turn(worker, &turn).unwrap();
                h.read(&key).unwrap();
                let reply = if complete {
                    h.update_task(&key, 1, "done", None, None).unwrap();
                    "DONE design delivered"
                } else {
                    "Still investigating"
                };
                let msg = h.post_turn_reply(worker, &turn, reply).unwrap().unwrap();
                assert_eq!(
                    h.room_tasks(&code).unwrap()[0].tasks[1].state,
                    "waiting_dep"
                );
                h.settle_task_turn(
                    worker,
                    Instant::now(),
                    false,
                    &turn,
                    Some((reply, Some(msg))),
                    None,
                )
                .unwrap();
                let result: Option<i64> = h
                    .conn()
                    .query_row("SELECT result_msg_id FROM tasks WHERE id=1", [], |r| {
                        r.get(0)
                    })
                    .unwrap();
                assert_eq!(result, complete.then_some(msg));
                if complete {
                    assert_eq!(task_status(&h, 2), "queued");
                    assert_eq!(
                        dependency_of(&h, &next)
                            .matches(&format!("Result (#{msg})"))
                            .count(),
                        1
                    );
                    break;
                }
                assert_eq!(task_status(&h, 1), "running");
                assert_eq!(
                    h.room_tasks(&code).unwrap()[0].tasks[1].state,
                    "waiting_dep"
                );
            }
        }
    }

    /// Partly depends on the context of the aftermath, after the new messages has been read.
    fn dependency_of(h: &Hub, key: &str) -> String {
        h.read(key).unwrap();
        let brief = h.read(key).unwrap();
        brief[brief.find("- Depends on #1").unwrap()..].to_string()
    }

    #[test]
    fn reply_to_the_user_is_still_the_result_of_the_task() {
        let h = hub();
        let (code, agy, ak, ck, turn) = chained_turn(&h);
        h.post_agent(&ak, "WIP working on the design", None)
            .unwrap();
        let ask = "ASK which color should I use?";
        let ask_id = h.post_turn_reply(agy, &turn, ask).unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &turn, Some((ask, ask_id)), None)
            .unwrap();
        h.post_user(&code, "@Antigravity Use blue.").unwrap();
        let turn = h.turn_start(agy).unwrap();
        assert!(turn.woken_by_user);
        h.begin_task_turn(agy, &turn).unwrap();
        h.update_task(&ak, 1, "done", None, Some("Blue design"))
            .unwrap();
        let reply = "DONE final design is in docs/a.md";
        let msg = h.post_turn_reply(agy, &turn, reply).unwrap().unwrap();
        assert_eq!(h.messages(&code, 0).unwrap().last().unwrap().task_id, None);
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &turn,
            Some((reply, Some(msg))),
            None,
        )
        .unwrap();
        let dep = dependency_of(&h, &ck);
        assert!(dep.contains(&format!("Result (#{msg}): {reply}")), "{dep}");
    }

    #[test]
    fn failed_turn_after_done_passes_no_progress_message_as_result() {
        let h = hub();
        let (_code, agy, ak, ck, turn) = chained_turn(&h);
        h.post_agent(&ak, "WIP working on the design", None)
            .unwrap();
        h.update_task(&ak, 1, "done", None, Some("draft finished"))
            .unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &turn, None, Some("timed out"))
            .unwrap();
        let dep = dependency_of(&h, &ck);
        assert!(dep.contains("draft finished"), "{dep}");
        assert!(!dep.contains("Result"), "{dep}");
    }

    #[test]
    fn mark_done_by_user_passes_no_progress_message_as_result() {
        let h = hub();
        let (_code, agy, ak, ck, turn) = chained_turn(&h);
        h.post_agent(&ak, "WIP working on the design", None)
            .unwrap();
        let reply = "DONE final design is in docs/a.md";
        let msg = h.post_turn_reply(agy, &turn, reply).unwrap();
        h.task_action(1, "done").unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &turn, Some((reply, msg)), None)
            .unwrap();
        let dep = dependency_of(&h, &ck);
        assert!(!dep.contains("Result"), "{dep}");
    }

    #[test]
    fn skipped_duplicate_reply_is_still_the_result() {
        let h = hub();
        let (code, agy, ak, ck, turn) = chained_turn(&h);
        let reply = "DONE final design is in docs/a.md";
        h.post_agent(&ak, reply, None).unwrap();
        let msg = h.messages(&code, 0).unwrap().last().unwrap().id;
        h.post_agent(&ak, "WIP clean up temporary files", None)
            .unwrap();
        let reused = h.post_turn_reply(agy, &turn, reply).unwrap();
        assert_eq!(reused, Some(msg));
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &turn,
            Some((reply, reused)),
            None,
        )
        .unwrap();
        let dep = dependency_of(&h, &ck);
        assert!(dep.contains(reply), "{dep}");
        assert!(!dep.contains("clean up temporary files"), "{dep}");
    }

    #[test]
    fn note_survives_when_the_result_is_too_long_to_quote() {
        let h = hub();
        let (code, _claude, ck, _agy, ak) = setup_room(&h);
        let refs = ["a", "b", "c", "d", "e"];
        let mut specs: Vec<_> = refs
            .iter()
            .map(|r| spec(Some(r), "Design", "Design", None))
            .collect();
        specs.push(spec(None, "Code", "Implement", Some(refs.to_vec())));
        h.create_tasks(&ck, &specs).unwrap();
        for id in 1..=5 {
            h.post_agent(&ak, &format!("result {id}"), None).unwrap();
            let body = format!("summary {id} {}", "long ".repeat(4000));
            let conn = h.conn();
            let msg: i64 = conn
                .query_row("SELECT max(id) FROM messages", [], |r| r.get(0))
                .unwrap();
            conn.execute(
                "UPDATE messages SET body = ?2 WHERE id = ?1",
                params![msg, body],
            )
            .unwrap();
            conn.execute(
                "UPDATE tasks SET status = 'done', note = ?2, result_msg_id = ?3 WHERE id = ?1",
                params![id, format!("summary {id}"), msg],
            )
            .unwrap();
        }
        h.dispatch_for_test(&code);
        h.read(&ck).unwrap();
        let brief = h.read(&ck).unwrap();
        // The first four results are quoted; the fifth result is empty but summarized.
        let last = &brief[brief.find("- Depends on #5").unwrap()..];
        assert!(last.contains(" — summary 5"), "{last}");
        assert!(!last.contains("long long"), "{last}");
    }

    #[test]
    fn question_is_not_kept_as_the_result() {
        let h = hub();
        let (_code, agy, _ak, ck, turn) = chained_turn(&h);
        let ask = "ASK which color should I use?";
        let msg = h.post_turn_reply(agy, &turn, ask).unwrap();
        h.settle_task_turn(agy, Instant::now(), false, &turn, Some((ask, msg)), None)
            .unwrap();
        h.task_action(1, "done").unwrap();
        let dep = dependency_of(&h, &ck);
        assert!(!dep.contains("Result"), "{dep}");
    }

    #[test]
    fn question_or_blocker_after_explicit_done_is_not_kept_as_the_result() {
        for reply in [
            "ASK should I deploy a preview?",
            "BLOCKED no test environment",
        ] {
            let h = hub();
            let (_code, agy, ak, ck, turn) = chained_turn(&h);
            h.update_task(&ak, 1, "done", None, Some("Design complete"))
                .unwrap();
            let msg = h.post_turn_reply(agy, &turn, reply).unwrap();
            assert!(msg.is_some());
            h.settle_task_turn(agy, Instant::now(), false, &turn, Some((reply, msg)), None)
                .unwrap();
            assert_eq!(task_status(&h, 1), "done");
            assert_eq!(task_status(&h, 2), "queued");
            let dep = dependency_of(&h, &ck);
            assert!(dep.contains("Design complete"), "{dep}");
            assert!(!dep.contains("Result"), "{dep}");
        }
    }

    #[test]
    fn dependent_task_waits_for_the_turn_that_marked_its_dependency_done() {
        let h = hub();
        let (_code, claude, ck, agy, ak) = setup_room(&h);
        h.create_tasks(
            &ck,
            &[
                spec(Some("a"), "Design", "Design", None),
                spec(Some("b"), "Code", "Implement", Some(vec!["a"])),
            ],
        )
        .unwrap();
        h.dispatch_for_test(&_code);
        let turn = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &turn).unwrap();
        h.read(&ak).unwrap();
        h.post_agent(&ak, "WIP working on the design", None)
            .unwrap();
        h.update_task(&ak, 1, "done", None, None).unwrap();
        assert_eq!(task_status(&h, 2), "todo");
        let plans = h.room_tasks(&_code).unwrap();
        assert_eq!(plans[0].tasks[1].state, "waiting_dep");
        assert_eq!(plans[0].tasks[1].waiting_for.as_deref(), Some("Design"));

        // Another person's slip in the middle doesn't release dependence either.
        let other = h.turn_start(claude).unwrap();
        h.settle_task_turn(
            claude,
            Instant::now(),
            false,
            &other,
            Some(("ok", None)),
            None,
        )
        .unwrap();
        assert_eq!(task_status(&h, 2), "todo");

        // The final answer starts with "FILE" but no file is still the result.
        let reply = "FILE docs/a.md is the final design";
        let msg = h.post_turn_reply(agy, &turn, reply).unwrap().unwrap();
        h.settle_task_turn(
            agy,
            Instant::now(),
            false,
            &turn,
            Some((reply, Some(msg))),
            None,
        )
        .unwrap();
        assert_eq!(task_status(&h, 2), "queued");
        h.read(&ck).unwrap();
        let brief = h.read(&ck).unwrap();
        assert!(
            brief.contains(&format!("Result (#{msg}): {reply}")),
            "{brief}"
        );
    }

    #[test]
    fn restart_releases_tasks_held_by_an_unfinished_turn() {
        let h = hub();
        let (code, _claude, ck, agy, ak) = setup_room(&h);
        h.create_tasks(
            &ck,
            &[
                spec(Some("a"), "Design", "Design", None),
                spec(Some("b"), "Code", "Implement", Some(vec!["a"])),
            ],
        )
        .unwrap();
        h.dispatch_for_test(&code);
        let turn = h.turn_start(agy).unwrap();
        h.begin_task_turn(agy, &turn).unwrap();
        h.update_task(&ak, 1, "done", None, None).unwrap();
        assert_eq!(task_status(&h, 2), "todo");

        // Hub restarted: the temporary panel is gone.
        h.conn()
            .execute("DELETE FROM temp.pending_results", [])
            .unwrap();
        h.reset_interrupted_tasks().unwrap();
        assert_eq!(task_status(&h, 2), "queued");
    }
}
