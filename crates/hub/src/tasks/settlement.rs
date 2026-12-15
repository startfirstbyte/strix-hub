use std::{collections::HashSet, time::Instant};

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};

use super::dispatch::{deliver_assignment, dispatch_and_report, dispatch_and_report_for};
use super::status::{self, Actor, Event, Target, TaskStatus};
use super::{WaitingOn, short_summary};
use crate::{
    activity::{DoneTool, MAX_RECENT},
    hub::{Hub, TurnStart, insert_message, mentioned, room_members, starts_with_keyword},
    permissions::has_pending_for_task,
    text,
};

/// Final data used to determine the agent's current working status.
pub(crate) struct TaskTurnInput<'a> {
    /// Sliding stopped (Restart, Resume, delete from the room) or the user reopened the agent.
    pub(crate) stopped: bool,
    /// The fault of the turn (if any).
    pub(crate) error: Option<&'a str>,
    /// The agent also requested permission pending approval.
    pub(crate) has_pending_permission: bool,
    /// In turn, the agent called `hub_task_update` for this very thing.
    pub(crate) mcp_updated_this_task: bool,
    pub(crate) woken_by_user: bool,
    pub(crate) claude_denied: bool,
    /// The final answer of the turn.
    pub(crate) reply: Option<&'a str>,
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
        TaskTurnDecision::Done { .. } if input.claude_denied => TaskTurnDecision::Blocked {
            note: Some("Claude Code action declined".into()),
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
pub(super) fn ask_waiting_on(mentions_other_provider: bool) -> WaitingOn {
    if mentions_other_provider {
        WaitingOn::Provider
    } else {
        WaitingOn::User
    }
}

impl Hub {
    /// Sign up to start an agent turn: save `TurnStart`, delete the `task_updated_in_turn` flag,
    /// And if it's not just a reading of the plan report, then take the opening to `running`.
    #[cfg(test)]
    pub(crate) fn begin_task_turn(&self, member_id: i64, turn: &TurnStart) -> Result<()> {
        self.register_turn(&self.conn(), member_id, turn)
    }

    // Call while holding the connection so admission cannot replace the matched turn.
    pub(super) fn cancel_task_turn(&self, member: i64, task: i64) {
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
            status::apply(
                conn,
                Target::Assignment(task_id, member_id),
                Actor::Hub,
                Event::Start,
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
    pub(crate) fn record_turn_activity(&self, room_id: i64, member_id: i64, turn: &TurnStart) {
        let Some(exec_task_id) = turn.exec_task_id else {
            return;
        };
        if turn.is_plan_report_only {
            return;
        }
        let Some(snap) = self.snapshot_activity(member_id) else {
            return;
        };
        let conn = self.conn();
        let found: rusqlite::Result<Option<(i64, String)>> = conn
            .query_row(
                "SELECT id, tools_json FROM tasks
                 WHERE member_id = ?1 AND status IN ('queued','running','failed')
                 ORDER BY id LIMIT 1",
                [member_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional();
        let (task_id, existing_tools_json) = match found {
            Ok(Some(task)) => task,
            Ok(None) => return,
            Err(error) => {
                tracing::warn!(target: super::LOG_TARGET, room = room_id, member = member_id, task = exec_task_id,
                    %error, "Could not read task activity");
                return;
            }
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
        let stored = if !snap.steps.is_empty() {
            let steps_json = serde_json::to_string(&snap.steps).unwrap_or_else(|_| "[]".into());
            conn.execute(
                "UPDATE tasks
                 SET run_seconds = run_seconds + ?2, tool_count = tool_count + ?3,
                     steps_json = ?4, tools_json = ?5
                 WHERE id = ?1",
                params![task_id, elapsed, tool_count, steps_json, tools_json],
            )
        } else {
            conn.execute(
                "UPDATE tasks
                 SET run_seconds = run_seconds + ?2, tool_count = tool_count + ?3,
                     tools_json = ?4
                 WHERE id = ?1",
                params![task_id, elapsed, tool_count, tools_json],
            )
        };
        if let Err(error) = stored {
            tracing::warn!(target: super::LOG_TARGET, room = room_id, member = member_id, task = task_id,
                %error, "Could not save task activity");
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
        let claude_denied = active.as_ref().is_some_and(|turn| turn.claude_denied);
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
                && let Some((task_id, label_name, title, current)) = tx
                    .query_row(
                        "SELECT t.id, l.name, t.title, t.status
                         FROM tasks t JOIN labels l ON l.id = t.label_id
                         WHERE t.id = ?1 AND t.member_id = ?2",
                        params![turn_task_id, member_id],
                        |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, TaskStatus>(3)?,
                            ))
                        },
                    )
                    .optional()?
                && let Some(from) = current.turn_source()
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
                    claude_denied,
                    reply,
                });
                let apply =
                    |event| status::apply(&tx, Target::Known(task_id, from), Actor::Turn, event);
                match &decision {
                    TaskTurnDecision::Requeue => {
                        apply(Event::Requeue)?;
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
                        apply(Event::Fail(note))?;
                    }
                    TaskTurnDecision::KeepRunningPendingPermission => {
                        apply(Event::PendingPermission)?;
                    }
                    TaskTurnDecision::KeepTaskState => {
                        if updated_task != Some(task_id)
                            && let Some(wait) = active.and_then(|turn| turn.prior_waiting_on)
                        {
                            tx.execute(
                                "UPDATE tasks SET waiting_on = ?2 WHERE id = ?1",
                                params![task_id, wait],
                            )?;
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
                        apply(Event::Wait(
                            ask_waiting_on(mentions_other_provider),
                            note.as_deref(),
                        ))?;
                    }
                    TaskTurnDecision::Blocked { note } => {
                        apply(Event::Block(note.as_deref()))?;
                    }
                    TaskTurnDecision::Done { note } => {
                        apply(Event::Complete {
                            note: note.as_deref(),
                            result: result_msg_id,
                        })?;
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
    pub(crate) fn reset_interrupted_tasks(&self) -> Result<usize> {
        let (reset_count, woken) = {
            let conn = self.conn();
            let tx = conn.unchecked_transaction()?;
            let reset_count = status::apply(&tx, Target::Interrupted, Actor::Hub, Event::Recover)?;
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
}
