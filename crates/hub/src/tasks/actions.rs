use std::collections::{HashMap, HashSet};

use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, params};

use super::dispatch::{
    cascade_cancel_dependents, defer_behind_open_task, deliver_assignment, dispatch_and_report,
};
use super::handoff;
use super::retry;
use super::status::{self, Actor, Event, Target, TaskStatus};
use super::{PlanView, TaskView, UpdateState};
use crate::{
    activity::{DoneTool, Step},
    harness::profiles::software::{
        verification::{self, Evidence},
        workflow,
    },
    hub::{Hub, insert_message, room_id, room_members},
    permissions::REQUEST_TTL_SECS,
    text,
};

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
            if let Some(rm) = members
                .iter()
                .find(|rm| rm.id != owner_id && text::same_name(name, &rm.label))
            {
                return Some(rm.label.clone());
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
            let found: Option<(i64, TaskStatus, i64)> = tx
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
            if task_room_id != m.room_id {
                bail!("Task #{task_id} is not in this room");
            }
            if state == UpdateState::Cancelled {
                if !m.is_master {
                    bail!("Only the Master can cancel tasks");
                }
            } else if owner_id != m.id {
                bail!("Only the assignee can set this status");
            }
            if state == UpdateState::Done
                && !matches!(from, TaskStatus::Done | TaskStatus::Cancelled)
            {
                verification::submit_evidence(&tx, task_id, evidence)?;
            } else if !evidence.is_empty() {
                bail!("Submit evidence when completing an open task");
            }
            let event = match state {
                UpdateState::Done => Event::Complete {
                    note: clean_note,
                    result: None,
                },
                UpdateState::Waiting(target) => Event::Wait(target, clean_note),
                UpdateState::Blocked => Event::Block(clean_note),
                UpdateState::Cancelled => Event::Cancel(clean_note),
            };
            status::apply(&tx, Target::Known(task_id, from), Actor::Agent, event)?;
            if state == UpdateState::Done {
                let (actual, waiting): (TaskStatus, Option<String>) = tx.query_row(
                    "SELECT status, waiting_on FROM tasks WHERE id = ?1",
                    [task_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
                if let Some(waiting) = waiting {
                    state_name = format!("waiting on {waiting} (harness gate)");
                } else if actual == TaskStatus::Blocked {
                    state_name = "blocked (harness gate)".into();
                }
                let in_turn =
                    crate::lock_or_recover(&self.active_turns, "active_turns").contains_key(&m.id);
                if in_turn && from != TaskStatus::Done && actual != TaskStatus::Blocked {
                    tx.execute(
                        "INSERT OR REPLACE INTO temp.pending_results (task_id, member_id)
                         VALUES (?1, ?2)",
                        params![task_id, m.id],
                    )?;
                }
            } else if state == UpdateState::Cancelled {
                cascade_cancel_dependents(&tx, m.room_id, &[task_id])?;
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
    brief: String,
    status: String,
    waiting_on: Option<String>,
    note: Option<String>,
    run_seconds: i64,
    tool_count: i64,
    steps_json: String,
    tools_json: String,
}

fn load_incomplete_deps(conn: &Connection, rid: i64) -> Result<HashMap<i64, Vec<String>>> {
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
    for row in dep_stmt.query_map([rid], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))? {
        let (tid, label) = row?;
        incomplete_deps.entry(tid).or_default().push(label);
    }
    Ok(incomplete_deps)
}

fn load_raw_tasks(conn: &Connection, rid: i64) -> Result<Vec<RawTask>> {
    Ok(conn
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
        .collect::<Result<_, _>>()?)
}

fn map_task_view(
    conn: &Connection,
    rid: i64,
    rt: RawTask,
    incomplete_deps: &HashMap<i64, Vec<String>>,
    pending_perm_tasks: &HashSet<i64>,
    review_decisions: &HashSet<i64>,
) -> Result<TaskView> {
    let (state, waiting_for) = match rt.status.as_str() {
        "todo" => match incomplete_deps.get(&rt.id) {
            Some(labels) if !labels.is_empty() => {
                ("waiting_dep".to_string(), Some(labels.join(", ")))
            }
            _ => ("todo".to_string(), None),
        },
        "running" => {
            if pending_perm_tasks.contains(&rt.id) || rt.waiting_on.as_deref() == Some("user") {
                ("needs_user".to_string(), None)
            } else if rt.waiting_on.as_deref() == Some("provider") {
                let target =
                    find_target_provider(conn, rid, rt.id, rt.member_id, rt.note.as_deref())?;
                ("waiting_provider".to_string(), target)
            } else {
                ("running".to_string(), None)
            }
        }
        other => (other.to_string(), None),
    };
    let steps: Vec<Step> = serde_json::from_str(&rt.steps_json).unwrap_or_default();
    let tools: Vec<DoneTool> = serde_json::from_str(&rt.tools_json).unwrap_or_default();
    Ok(TaskView {
        id: rt.id,
        member_id: rt.member_id,
        provider: rt.provider,
        label: rt.label,
        title: rt.title,
        brief: rt.brief,
        state,
        waiting_for,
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

        let incomplete_deps = load_incomplete_deps(&conn, rid)?;
        let pending_perm_tasks: HashSet<i64> = conn
            .prepare(
                "SELECT DISTINCT task_id FROM permission_requests
                 WHERE room_id = ?1 AND task_id IS NOT NULL AND status = 'pending' AND created_at >= unixepoch() - ?2",
            )?
            .query_map(params![rid, REQUEST_TTL_SECS], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let review_decisions = workflow::tasks_awaiting_review_decision(&conn, rid)?;
        let raw_tasks = load_raw_tasks(&conn, rid)?;

        let mut by_plan: HashMap<i64, Vec<TaskView>> = HashMap::new();
        for rt in raw_tasks {
            let plan_id = rt.plan_id;
            let view = map_task_view(
                &conn,
                rid,
                rt,
                &incomplete_deps,
                &pending_perm_tasks,
                &review_decisions,
            )?;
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
        if action == "review" {
            return self.request_another_review(task_id);
        }
        let event = match action {
            "retry" => Event::Retry,
            "cancel" => Event::Cancel(None),
            "done" => Event::Complete {
                note: None,
                result: None,
            },
            // rules-check: allow rust-5-wildcard-arm the action is text from the request
            _ => bail!("Action must be retry, cancel, done, or review"),
        };
        let woken = {
            let conn = self.conn();
            let tx = conn.unchecked_transaction()?;
            let found: Option<(i64, i64, TaskStatus, String, String, String)> = tx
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
            if action == "retry" && m_status == "removed" {
                status::validate_retry(task_id, from)?;
                bail!("{m_label} has left the room");
            }
            status::apply(&tx, target, Actor::User, event)?;
            let woken = match action {
                "retry" => {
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
                            "event",
                            &body,
                            None,
                            Some(task_id),
                        )?;
                        deliver_assignment(&tx, room_id, msg_id, member_id)?
                    }
                }
                "cancel" => {
                    cascade_cancel_dependents(&tx, room_id, &[task_id])?;
                    dispatch_and_report(&tx, room_id)?
                }
                "done" => dispatch_and_report(&tx, room_id)?,
                #[expect(
                    clippy::unreachable,
                    reason = "the first match rejects every other action"
                )]
                _ => unreachable!(),
            };
            tx.commit()?;
            if action == "cancel" {
                self.cancel_task_turn(member_id, task_id);
            }
            woken
        };
        if action == "retry" {
            self.wake_for_user(&woken);
        } else {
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
