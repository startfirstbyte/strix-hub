use crate::hub::MemberStatus;
use crate::hub::MessageKind;
use std::collections::{HashMap, HashSet};

use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, params};

use super::dispatch::{
    cascade_cancel_dependents, defer_behind_open_task, deliver_assignment, dispatch_and_report,
};
use super::handoff;
use super::retry;
use super::status::{self, Actor, Event, Target, TaskStatus};
use super::wait::{Blockers, Subject};
use super::{PlanView, TaskView, UpdateState};
use crate::{
    activity::{DoneTool, Step},
    harness::profiles::software::{
        verification::{self, Evidence},
        workflow,
    },
    hub::{Hub, Member, insert_message, room_id},
};

/// What the user can do with a task. The UI mirrors these in `src/lib/api/tasks.ts`.
enum TaskAction {
    /// Ask for another review round, which leaves the task's status to the review.
    Review,
    Change(TaskChange),
}

/// An action that moves the task to another status.
#[derive(Clone, Copy)]
enum TaskChange {
    Retry,
    Cancel,
    Done,
}

impl TaskAction {
    fn parse(action: &str) -> Result<Self> {
        match action {
            "review" => Ok(Self::Review),
            "retry" => Ok(Self::Change(TaskChange::Retry)),
            "cancel" => Ok(Self::Change(TaskChange::Cancel)),
            "done" => Ok(Self::Change(TaskChange::Done)),
            // rules-check: allow rust-5-wildcard-arm the action is text from the request
            _ => bail!("Action must be retry, cancel, done, or review"),
        }
    }
}

/// The owner and status of the task that `member` asks to move to `state`, once it may.
fn reportable_task(
    conn: &Connection,
    member: &Member,
    task_id: i64,
    state: UpdateState,
) -> Result<(i64, TaskStatus)> {
    let found: Option<(i64, TaskStatus, i64)> = conn
        .query_row(
            "SELECT t.member_id, t.status, p.room_id
             FROM tasks t JOIN plans p ON p.id = t.plan_id
             WHERE t.id = ?1",
            [task_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((owner_id, from, task_room_id)) = found else {
        bail!("Task #{task_id} does not exist");
    };
    if task_room_id != member.room_id {
        bail!("Task #{task_id} is not in this room");
    }
    if state == UpdateState::Cancelled {
        if !member.is_master {
            bail!("Only the Master can cancel tasks");
        }
    } else if owner_id != member.id {
        bail!("Only the assignee can set this status");
    }
    Ok((owner_id, from))
}

/// Records the reported state and the evidence that a completion carries. A harness gate can hold
/// a completed task instead.
fn apply_reported_state(
    conn: &Connection,
    task_id: i64,
    from: TaskStatus,
    state: UpdateState,
    note: Option<&str>,
    evidence: &[Evidence],
) -> Result<()> {
    if state == UpdateState::Done && !matches!(from, TaskStatus::Done | TaskStatus::Cancelled) {
        verification::submit_evidence(conn, task_id, evidence)?;
    } else if !evidence.is_empty() {
        bail!("Submit evidence when completing an open task");
    }
    let event = match state {
        UpdateState::Done => Event::Complete { note, result: None },
        UpdateState::Waiting(target) => Event::Wait(target, note),
        UpdateState::Blocked => Event::Block(note),
        UpdateState::Cancelled => Event::Cancel(note),
    };
    status::apply(conn, Target::Known(task_id, from), Actor::Agent, event)?;
    Ok(())
}

impl Hub {
    #[cfg(test)]
    pub(crate) fn update_task(
        &self,
        key: &str,
        task_id: i64,
        state: &str,
        waiting_on: Option<&str>,
        note: Option<&str>,
    ) -> Result<String> {
        self.update_task_with_evidence(key, task_id, state, waiting_on, note, &[])
    }

    /// What an accepted `done` report leads to. Returns how to name the state when a harness gate
    /// holds the task instead.
    fn record_completion(
        &self,
        tx: &Connection,
        task_id: i64,
        member_id: i64,
        from: TaskStatus,
    ) -> Result<Option<String>> {
        let (actual, waiting): (TaskStatus, Option<String>) = tx.query_row(
            "SELECT status, waiting_on FROM tasks WHERE id = ?1",
            [task_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        // The reply of the turn that completed the task becomes its result.
        let in_turn =
            crate::lock_or_recover(&self.active_turns, "active_turns").contains_key(&member_id);
        if in_turn && from != TaskStatus::Done && actual != TaskStatus::Blocked {
            tx.execute(
                "INSERT OR REPLACE INTO temp.pending_results (task_id, member_id)
                 VALUES (?1, ?2)",
                params![task_id, member_id],
            )?;
        }
        Ok(match waiting {
            Some(waiting) => Some(format!("waiting on {waiting} (harness gate)")),
            None if actual == TaskStatus::Blocked => Some("blocked (harness gate)".into()),
            None => None,
        })
    }

    /// Update task state and atomically save the assignee's verification evidence.
    pub(crate) fn update_task_with_evidence(
        &self,
        key: &str,
        task_id: i64,
        state: &str,
        waiting_on: Option<&str>,
        note: Option<&str>,
        evidence: &[Evidence],
    ) -> Result<String> {
        let m = self.member(key)?;
        let mut state_name = state.to_owned();
        let state = UpdateState::parse(state, waiting_on)?;
        let clean_note = note.map(str::trim).filter(|n| !n.is_empty());

        let woken = {
            let conn = self.conn();
            let tx = conn.unchecked_transaction()?;
            let (owner_id, from) = reportable_task(&tx, &m, task_id, state)?;
            apply_reported_state(&tx, task_id, from, state, clean_note, evidence)?;
            match state {
                UpdateState::Done => {
                    if let Some(held) = self.record_completion(&tx, task_id, m.id, from)? {
                        state_name = held;
                    }
                }
                UpdateState::Cancelled => {
                    cascade_cancel_dependents(&tx, m.room_id, &[task_id])?;
                }
                UpdateState::Waiting(_) | UpdateState::Blocked => {}
            }
            if state != UpdateState::Done {
                tx.execute(
                    "DELETE FROM temp.pending_results WHERE task_id = ?1",
                    [task_id],
                )?;
            }
            let woken = dispatch_and_report(&tx, m.room_id)?;
            tx.commit()?;
            // The assignee reporting on its own task keeps its turn to post the explanation.
            if matches!(state, UpdateState::Blocked | UpdateState::Cancelled) && owner_id != m.id {
                self.cancel_task_turn(owner_id, task_id);
            }
            if owner_id != m.id {
                self.forget_own_update(owner_id, task_id);
            }
            // Write the marker after commit but still hold the key `conn` : `settle_task_turn` read the marker
            // also under `conn` (self-keyed conn -> marker) so as not to go about between the two steps.
            crate::lock_or_recover(&self.task_updated_in_turn, "task_updated_in_turn")
                .entry(m.id)
                .or_default()
                .insert(task_id);
            woken
        };
        if !woken.is_empty() {
            self.wake(&woken);
        }
        Ok(format!("Updated task #{task_id} to {state_name}"))
    }
}

struct RawTask {
    id: i64,
    plan_id: i64,
    member_id: i64,
    provider: String,
    label: String,
    title: String,
    status: TaskStatus,
    waiting_on: Option<String>,
    note: Option<String>,
    run_seconds: i64,
    tool_count: i64,
    steps_json: String,
    tools_json: String,
}

fn load_raw_tasks(conn: &Connection, rid: i64) -> Result<Vec<RawTask>> {
    Ok(conn
        .prepare(
            "SELECT t.id, t.plan_id, t.member_id, m.label, l.name, t.title,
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
                status: r.get(6)?,
                waiting_on: r.get(7)?,
                note: r.get(8)?,
                run_seconds: r.get(9)?,
                tool_count: r.get(10)?,
                steps_json: r.get(11)?,
                tools_json: r.get(12)?,
            })
        })?
        .collect::<Result<_, _>>()?)
}

fn map_task_view(
    conn: &Connection,
    rid: i64,
    rt: RawTask,
    blockers: &Blockers,
    review_decisions: &HashSet<i64>,
) -> Result<TaskView> {
    let subject = Subject {
        id: rt.id,
        member_id: rt.member_id,
        status: rt.status,
        waiting_on: rt.waiting_on.as_deref(),
        note: rt.note.as_deref(),
    };
    let shown = blockers.show(conn, rid, &subject)?;
    let steps: Vec<Step> = serde_json::from_str(&rt.steps_json).unwrap_or_default();
    let tools: Vec<DoneTool> = serde_json::from_str(&rt.tools_json).unwrap_or_default();
    Ok(TaskView {
        id: rt.id,
        member_id: rt.member_id,
        provider: rt.provider,
        label: rt.label,
        title: rt.title,
        state: shown.state.to_string(),
        waiting_for: shown.waiting_for,
        wait: shown.wait,
        can_request_review: review_decisions.contains(&rt.id),
        note: rt.note,
        run_seconds: rt.run_seconds,
        tool_count: rt.tool_count,
        steps,
        tools,
    })
}

impl Hub {
    /// A list of plans and tasks of a room to display on the interface.
    pub(crate) fn room_tasks(&self, code: &str) -> Result<Vec<PlanView>> {
        // Read before the database lock: the retry times have their own.
        let retries = self.pending_retries();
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

        let blockers = Blockers::load(&conn, rid, retries)?;
        let review_decisions = workflow::tasks_awaiting_review_decision(&conn, rid)?;
        let raw_tasks = load_raw_tasks(&conn, rid)?;

        let mut by_plan: HashMap<i64, Vec<TaskView>> = HashMap::new();
        for rt in raw_tasks {
            let plan_id = rt.plan_id;
            let view = map_task_view(&conn, rid, rt, &blockers, &review_decisions)?;
            by_plan.entry(plan_id).or_default().push(view);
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

    /// User interaction on one thing: `retry`, `cancel`, `done` or `review`.
    pub(crate) fn task_action(&self, task_id: i64, action: &str) -> Result<()> {
        let change = match TaskAction::parse(action)? {
            TaskAction::Review => return self.request_another_review(task_id),
            TaskAction::Change(change) => change,
        };
        let event = match change {
            TaskChange::Retry => Event::Retry,
            TaskChange::Cancel => Event::Cancel(None),
            TaskChange::Done => Event::Complete {
                note: None,
                result: None,
            },
        };
        let woken = {
            let conn = self.conn();
            let tx = conn.unchecked_transaction()?;
            let found: Option<(i64, i64, TaskStatus, String, MemberStatus, String)> = tx
                .query_row(
                    "SELECT t.member_id, p.room_id, t.status, m.label, m.status, l.name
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
                        ))
                    },
                )
                .optional()?;
            let Some((member_id, room_id, from, m_label, m_status, label_name)) = found else {
                bail!("Task #{task_id} does not exist");
            };
            let title: String =
                tx.query_row("SELECT title FROM tasks WHERE id = ?1", [task_id], |r| {
                    r.get(0)
                })?;

            let target = Target::Known(task_id, from);
            // Validate the source before reporting a removed assignee, as in the original API.
            match change {
                TaskChange::Retry if m_status == MemberStatus::Removed => {
                    status::validate_retry(task_id, from)?;
                    bail!("{m_label} has left the room");
                }
                TaskChange::Retry | TaskChange::Cancel | TaskChange::Done => {}
            }
            status::apply(&tx, target, Actor::User, event)?;
            let woken = match change {
                TaskChange::Retry => {
                    retry::clear(&tx, task_id)?;
                    if let Some(woken) =
                        defer_behind_open_task(&tx, room_id, task_id, member_id, &m_label)?
                    {
                        woken
                    } else {
                        let mut body = format!(
                            "Retrying task #{task_id} for @{m_label} ({label_name}): {title}"
                        );
                        if let Some(context) = handoff::assignment_context(&tx, task_id)? {
                            body.push_str(&context);
                        }
                        let msg_id = insert_message(
                            &tx,
                            room_id,
                            None,
                            MessageKind::Event,
                            &body,
                            None,
                            Some(task_id),
                        )?;
                        deliver_assignment(&tx, room_id, msg_id, member_id)?
                    }
                }
                TaskChange::Cancel => {
                    cascade_cancel_dependents(&tx, room_id, &[task_id])?;
                    dispatch_and_report(&tx, room_id)?
                }
                TaskChange::Done => dispatch_and_report(&tx, room_id)?,
            };
            tx.commit()?;
            match change {
                TaskChange::Cancel => {
                    self.cancel_task_turn(member_id, task_id);
                    self.forget_own_update(member_id, task_id);
                }
                TaskChange::Done => self.forget_own_update(member_id, task_id),
                TaskChange::Retry => {}
            }
            woken
        };
        match change {
            TaskChange::Retry => self.wake_for_user(&woken),
            TaskChange::Cancel | TaskChange::Done => self.wake(&woken),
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
