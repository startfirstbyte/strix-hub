use crate::hub::MemberStatus;
use crate::hub::MessageKind;
use std::{collections::HashSet, time::Instant};

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};

use super::dispatch::{deliver_assignment, dispatch_and_report, dispatch_and_report_for};
use super::question;
use super::retry::{self, FailedTask};
use super::stage_history::{self, Stage, WaitReason};
use super::status::{self, Actor, Event, Target, TaskStatus};
use super::{WaitingOn, short_summary};
use crate::{
    activity::{DoneTool, MAX_RECENT},
    agents::{CHECK_LAST_ACTION, post_continue_notice},
    harness::{self, profiles::software::workflow},
    hub::{Hub, TurnStart, insert_message, mentioned, room_members, starts_with_keyword},
    permissions::{RoomPermissionMode, awaits_decision, has_pending_for_task},
    text,
};

/// Final data used to determine the agent's current working status.
pub(crate) struct TaskTurnInput<'a> {
    /// Sliding stopped (Restart, Resume, delete from the room) or the user reopened the agent.
    pub(crate) stopped: bool,
    /// Revoking Full access stopped the turn, so nothing may run it again by itself.
    pub(crate) revoked: bool,
    /// Apply now stopped the turn, and the member continues it.
    pub(crate) mode_restart: bool,
    /// The fault of the turn (if any).
    pub(crate) error: Option<&'a str>,
    /// The agent also requested permission pending approval.
    pub(crate) has_pending_permission: bool,
    /// In turn, the agent called `hub_task_update` for this very thing.
    pub(crate) mcp_updated_this_task: bool,
    pub(crate) woken_by_user: bool,
    /// The turn was woken to report the outcome of the task.
    pub(crate) reminded: bool,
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
    /// The hub cannot infer an outcome: the task waits for the user's next message.
    AwaitUser { note: &'static str },
    /// The answer starts with `ASK`: the `running` and wait for the other (see `ask_waiting_on`).
    Ask { note: Option<String> },
    /// The answer starts with `BLOCKED`: the `blocked`.
    Blocked { note: Option<String> },
    /// The normal answer is `done`.
    Done { note: Option<String> },
}

/// Note of a task whose turn ended because Full access was revoked.
const REVOKED_NOTE: &str = "Full access was revoked. Check for partial changes, then send the assignee a message to continue.";

/// Note of a task whose assignee was asked for its outcome and gave none.
const UNREPORTED_NOTE: &str =
    "The assignee did not report an outcome. Send it a message to continue, or mark the task done.";
/// Start of the message that asks an assignee for the outcome of its task.
const REPORT_REMINDER_PREFIX: &str = "Report task #";

fn states_outcome(reply: Option<&str>) -> bool {
    reply.is_some_and(|reply| {
        // "DONE." only states an outcome: a reply without a keyword already means done.
        ["DONE", "DONE.", "ASK", "BLOCKED"]
            .iter()
            .any(|keyword| starts_with_keyword(reply, keyword))
    })
}

/// Only turns without a user chat wake may infer an outcome from the reply.
pub(crate) fn decide_task_turn(input: &TaskTurnInput) -> TaskTurnDecision {
    if input.revoked {
        return if input.mcp_updated_this_task {
            TaskTurnDecision::KeepTaskState
        } else {
            TaskTurnDecision::AwaitUser { note: REVOKED_NOTE }
        };
    }
    if input.stopped {
        // The continue notice wakes the agent, so the state it reported can stay.
        return if input.mode_restart && input.mcp_updated_this_task {
            TaskTurnDecision::KeepTaskState
        } else {
            TaskTurnDecision::Requeue
        };
    }
    if let Some(err) = input.error {
        return TaskTurnDecision::Fail {
            note: short_summary(err).unwrap_or_else(|| "Agent turn failed".into()),
        };
    }
    if input.has_pending_permission {
        return TaskTurnDecision::KeepRunningPendingPermission;
    }
    if input.mcp_updated_this_task {
        return TaskTurnDecision::KeepTaskState;
    }
    // A turn that was asked for the outcome has to state it.
    if input.reminded && (input.woken_by_user || !states_outcome(input.reply)) {
        return TaskTurnDecision::AwaitUser {
            note: UNREPORTED_NOTE,
        };
    }
    if input.woken_by_user {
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
        let conn = self.conn();
        let mut turn = turn.clone();
        if let Some(job) = Hub::agent_job_from_db(&conn, member_id)? {
            turn.access = crate::agents::label_turn_access(&conn, &job, &turn)?;
        }
        self.register_turn(&conn, member_id, &turn)
    }

    // Call while holding the connection so admission cannot replace the matched turn.
    pub(super) fn cancel_task_turn(&self, member: i64, task: i64) {
        if self.exec_task(member) == Some(task)
            && let Some(token) = crate::lock_or_recover(&self.agent_runs, "agent_runs").get(&member)
        {
            token.cancel();
        }
    }

    /// Someone else decided the task after the assignee reported on it, so its own report no longer
    /// counts when its turn ends. Call it under the connection lock.
    pub(super) fn forget_own_update(&self, member: i64, task: i64) {
        if let Some(updated) =
            crate::lock_or_recover(&self.task_updated_in_turn, "task_updated_in_turn")
                .get_mut(&member)
        {
            updated.remove(&task);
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
        crate::lock_or_recover(&self.active_turns, "active_turns").insert(member_id, active);
        crate::lock_or_recover(&self.task_updated_in_turn, "task_updated_in_turn")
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
}

/// How a turn left its task, for the retry count of the scheduler.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TaskTurnOutcome {
    /// The turn had no task, or the task moved on.
    Settled,
    /// The task failed. `stop_reported` means the room was told that the attempts are used up.
    Failed { stop_reported: bool },
}

struct Settled {
    woken: Vec<i64>,
    outcome: TaskTurnOutcome,
}

struct TurnSettlement<'a> {
    room_id: i64,
    member_id: i64,
    member_label: &'a str,
    task_id: i64,
    label_name: &'a str,
    title: &'a str,
    from: TaskStatus,
    updated_this_task: bool,
    prior_waiting_on: Option<&'a str>,
    reply: Option<&'a str>,
    result_msg_id: Option<i64>,
    failure_reason: Option<WaitReason>,
    write_requested: bool,
    mode_restart: bool,
}

fn apply_turn_decision(
    tx: &Connection,
    ctx: &TurnSettlement<'_>,
    decision: &TaskTurnDecision,
    settled: &mut Settled,
) -> Result<()> {
    let woken = &mut settled.woken;
    let apply = |event| status::apply(tx, Target::Known(ctx.task_id, ctx.from), Actor::Turn, event);
    match decision {
        TaskTurnDecision::Requeue => {
            apply(Event::Requeue)?;
            woken.extend(wake_requeued_task(tx, ctx)?);
        }
        TaskTurnDecision::Fail { note } => {
            if matches!(ctx.failure_reason, Some(WaitReason::Quota)) {
                apply(Event::WaitForQuota)?;
                super::quota::record_task_failure(tx, ctx.task_id, ctx.member_id)?;
            } else {
                apply(Event::Fail(note, ctx.failure_reason))?;
                let retry = retry::after_failure(
                    tx,
                    &FailedTask {
                        room: ctx.room_id,
                        member: ctx.member_id,
                        member_label: ctx.member_label,
                        task: ctx.task_id,
                        title: ctx.title,
                        note,
                    },
                )?;
                woken.extend(retry.woken);
                settled.outcome = TaskTurnOutcome::Failed {
                    stop_reported: retry.stopped,
                };
            }
        }
        TaskTurnDecision::KeepRunningPendingPermission => {
            apply(Event::PendingPermission)?;
        }
        TaskTurnDecision::KeepTaskState => {
            if !ctx.updated_this_task {
                if let Some(wait) = ctx.prior_waiting_on {
                    tx.execute(
                        "UPDATE tasks SET waiting_on = ?2 WHERE id = ?1",
                        params![ctx.task_id, wait],
                    )?;
                }
                let stage = if ctx.prior_waiting_on == Some(WaitingOn::User.as_str()) {
                    Stage::Clarify
                } else {
                    Stage::Wait(None)
                };
                stage_history::record(tx, ctx.task_id, stage);
                // A write request runs the task again, so it needs no reminder to report.
                if ctx.prior_waiting_on.is_none() && !ctx.write_requested {
                    woken.extend(remind_to_report(tx, ctx)?);
                }
            }
        }
        TaskTurnDecision::AwaitUser { note } => {
            apply(Event::Wait(WaitingOn::User, Some(note)))?;
            insert_message(
                tx,
                ctx.room_id,
                None,
                MessageKind::Event,
                &format!("Task #{} waits for you. {note}", ctx.task_id),
                None,
                Some(ctx.task_id),
            )?;
        }
        TaskTurnDecision::Ask { note } => {
            // `reply` I'm sure there's a decision to be made. `Ask`.
            let mentions = text::mentions(ctx.reply.unwrap_or_default());
            let mentions_other_provider = room_members(tx, ctx.room_id)?
                .into_iter()
                .any(|rm| rm.id != ctx.member_id && mentioned(&mentions, &rm));
            apply(Event::Wait(
                ask_waiting_on(mentions_other_provider),
                note.as_deref(),
            ))?;
        }
        TaskTurnDecision::Blocked { note } => {
            apply(Event::Block(note.as_deref()))?;
        }
        TaskTurnDecision::Done { note } => {
            if let Some(members) = workflow::remind_for_evidence(
                tx,
                ctx.room_id,
                ctx.member_id,
                ctx.task_id,
                ctx.from,
            )? {
                woken.extend(members);
                return Ok(());
            }
            apply(Event::Complete {
                note: note.as_deref(),
                result: ctx.result_msg_id,
            })?;
        }
    }
    Ok(())
}

/// Wake the assignee of a requeued task, unless an assignment already waits for it.
fn wake_requeued_task(tx: &Connection, ctx: &TurnSettlement<'_>) -> Result<Vec<i64>> {
    let has_wake: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM temp.pending_assignments WHERE task_id = ?1)",
        [ctx.task_id],
        |r| r.get(0),
    )?;
    if has_wake {
        return Ok(Vec::new());
    }
    let mut body = format!(
        "Resuming task #{} for @{} ({}): {}",
        ctx.task_id, ctx.member_label, ctx.label_name, ctx.title
    );
    if ctx.mode_restart {
        body.push_str("\n\n");
        body.push_str(CHECK_LAST_ACTION);
    }
    let msg_id = insert_message(
        tx,
        ctx.room_id,
        None,
        MessageKind::Event,
        &body,
        None,
        Some(ctx.task_id),
    )?;
    deliver_assignment(tx, ctx.room_id, msg_id, ctx.member_id)
}

/// A chat turn leaves the task as it is. Ask once for its outcome, or nothing wakes the assignee
/// for it again.
fn remind_to_report(tx: &Connection, ctx: &TurnSettlement<'_>) -> Result<Vec<i64>> {
    let stalled: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks
                       WHERE id = ?1 AND status = 'running' AND waiting_on IS NULL)",
        [ctx.task_id],
        |r| r.get(0),
    )?;
    if !stalled || retry::has_unread_wake(tx, ctx.task_id, ctx.member_id)? {
        return Ok(Vec::new());
    }
    let body = format!(
        "{REPORT_REMINDER_PREFIX}{} for @{}: {}. The last turn answered a chat message and left the task open. Call hub_task_update with done, waiting, or blocked, or start the reply with DONE, ASK, or BLOCKED.",
        ctx.task_id, ctx.member_label, ctx.title
    );
    let message = insert_message(
        tx,
        ctx.room_id,
        None,
        MessageKind::Event,
        &body,
        None,
        Some(ctx.task_id),
    )?;
    deliver_assignment(tx, ctx.room_id, message, ctx.member_id)
}

/// Whether the turn was woken to report the outcome of the task.
fn asked_to_report(tx: &Connection, wakes: &[i64], task: i64) -> Result<bool> {
    for message in wakes {
        let reminder: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages
                           WHERE id = ?1 AND task_id = ?2 AND member_id IS NULL
                             AND kind = 'event' AND instr(body, ?3) = 1)",
            params![message, task, REPORT_REMINDER_PREFIX],
            |r| r.get(0),
        )?;
        if reminder {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The turn of `answerer` took these messages and is over. A task whose assignee asked a question
/// in one of them, and that nobody else can still answer, waits for the user instead.
pub(super) fn escalate_unanswered(
    conn: &Connection,
    room_id: i64,
    answerer: i64,
    messages: &[i64],
) -> Result<()> {
    for message in messages {
        let question: Option<(i64, String, String)> = conn
            .query_row(
                "SELECT t.id, m.label, asker.label
                 FROM messages q
                 JOIN tasks t ON t.id = q.task_id
                     AND q.member_id IN (t.member_id, t.handed_off_from)
                 JOIN members asker ON asker.id = t.member_id
                 JOIN members m ON m.id = ?2
                 WHERE q.id = ?1 AND t.member_id <> ?2
                   AND t.status = 'running' AND t.waiting_on = 'provider'
                   AND NOT EXISTS(SELECT 1 FROM harness_completions c WHERE c.task_id = t.id)
                   AND NOT EXISTS(
                       SELECT 1 FROM inbox i JOIN messages a ON a.id = i.message_id
                       WHERE i.member_id = t.member_id AND i.wake = 1 AND i.delivered_at IS NULL
                         AND (a.member_id IS NOT NULL OR a.task_id = t.id))
                   AND NOT EXISTS(
                       SELECT 1 FROM inbox i JOIN messages other ON other.id = i.message_id
                       JOIN members r ON r.id = i.member_id
                       WHERE other.task_id = t.id
                         AND other.member_id IN (t.member_id, t.handed_off_from)
                         AND i.member_id <> t.member_id AND i.wake = 1 AND r.status <> 'removed'
                         AND (i.delivered_at IS NULL OR (r.status = 'working' AND r.id <> ?2)))",
                params![message, answerer],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((task, answerer_label, asker_label)) = question else {
            continue;
        };
        let note = format!(
            "@{answerer_label} did not answer the question of @{asker_label}. Send @{asker_label} a message to continue."
        );
        status::apply(
            conn,
            Target::Known(task, TaskStatus::Running),
            Actor::Turn,
            Event::Wait(WaitingOn::User, Some(&note)),
        )?;
        insert_message(
            conn,
            room_id,
            None,
            MessageKind::Event,
            &format!("Task #{task} waits for you. {note}"),
            None,
            Some(task),
        )?;
    }
    Ok(())
}

fn finalize_pending_results(
    tx: &Connection,
    member_id: i64,
    stopped: bool,
    error: Option<&str>,
    reply: Option<&str>,
    result_msg_id: Option<i64>,
) -> Result<()> {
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
        harness::save_pending_completion_reply(tx, member_id, msg_id)?;
    }
    // The last posted response (or no turn): release the dependent, assign at the bottom.
    tx.execute(
        "DELETE FROM temp.pending_results WHERE member_id = ?1",
        [member_id],
    )?;
    Ok(())
}

fn load_turn_task(
    tx: &Connection,
    turn_task_id: i64,
    member_id: i64,
) -> Result<Option<(i64, String, String, TaskStatus)>> {
    Ok(tx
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
        .optional()?)
}

/// A finished turn of a member still in the room, as `settle_task_turn` judges it.
struct EndedTurn<'a> {
    room_id: i64,
    member_id: i64,
    member_label: &'a str,
    turn: &'a TurnStart,
    /// The turn was cancelled, or the user restarted or resumed the agent after it started.
    stopped: bool,
    /// Revoking Full access stopped it, so nothing may run it again by itself.
    revoked: bool,
    /// Apply now stopped it, so the member continues it.
    mode_restart: bool,
    error: Option<&'a str>,
    reply: Option<&'a str>,
    result_msg_id: Option<i64>,
    claude_denied: bool,
    /// The tasks the member updated itself during the turn.
    updated_tasks: &'a HashSet<i64>,
    prior_waiting_on: Option<&'a str>,
    /// The turn asked for write access, so its user requests run again.
    write_requested: bool,
}

/// Whether a notice has to wake the member to continue a turn that Apply now stopped. A requeued
/// task wakes it by itself, and a task that someone else closed or moved does not continue.
fn needs_continue_notice(tx: &Connection, ended: &EndedTurn<'_>) -> Result<bool> {
    if !ended.mode_restart {
        return Ok(false);
    }
    let Some(task) = ended.turn.exec_task_id else {
        return Ok(true);
    };
    Ok(ended.updated_tasks.contains(&task) && load_turn_task(tx, task, ended.member_id)?.is_some())
}

/// Moves the task that the turn executed, if it still can move, to its next state.
fn settle_exec_task(tx: &Connection, ended: &EndedTurn<'_>, settled: &mut Settled) -> Result<()> {
    let Some(turn_task_id) = ended.turn.exec_task_id else {
        return Ok(());
    };
    let Some((task_id, label_name, title, current)) =
        load_turn_task(tx, turn_task_id, ended.member_id)?
    else {
        return Ok(());
    };
    let Some(from) = current.turn_source() else {
        return Ok(());
    };
    // The right to question is only necessary if the decision has not been determined by the stop/error.
    let has_pending_permission =
        !ended.stopped && ended.error.is_none() && has_pending_for_task(tx, task_id)?;
    let updated_this_task = ended.updated_tasks.contains(&task_id);
    let decision = decide_task_turn(&TaskTurnInput {
        stopped: ended.stopped,
        revoked: ended.revoked,
        mode_restart: ended.mode_restart,
        error: ended.error,
        has_pending_permission,
        mcp_updated_this_task: updated_this_task,
        woken_by_user: ended.turn.woken_by_user,
        // A turn that hands its request to a write turn has no outcome to state yet.
        reminded: !ended.write_requested && asked_to_report(tx, &ended.turn.wakes, task_id)?,
        claude_denied: ended.claude_denied,
        reply: ended.reply,
    });
    let ctx = TurnSettlement {
        room_id: ended.room_id,
        member_id: ended.member_id,
        member_label: ended.member_label,
        task_id,
        label_name: &label_name,
        title: &title,
        from,
        updated_this_task,
        prior_waiting_on: ended.prior_waiting_on,
        reply: ended.reply,
        result_msg_id: ended.result_msg_id,
        failure_reason: ended.error.and_then(WaitReason::from_failure),
        write_requested: ended.write_requested,
        mode_restart: ended.mode_restart,
    };
    apply_turn_decision(tx, &ctx, &decision, settled)?;
    // Only a turn that asked may replace the kept question: a side chat turn restores the wait too.
    if let Some(message_id) = ended.result_msg_id
        && (updated_this_task || matches!(decision, TaskTurnDecision::Ask { .. }))
    {
        question::remember(tx, ended.room_id, ended.member_id, task_id, message_id)?;
    }
    if !matches!(decision, TaskTurnDecision::Fail { .. }) {
        retry::clear(tx, task_id)?;
    }
    Ok(())
}

/// Follows up on the reviews that the turn did not submit, and returns whom to wake.
fn follow_up_unfinished_reviews(tx: &Connection, ended: &EndedTurn<'_>) -> Result<Vec<i64>> {
    // A reviewer that waits for a permission decision has not finished its review.
    if awaits_decision(tx, ended.member_id)? {
        return Ok(Vec::new());
    }
    // A stop by the user or a provider limit is not the reviewer's omission.
    let excused = ended.stopped
        || matches!(
            ended.error.and_then(WaitReason::from_failure),
            Some(WaitReason::Quota)
        );
    workflow::follow_up_reviews(tx, ended.room_id, ended.member_id, excused)
}

impl Hub {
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
    ) -> Result<TaskTurnOutcome> {
        let (reply, result_msg_id) = match reply {
            Some((body, id)) => (Some(body), id),
            None => (None, None),
        };

        let mut settled = Settled {
            woken: Vec::new(),
            outcome: TaskTurnOutcome::Settled,
        };
        {
            // Hold resumed_at before conn, as in finish_turn_since, so a stale
            // failure cannot restore quota after a manual recovery clears it.
            let resumed = crate::lock_or_recover(&self.resumed_at, "resumed_at");
            let reopened = resumed.get(&member_id).is_some_and(|t| *t >= started);
            let stopped = cancelled || reopened;
            // A Full access turn cancelled without a Restart or Resume has lost its grant.
            let revoked = cancelled
                && !reopened
                && turn.permission_mode == Some(RoomPermissionMode::FullAccess);
            let conn = self.conn();
            // Under `conn`, so a Restart either clears `mode_restart` before this or finds the
            // continue notice in the inbox.
            let active =
                crate::lock_or_recover(&self.active_turns, "active_turns").remove(&member_id);
            let claude_denied = active.as_ref().is_some_and(|turn| turn.claude_denied);
            let write_requested = active.as_ref().is_some_and(|turn| turn.write_requested);
            let mode_restart = active.as_ref().is_some_and(|turn| turn.mode_restart);
            // Take the marker while holding `conn` (conn -> marker); take it even when leaving early below.
            let updated_tasks =
                crate::lock_or_recover(&self.task_updated_in_turn, "task_updated_in_turn")
                    .remove(&member_id)
                    .unwrap_or_default();
            let member_meta: Option<(i64, String, MemberStatus)> = conn
                .query_row(
                    "SELECT room_id, label, status FROM members WHERE id = ?1",
                    [member_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            let Some((room_id, member_label, member_status)) = member_meta else {
                return Ok(settled.outcome);
            };

            let tx = conn.unchecked_transaction()?;
            if !stopped
                && member_status != MemberStatus::Removed
                && let Some(error) = error
            {
                super::quota::record_failure(&tx, room_id, member_id, error)?;
            }
            finalize_pending_results(&tx, member_id, stopped, error, reply, result_msg_id)?;
            if member_status != MemberStatus::Removed {
                let ended = EndedTurn {
                    room_id,
                    member_id,
                    member_label: &member_label,
                    turn,
                    stopped,
                    revoked,
                    mode_restart,
                    error,
                    reply,
                    result_msg_id,
                    claude_denied,
                    updated_tasks: &updated_tasks,
                    prior_waiting_on: active.as_ref().and_then(|t| t.prior_waiting_on.as_deref()),
                    write_requested,
                };
                if needs_continue_notice(&tx, &ended)? {
                    let woken = post_continue_notice(&tx, room_id, member_id, &member_label)?;
                    settled.woken.extend(woken);
                }
                settle_exec_task(&tx, &ended, &mut settled)?;
                settled
                    .woken
                    .extend(follow_up_unfinished_reviews(&tx, &ended)?);
            }

            escalate_unanswered(&tx, room_id, member_id, &turn.wakes)?;

            let dispatch_woken = dispatch_and_report_for(&tx, room_id, Some(member_id))?;
            for id in dispatch_woken {
                if !settled.woken.contains(&id) {
                    settled.woken.push(id);
                }
            }
            tx.commit()?;
        }
        self.wake(&settled.woken);
        Ok(settled.outcome)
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
                    insert_message(&tx, rid, None, MessageKind::Event, &body, None, Some(tid))?;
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
