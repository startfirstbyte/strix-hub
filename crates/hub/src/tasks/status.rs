//! Task lifecycle rules. Callers retain their transaction, authorization and notifications.
use super::WaitingOn;
use super::retry::MAX_TURN_ATTEMPTS;
use super::stage_history::{self, Stage, WaitReason};
use crate::{
    harness::{self, Completion, profiles::software::workflow},
    permissions::REQUEST_TTL_SECS,
};
use anyhow::{Result, anyhow, bail};
use rusqlite::{
    Connection, params, params_from_iter,
    types::{FromSql, FromSqlError, FromSqlResult, ToSql, ToSqlOutput, Value, ValueRef},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TaskStatus {
    Todo,
    Queued,
    Running,
    Done,
    Blocked,
    Failed,
    Cancelled,
}

impl TaskStatus {
    const ALL: [Self; 7] = [
        Self::Todo,
        Self::Queued,
        Self::Running,
        Self::Done,
        Self::Blocked,
        Self::Failed,
        Self::Cancelled,
    ];

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Todo => "todo",
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Done => "done",
            Self::Blocked => "blocked",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub(super) fn turn_source(self) -> Option<Self> {
        self.accepts_turn().then_some(self)
    }

    fn accepts_turn(self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::Failed)
    }
}

impl FromSql for TaskStatus {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let name = value.as_str()?;
        Self::ALL
            .into_iter()
            .find(|s| s.as_str() == name)
            .ok_or_else(|| FromSqlError::Other(format!("Unknown task status: {name}").into()))
    }
}

impl ToSql for TaskStatus {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(self.as_str().into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Actor {
    Agent,
    Turn,
    User,
    Hub,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Event<'a> {
    Complete {
        note: Option<&'a str>,
        result: Option<i64>,
    },
    Wait(WaitingOn, Option<&'a str>),
    Block(Option<&'a str>),
    Cancel(Option<&'a str>),
    Retry,
    Fail(&'a str, Option<WaitReason>),
    WaitForQuota,
    PendingPermission,
    Requeue,
    /// A retried task goes back to wait, because its assignee has another open task.
    Defer,
    /// A stopped task makes way for a retried task of the same assignee.
    SetAside,
    ReturnForChanges,
    Dispatch,
    Start,
    Recover,
    /// The assignee left the room, so the task waits for another turn.
    HandOff,
}

impl Event<'_> {
    /// Name for logs. Keeps notes and failure text out of log events.
    fn name(&self) -> &'static str {
        match self {
            Self::Complete { .. } => "complete",
            Self::Wait(..) => "wait",
            Self::Block(_) => "block",
            Self::Cancel(_) => "cancel",
            Self::Retry => "retry",
            Self::Fail(..) => "fail",
            Self::WaitForQuota => "wait_for_quota",
            Self::PendingPermission => "pending_permission",
            Self::Requeue => "requeue",
            Self::Defer => "defer",
            Self::SetAside => "set_aside",
            Self::ReturnForChanges => "return_for_changes",
            Self::Dispatch => "dispatch",
            Self::Start => "start",
            Self::Recover => "recover",
            Self::HandOff => "hand_off",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Write<T> {
    Keep,
    Set(Option<T>),
}

#[derive(Debug, PartialEq, Eq)]
enum Finish {
    Keep,
    Clear,
    StampIfMissing,
}

#[derive(Debug, PartialEq, Eq)]
struct Change<'a> {
    status: TaskStatus,
    // Every status write clears waiting_on unless a wait target was supplied.
    waiting_on: Option<WaitingOn>,
    note: Write<&'a str>,
    finished_at: Finish,
    result_msg_id: Write<i64>,
}

#[derive(Debug, PartialEq, Eq)]
enum Rejected {
    Cancelled,
    Already(TaskStatus),
    CannotRetry,
    NotStarted,
    Invalid,
}

impl Rejected {
    fn error(self, id: i64) -> anyhow::Error {
        match self {
            Self::Cancelled => anyhow!("Task #{id} was cancelled"),
            Self::Already(status) => anyhow!("Task #{id} already has status {}", status.as_str()),
            Self::CannotRetry => anyhow!("Only failed or blocked tasks can be retried"),
            Self::NotStarted => anyhow!(
                "Task #{id} has not started. Its turn begins automatically, so wait for it instead of setting its status"
            ),
            Self::Invalid => anyhow!("Invalid transition for task #{id}"),
        }
    }
}

fn transition(from: TaskStatus, actor: Actor, event: Event<'_>) -> Result<Change<'_>, Rejected> {
    use Actor::*;
    use Event::*;
    use TaskStatus::*;
    use Write::{Keep, Set};
    let change = |status| Change {
        status,
        waiting_on: None,
        note: Keep,
        finished_at: Finish::Keep,
        result_msg_id: Keep,
    };
    let terminal = |status| Change {
        finished_at: Finish::StampIfMissing,
        ..change(status)
    };
    let optional = |note: Option<_>| if note.is_some() { Set(note) } else { Keep };
    Ok(match (from, actor, event) {
        (Cancelled, Agent, _) | (Cancelled, User, Complete { .. }) => {
            return Err(Rejected::Cancelled);
        }
        (Done | Cancelled, User, Cancel(_)) => return Err(Rejected::Already(from)),
        (_, Turn, _) if !from.accepts_turn() => return Err(Rejected::Invalid),
        (_, Agent, Complete { note, .. }) => Change {
            note: optional(note),
            ..terminal(Done)
        },
        (_, Turn, Complete { note, result }) | (Running, Hub, Complete { note, result }) => {
            Change {
                note: Set(note),
                result_msg_id: Set(result),
                ..terminal(Done)
            }
        }
        (_, User, Complete { .. }) => terminal(Done),
        (_, Agent, Cancel(note)) => Change {
            note: optional(note),
            ..terminal(Cancelled)
        },
        (_, User, Cancel(_)) => terminal(Cancelled),
        (Running, Hub, Block(note)) => Change {
            note: Set(note),
            ..change(Blocked)
        },
        (Done | Cancelled, Hub, Cancel(_)) => return Err(Rejected::Invalid),
        (_, Hub, Cancel(_)) => terminal(Cancelled),
        // A todo or queued task has no turn yet. Moving it to running here would hide it from
        // dispatch and its assignee would never be woken for it.
        (Todo | Queued, Agent, Wait(..)) => return Err(Rejected::NotStarted),
        (_, Agent, Wait(target, note)) => Change {
            waiting_on: Some(target),
            note: optional(note),
            result_msg_id: Set(None),
            ..change(Running)
        },
        (_, Agent, Block(note)) => Change {
            note: optional(note),
            result_msg_id: Set(None),
            ..change(Blocked)
        },
        (_, Turn, Wait(target, note)) => Change {
            waiting_on: Some(target),
            note: Set(note),
            ..change(Running)
        },
        (_, Turn, Block(note)) => Change {
            note: Set(note),
            ..change(Blocked)
        },
        (_, Turn, Fail(note, _)) => Change {
            note: Set(Some(note)),
            ..change(Failed)
        },
        (_, Turn, WaitForQuota) => Change {
            note: Set(None),
            result_msg_id: Set(None),
            ..change(Todo)
        },
        (_, Turn, PendingPermission) => change(Running),
        (_, Turn, Requeue) | (Todo, Hub, Dispatch) | (Running, Hub, Recover | ReturnForChanges) => {
            change(Queued)
        }
        (Queued, Hub, Defer) => change(Todo),
        (_, Hub, HandOff) if from.accepts_turn() => change(Todo),
        (Failed, Hub, SetAside) => change(Blocked),
        (_, Hub, Start) if from.accepts_turn() => change(Running),
        (Failed | Blocked, User, Retry) => Change {
            note: Set(None),
            finished_at: Finish::Clear,
            ..change(Queued)
        },
        (_, User, Retry) => return Err(Rejected::CannotRetry),
        _ => return Err(Rejected::Invalid),
    })
}

pub(super) fn validate_retry(id: i64, from: TaskStatus) -> Result<()> {
    transition(from, Actor::User, Event::Retry)
        .map(|_| ())
        .map_err(|e| e.error(id))
}

#[derive(Clone, Copy)]
pub(super) enum Target {
    /// State already read in this transaction. Report invalid transitions to the caller.
    Known(i64, TaskStatus),
    /// Guarded operations leave ineligible rows untouched.
    Task(i64),
    Assignment(i64, i64),
    Interrupted,
}

impl Target {
    fn task_id(&self) -> Option<i64> {
        match *self {
            Self::Known(id, _) | Self::Task(id) | Self::Assignment(id, _) => Some(id),
            Self::Interrupted => None,
        }
    }
}

// Generate guards from the same rules as single-row changes. A guarded update may
// cover several source states only when their column effects are identical.
fn guarded(actor: Actor, event: Event<'_>) -> Result<(String, Change<'_>)> {
    let mut accepted = TaskStatus::ALL.into_iter().filter_map(|from| {
        transition(from, actor, event)
            .ok()
            .map(|change| (from, change))
    });
    let (first, change) = accepted
        .next()
        .ok_or_else(|| anyhow!("No eligible task states"))?;
    let mut names = vec![format!("'{}'", first.as_str())];
    for (from, next) in accepted {
        if next != change {
            bail!("Guarded transition has inconsistent column effects");
        }
        names.push(format!("'{}'", from.as_str()));
    }
    Ok((format!("status IN ({})", names.join(",")), change))
}

pub(crate) fn requeue_after_turn(conn: &Connection, task: i64, from: TaskStatus) -> Result<()> {
    apply(conn, Target::Known(task, from), Actor::Turn, Event::Requeue)?;
    Ok(())
}

pub(crate) fn return_for_changes(conn: &Connection, task: i64) -> Result<()> {
    apply(
        conn,
        Target::Known(task, TaskStatus::Running),
        Actor::Hub,
        Event::ReturnForChanges,
    )?;
    Ok(())
}

pub(super) fn apply(
    conn: &Connection,
    target: Target,
    actor: Actor,
    event: Event<'_>,
) -> Result<usize> {
    let (guard, mut change) = transition_for_target(&target, actor, event)?;
    if let (Target::Known(task, from), Event::Complete { note, result }) = (&target, event)
        && *from != TaskStatus::Done
    {
        let previous = harness::pending_completion(conn, *task)?;
        if actor == Actor::User
            && let Some(reason) = workflow::record_user_override(conn, *task)?
        {
            change.note = Write::Set(Some(reason));
            change.result_msg_id =
                Write::Set(result.or_else(|| previous.as_ref().and_then(|entry| entry.result)));
            harness::clear_completion(conn, *task)?;
            return write_change(conn, target, actor, event, guard, change);
        }
        let outcome = harness::check(
            conn,
            *task,
            actor == Actor::User && previous.is_some(),
            previous.is_none(),
        )?;
        let note = note.or_else(|| previous.as_ref().and_then(|entry| entry.note.as_deref()));
        let result = result.or_else(|| previous.as_ref().and_then(|entry| entry.result));
        match outcome {
            Completion::Pass => {
                let self_check = workflow::record_self_check(conn, *task)?;
                if self_check.is_some() || previous.is_some() {
                    change.note = Write::Set(self_check.or(note));
                }
                if previous.is_some() {
                    change.result_msg_id = Write::Set(result);
                    harness::clear_completion(conn, *task)?;
                }
            }
            Completion::WaitUser(reason) => {
                harness::save_completion(conn, *task, note, result)?;
                return write_gate_wait(conn, target, actor, guard, &reason, WaitingOn::User);
            }
            Completion::WaitProvider(reason) => {
                harness::save_completion(conn, *task, note, result)?;
                return write_gate_wait(conn, target, actor, guard, &reason, WaitingOn::Provider);
            }
            Completion::Reject(reason) => {
                harness::clear_completion(conn, *task)?;
                change.status = TaskStatus::Blocked;
                change.note = Write::Set(Some(&reason));
                change.finished_at = Finish::Keep;
                change.result_msg_id = Write::Set(None);
                return write_change(
                    conn,
                    target,
                    actor,
                    Event::Block(Some(&reason)),
                    guard,
                    change,
                );
            }
        }
        return write_change(conn, target, actor, event, guard, change);
    }
    let rows = write_change(conn, target, actor, event, guard, change)?;
    if rows > 0
        && matches!(
            event,
            Event::Cancel(_)
                | Event::Block(_)
                | Event::Fail(..)
                | Event::Retry
                | Event::Wait(..)
                | Event::WaitForQuota
                | Event::Requeue
                | Event::ReturnForChanges
                | Event::HandOff
        )
        && let Some(task) = target.task_id()
    {
        harness::clear_completion(conn, task)?;
        if matches!(
            event,
            Event::Retry | Event::ReturnForChanges | Event::HandOff
        ) {
            harness::reset_gate_state(conn, task)?;
        }
    }
    Ok(rows)
}

fn transition_for_target<'a>(
    target: &Target,
    actor: Actor,
    event: Event<'a>,
) -> Result<(String, Change<'a>)> {
    Ok(match *target {
        Target::Known(id, from) => (
            "status = ?".to_owned(),
            transition(from, actor, event).map_err(|e| e.error(id))?,
        ),
        _ if matches!(event, Event::Complete { .. }) => {
            bail!("Completion requires a known task state")
        }
        _ => guarded(actor, event)?,
    })
}

fn write_gate_wait(
    conn: &Connection,
    target: Target,
    actor: Actor,
    guard: String,
    reason: &str,
    wait: WaitingOn,
) -> Result<usize> {
    write_change(
        conn,
        target,
        actor,
        Event::Wait(wait, Some(reason)),
        guard,
        Change {
            status: TaskStatus::Running,
            waiting_on: Some(wait),
            note: Write::Set(Some(reason)),
            finished_at: Finish::Keep,
            result_msg_id: Write::Keep,
        },
    )
}

fn write_change(
    conn: &Connection,
    target: Target,
    actor: Actor,
    event: Event<'_>,
    guard: String,
    change: Change<'_>,
) -> Result<usize> {
    let mut sql = String::from("UPDATE tasks SET status = ?, waiting_on = ?");
    let mut values: Vec<Value> = vec![
        change.status.as_str().to_owned().into(),
        change.waiting_on.map(|w| w.as_str().to_owned()).into(),
    ];
    if let Write::Set(note) = change.note {
        sql.push_str(", note = ?");
        values.push(note.map(str::to_owned).into());
    }
    if let Write::Set(result) = change.result_msg_id {
        sql.push_str(", result_msg_id = ?");
        values.push(result.into());
    }
    match change.finished_at {
        Finish::Keep => {}
        Finish::Clear => sql.push_str(", finished_at = NULL"),
        Finish::StampIfMissing => {
            sql.push_str(", finished_at = COALESCE(finished_at, unixepoch())")
        }
    }
    sql.push_str(" WHERE ");
    sql.push_str(&guard);
    match target {
        Target::Known(id, from) => {
            values.push(from.as_str().to_owned().into());
            sql.push_str(" AND id = ?");
            values.push(id.into());
        }
        Target::Task(id) => {
            sql.push_str(" AND id = ?");
            values.push(id.into());
        }
        Target::Assignment(id, member) => {
            sql.push_str(" AND id = ? AND member_id = ?");
            values.extend([Value::from(id), Value::from(member)]);
        }
        Target::Interrupted => {
            // A task that waits for an answer has no turn to recover.
            sql.push_str(" AND waiting_on IS NULL
            AND NOT EXISTS (SELECT 1 FROM harness_completions c WHERE c.task_id = tasks.id)
            AND NOT EXISTS (
                SELECT 1 FROM permission_requests p
                WHERE p.task_id = tasks.id AND p.member_id = tasks.member_id
                  AND p.provider = 'antigravity' AND p.status = 'pending'
                  AND p.created_at >= unixepoch() - ?
                  AND json_extract(p.input_json, '$.provider_approval') IS NOT 1
            ) AND member_id IN (SELECT id FROM members WHERE launched_by_hub = 1 AND status != 'removed')");
            values.push(REQUEST_TTL_SECS.into());
        }
    }
    let stage = observed_stage(event);
    let was_stopped = match target.task_id() {
        Some(task) => is_stopped(conn, task)?,
        None => false,
    };
    let rows = match (target.task_id(), stage) {
        (None, Some(stage)) => apply_bulk_stage(conn, sql, values, stage)?,
        (task_id, stage) => {
            let rows = conn
                .prepare_cached(&sql)?
                .execute(params_from_iter(values))?;
            if rows > 0
                && let Some((task_id, stage)) = task_id.zip(stage)
            {
                stage_history::record(conn, task_id, stage);
            }
            rows
        }
    };
    let blocked = change.status == TaskStatus::Blocked;
    if rows > 0
        && let Some(task) = target.task_id()
        && was_stopped != blocked
        && (blocked || !another_task_is_stopped(conn, task)?)
    {
        // A newly blocked task is news. A task that moves on is news only once no other task of
        // the plan is stopped. `retry::after_failure` reports a task that uses up its attempts.
        report_plan_again(conn, task)?;
    }
    tracing::debug!(
        task = target.task_id(),
        ?actor,
        event = event.name(),
        to = change.status.as_str(),
        rows,
        "Task status changed"
    );
    Ok(rows)
}

/// Migration v17 only: cancel the open tasks of a member that left, and what depends on them. The
/// lifecycle functions above need tables and columns that later migrations add. The next Hub start
/// dispatches and reports the plan.
pub(crate) fn cancel_tasks_at_v17(conn: &Connection, member: i64) -> Result<()> {
    conn.execute(
        "WITH RECURSIVE gone(id) AS (
             SELECT id FROM tasks WHERE member_id = ?1 AND status NOT IN ('done', 'cancelled')
             UNION
             SELECT d.task_id FROM task_deps d JOIN gone ON d.depends_on = gone.id
         )
         UPDATE tasks SET status = 'cancelled', waiting_on = NULL,
                finished_at = COALESCE(finished_at, unixepoch())
         WHERE id IN gone AND status NOT IN ('done', 'cancelled')",
        [member],
    )?;
    Ok(())
}

/// Let the Master hear the next outcome of the task's plan, even if it already heard one.
pub(super) fn report_plan_again(conn: &Connection, task: i64) -> Result<()> {
    conn.execute(
        "UPDATE plans SET reported_at = NULL WHERE id = (SELECT plan_id FROM tasks WHERE id = ?1)",
        [task],
    )?;
    Ok(())
}

/// Whether the task needs the user or the Master. A failed task between automatic attempts does
/// not. Retry, Resume and Restart reset the count, so a failed task without one was stopped.
fn is_stopped(conn: &Connection, task: i64) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE id = ?1 AND (status = 'blocked'
             OR (status = 'failed' AND turn_failures NOT BETWEEN 1 AND ?2)))",
        params![task, MAX_TURN_ATTEMPTS - 1],
        |r| r.get(0),
    )?)
}

/// Whether another task of the plan is stopped, as the plan report in `dispatch` counts it.
fn another_task_is_stopped(conn: &Connection, task: i64) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks
             WHERE plan_id = (SELECT plan_id FROM tasks WHERE id = ?1) AND id <> ?1
               AND (status = 'blocked' OR (status = 'failed' AND turn_failures >= ?2)))",
        params![task, MAX_TURN_ATTEMPTS],
        |r| r.get(0),
    )?)
}

fn apply_bulk_stage(
    conn: &Connection,
    mut sql: String,
    values: Vec<Value>,
    stage: Stage,
) -> Result<usize> {
    sql.push_str(" RETURNING id");
    let ids: Vec<i64> = conn
        .prepare_cached(&sql)?
        .query_map(params_from_iter(values), |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for &id in &ids {
        stage_history::record(conn, id, stage);
    }
    Ok(ids.len())
}

fn observed_stage(event: Event<'_>) -> Option<Stage> {
    match event {
        Event::Start => Some(Stage::Run),
        Event::Wait(WaitingOn::User, _) => Some(Stage::Clarify),
        Event::Fail(_, reason) => Some(Stage::Wait(reason)),
        Event::WaitForQuota => Some(Stage::Wait(Some(WaitReason::Quota))),
        Event::Dispatch
        | Event::Wait(WaitingOn::Provider, _)
        | Event::Block(_)
        | Event::Retry
        | Event::PendingPermission
        | Event::Requeue
        | Event::Defer
        | Event::SetAside
        | Event::ReturnForChanges
        | Event::Recover
        | Event::HandOff => Some(Stage::Wait(None)),
        Event::Complete { .. } | Event::Cancel(_) => None,
    }
}

pub(super) fn insert(
    conn: &Connection,
    plan_id: i64,
    task: &super::plan::PreparedTask,
    member_id: i64,
    step_id: Option<&str>,
) -> Result<i64> {
    conn.execute(
        "INSERT INTO tasks(plan_id, member_id, label_id, title, brief, status, provider_pinned, step_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        rusqlite::params![
            plan_id,
            member_id,
            task.label_id,
            task.title,
            task.brief,
            TaskStatus::Todo,
            task.pinned_member.is_some(),
            step_id
        ],
    )?;
    let task_id = conn.last_insert_rowid();
    stage_history::record(conn, task_id, Stage::Plan);
    Ok(task_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Actor::*;
    use Event::*;
    use TaskStatus::*;

    #[test]
    fn statuses_round_trip_as_sql_text() {
        let conn = Connection::open_in_memory().unwrap();
        for status in TaskStatus::ALL {
            let stored: TaskStatus = conn.query_row("SELECT ?", [status], |r| r.get(0)).unwrap();
            assert_eq!(stored, status);
        }
        assert!(
            conn.query_row("SELECT 'unknown'", [], |r| r.get::<_, TaskStatus>(0))
                .is_err()
        );
    }

    #[test]
    fn transition_matrix() {
        let done = Complete {
            note: None,
            result: None,
        };
        let active = &[Queued, Running, Failed][..];
        let open = &[Todo, Queued, Running, Blocked, Failed][..];
        let live = &[Todo, Queued, Running, Blocked, Failed, Done][..];
        for (actor, event, sources, to) in [
            (Agent, done, live, Done),
            (Turn, done, active, Done),
            (User, done, live, Done),
            (Agent, Cancel(None), live, Cancelled),
            (User, Cancel(None), open, Cancelled),
            (Hub, Cancel(None), open, Cancelled),
            (
                Agent,
                Wait(WaitingOn::User, None),
                &[Running, Blocked, Failed, Done][..],
                Running,
            ),
            (Turn, Wait(WaitingOn::Provider, None), active, Running),
            (Agent, Block(None), live, Blocked),
            (Turn, Block(None), active, Blocked),
            (Hub, Block(None), &[Running], Blocked),
            (Turn, Fail("reason", None), active, Failed),
            (Turn, WaitForQuota, active, Todo),
            (Turn, PendingPermission, active, Running),
            (Turn, Requeue, active, Queued),
            (Hub, Dispatch, &[Todo], Queued),
            (Hub, HandOff, active, Todo),
            (Hub, Start, active, Running),
            (Hub, Recover, &[Running], Queued),
            (User, Retry, &[Failed, Blocked], Queued),
        ] {
            for from in TaskStatus::ALL {
                assert_eq!(
                    transition(from, actor, event).ok().map(|c| c.status),
                    sources.contains(&from).then_some(to),
                    "{from:?} {actor:?} {event:?}"
                );
            }
        }
        assert_eq!(transition(Cancelled, Agent, done), Err(Rejected::Cancelled));
        assert_eq!(
            transition(Done, User, Cancel(None)),
            Err(Rejected::Already(Done))
        );
        assert_eq!(transition(Failed, Hub, done), Err(Rejected::Invalid));
    }

    // Scan SQL literals, including multiline statements. A status predicate in WHERE
    // is a read, as in the deferred result message attachment in settle_task_turn.
    fn writes_status(sql: &str) -> bool {
        let normalized = sql.to_ascii_lowercase();
        let tokens: Vec<_> = normalized
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .filter(|word| !word.is_empty())
            .collect();
        tokens.windows(2).enumerate().any(|(i, pair)| {
            let columns = &tokens[i + 2..];
            match pair {
                ["update", "tasks"] => columns
                    .iter()
                    .take_while(|w| **w != "where")
                    .any(|w| *w == "status"),
                ["into", "tasks"] => {
                    tokens[..i]
                        .iter()
                        .any(|w| matches!(*w, "insert" | "replace"))
                        && columns
                            .iter()
                            .take_while(|w| !matches!(**w, "values" | "select"))
                            .any(|w| *w == "status")
                }
                _ => false,
            }
        })
    }

    #[test]
    fn agent_and_turn_waits_and_blocks_treat_prior_results_differently() {
        for event in [Wait(WaitingOn::Provider, None), Block(None)] {
            let agent = transition(Running, Agent, event).unwrap();
            let turn = transition(Running, Turn, event).unwrap();
            assert_eq!(agent.note, Write::Keep);
            assert_eq!(turn.note, Write::Set(None));
            assert_eq!(agent.result_msg_id, Write::Set(None));
            assert_eq!(turn.result_msg_id, Write::Keep);
        }
    }

    #[test]
    fn status_scan_distinguishes_writes_from_filters() {
        assert!(writes_status(
            "update tasks\n SET note = ?, STATUS=? WHERE id=?"
        ));
        assert!(writes_status(
            "INSERT OR REPLACE INTO tasks(id, status) VALUES (?, ?)"
        ));
        assert!(!writes_status(
            "UPDATE tasks SET result_msg_id=? WHERE status='done'"
        ));
        assert!(!writes_status("INSERT INTO tasks(id,title) VALUES (?, ?)"));
    }

    #[test]
    fn task_status_writes_stay_in_this_module() {
        use std::{fs, path::Path};
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut dirs = vec![root.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                if path.extension().is_none_or(|ext| ext != "rs")
                    || path == root.join("tasks/status.rs")
                    || path == root.join("hub/tests.rs")
                    || path == root.join("hub/answer/tests.rs")
                    || path == root.join("tasks/tests.rs")
                    || path == root.join("storage/db/tests.rs")
                {
                    continue;
                }
                let source = fs::read_to_string(&path).unwrap();
                // Also exclude inline test modules from the production SQL scan.
                let mut in_tests = false;
                let mut production = String::new();
                for line in source.lines() {
                    if line == "mod tests {" && production.trim_end().ends_with("#[cfg(test)]") {
                        in_tests = true;
                    }
                    if !in_tests {
                        production.push_str(line);
                        production.push('\n');
                    } else if line == "}" {
                        in_tests = false;
                    }
                }
                for sql in production.split(['"', ';']) {
                    assert!(
                        !writes_status(sql),
                        "Task status write in {}: {sql}",
                        path.display()
                    );
                }
            }
        }
    }
}
