use crate::hub::MessageKind;
use std::collections::HashSet;

use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, params};

use super::{
    gates::NO_REVIEWER,
    verification::{self, Decision},
};
use crate::{
    harness::{context::ReadQueries, reset_gate_state},
    hub::{Hub, insert_message},
    tasks::{
        TaskStatus, deliver_assignment, dispatch_and_report, requeue_after_turn, return_for_changes,
    },
};

const SELF_CHECK_NOTE: &str =
    "Evidence accepted through self-check because no independent reviewer was available.";

fn record_notice(conn: &Connection, task: i64, notice: &str) -> Result<i64> {
    let room = conn.query_row(
        "SELECT p.room_id FROM tasks t JOIN plans p ON p.id = t.plan_id WHERE t.id = ?1",
        [task],
        |row| row.get(0),
    )?;
    insert_message(
        conn,
        room,
        None,
        MessageKind::Event,
        &format!("Task #{task}: {notice}"),
        None,
        Some(task),
    )
}

fn review_gate_has_result(conn: &Connection, task: i64, result: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM task_gate_state
         WHERE task_id = ?1 AND gate_id = 'independent_review' AND result = ?2)",
        params![task, result],
        |row| row.get(0),
    )?)
}

pub(crate) fn record_user_override(conn: &Connection, task: i64) -> Result<Option<&'static str>> {
    if verification::criteria(ReadQueries::new(conn), task)?.is_none() {
        return Ok(None);
    }
    let note = "User marked the task done. Verification was skipped.";
    verification::record_decision(conn, task, Decision::UserOverride)?;
    record_notice(conn, task, note)?;
    Ok(Some(note))
}

pub(crate) fn record_self_check(conn: &Connection, task: i64) -> Result<Option<&'static str>> {
    let queries = ReadQueries::new(conn);
    if !review_gate_has_result(conn, task, "pass")?
        || verification::latest_review(queries, task)?.is_some_and(|review| review.approved())
        || verification::has_reviewer(queries, task)?
    {
        return Ok(None);
    }
    verification::record_decision(conn, task, Decision::SelfCheck)?;
    record_notice(conn, task, SELF_CHECK_NOTE)?;
    Ok(Some(SELF_CHECK_NOTE))
}

pub(crate) fn request_review(conn: &Connection, room: i64, task: i64) -> Result<Vec<i64>> {
    let waiting_on_review = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM tasks WHERE id = ?1 AND status = 'running' AND waiting_on = 'provider')",
        [task], |row| row.get::<_, bool>(0),
    )?;
    if !waiting_on_review || !review_gate_has_result(conn, task, "wait")? {
        return Ok(Vec::new());
    }
    let Some((reviewer, round)) = verification::assign_review(conn, task)? else {
        return Ok(Vec::new());
    };
    let brief = verification::review_brief(conn, task)?;
    let message = record_notice(
        conn,
        task,
        &format!(
            "Independent review round {round} assigned to member #{reviewer}. Check the changes and evidence for missed cases and affected code. Use hub_task_review with task_id {task}, round {round}, and findings. Send an empty findings list to approve.\n\n{brief}"
        ),
    )?;
    deliver_assignment(conn, room, message, reviewer)
}

/// Post once that a task waits for the user because nobody can review it.
pub(crate) fn report_missing_reviewer(conn: &Connection, task: i64) -> Result<()> {
    let notice = format!("Task #{task}: {NO_REVIEWER}");
    let unreported: bool = conn.query_row(
        "SELECT waiting_on = 'user' AND note = ?2 AND ?3 IS NOT (
             SELECT body FROM messages WHERE task_id = ?1 ORDER BY id DESC LIMIT 1)
         FROM tasks WHERE id = ?1",
        params![task, NO_REVIEWER, notice],
        |row| Ok(row.get::<_, Option<bool>>(0)?.unwrap_or(false)),
    )?;
    if unreported {
        record_notice(conn, task, NO_REVIEWER)?;
    }
    Ok(())
}

/// After a turn of a reviewer: remind it once of a review it did not submit, then skip it so the
/// next dispatch finds another reviewer or tells the user. An `excused` turn only repeats the
/// request. Returns the members to wake.
pub(crate) fn follow_up_reviews(
    conn: &Connection,
    room: i64,
    member: i64,
    excused: bool,
) -> Result<Vec<i64>> {
    let mut woken = Vec::new();
    for (task, round, reminded) in verification::unsubmitted_reviews(conn, member)? {
        if reminded && !excused {
            verification::skip_reviewer(conn, task, member)?;
            record_notice(
                conn,
                task,
                &format!(
                    "Member #{member} ended its turns without submitting review round {round}."
                ),
            )?;
            continue;
        }
        if !excused {
            verification::mark_reviewer_reminded(conn, task, round)?;
        }
        let message = record_notice(
            conn,
            task,
            &format!(
                "Independent review round {round} still needs your result. Call hub_task_review with task_id {task}, round {round}, and findings. Send an empty findings list to approve. Another reviewer is assigned if your next turn ends without it."
            ),
        )?;
        woken.extend(deliver_assignment(conn, room, message, member)?);
    }
    Ok(woken)
}

/// Drop the evidence and unfinished reviews of a task whose new assignee has to verify it again.
pub(crate) fn discard_verification(conn: &Connection, task: i64) -> Result<()> {
    verification::clear_submission(conn, task)?;
    verification::reopen_assignment(conn, task)
}

const AWAITS_REVIEW_DECISION: &str = "t.status = 'running' AND t.waiting_on = 'user'
     AND EXISTS (SELECT 1 FROM harness_completions c WHERE c.task_id = t.id)
     AND EXISTS (SELECT 1 FROM task_gate_state g WHERE g.task_id = t.id AND g.result = 'wait'
                   AND g.gate_id IN ('independent_review', 'fix_rounds'))";

/// Tasks of the room whose review is stuck until the user decides.
pub(crate) fn tasks_awaiting_review_decision(conn: &Connection, room: i64) -> Result<HashSet<i64>> {
    Ok(conn
        .prepare(&format!(
            "SELECT t.id FROM tasks t JOIN plans p ON p.id = t.plan_id
             WHERE p.room_id = ?1 AND {AWAITS_REVIEW_DECISION}"
        ))?
        .query_map([room], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn remind_for_evidence(
    conn: &Connection,
    room: i64,
    member: i64,
    task: i64,
    from: TaskStatus,
) -> Result<Option<Vec<i64>>> {
    let Some(reason) = verification::missing_evidence(ReadQueries::new(conn), task)? else {
        return Ok(None);
    };
    if !verification::mark_reminded(conn, task)? {
        return Ok(None);
    }
    requeue_after_turn(conn, task, from)?;
    let message = record_notice(
        conn,
        task,
        &format!(
            "{reason}. Send evidence for every criterion with hub_task_update and state done. The task will be blocked if evidence is still missing at the end of the next turn."
        ),
    )?;
    Ok(Some(deliver_assignment(conn, room, message, member)?))
}

impl Hub {
    /// The user asks for another review of a task that waits for this decision. Open findings of
    /// the last round go back to the assignee first. Otherwise a reviewer is assigned again.
    pub(crate) fn request_another_review(&self, task: i64) -> Result<()> {
        let woken = {
            let conn = self.conn();
            let tx = conn.unchecked_transaction()?;
            let found: Option<(i64, i64)> = tx
                .query_row(
                    &format!(
                        "SELECT p.room_id, t.member_id FROM tasks t JOIN plans p ON p.id = t.plan_id
                         WHERE t.id = ?1 AND {AWAITS_REVIEW_DECISION}"
                    ),
                    [task],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((room, assignee)) = found else {
                bail!("Task #{task} is not waiting for a review decision");
            };
            verification::reopen_assignment(&tx, task)?;
            let review = verification::latest_review(ReadQueries::new(&tx), task)?;
            let woken = if let Some(open) = review.as_ref().and_then(|r| r.final_findings()) {
                verification::allow_extra_round(&tx, task)?;
                verification::clear_submission(&tx, task)?;
                return_for_changes(&tx, task)?;
                let message = record_notice(
                    &tx,
                    task,
                    &format!(
                        "User allowed another review round. Resolve the findings and submit fresh evidence:\n- {}",
                        open.join("\n- ")
                    ),
                )?;
                deliver_assignment(&tx, room, message, assignee)?
            } else {
                if !verification::has_available_reviewer(ReadQueries::new(&tx), task)? {
                    bail!(
                        "No independent reviewer is available yet. Try again after its quota resets, or add another provider"
                    );
                }
                reset_gate_state(&tx, task)?;
                dispatch_and_report(&tx, room)?
            };
            tx.commit()?;
            woken
        };
        self.wake_for_user(&woken);
        Ok(())
    }

    pub(crate) fn review_task(
        &self,
        key: &str,
        task: i64,
        round: i64,
        findings: &[String],
    ) -> Result<String> {
        let member = self.member(key)?;
        let woken = {
            let conn = self.conn();
            let tx = conn.unchecked_transaction()?;
            let assignee: Option<i64> = tx
                .query_row(
                    "SELECT t.member_id FROM tasks t JOIN plans p ON p.id = t.plan_id
                 WHERE t.id = ?1 AND p.room_id = ?2",
                    params![task, member.room_id],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(assignee) = assignee else {
                bail!("Task #{task} is not in this room")
            };
            let review = verification::submit_review(&tx, task, member.id, round, findings)?;
            let woken = if review.approved() {
                dispatch_and_report(&tx, member.room_id)?
            } else if let Some(open) = review.final_findings() {
                record_notice(
                    &tx,
                    task,
                    &format!(
                        "Independent review round {round} left open findings. User decision required:\n- {}",
                        open.join("\n- ")
                    ),
                )?;
                dispatch_and_report(&tx, member.room_id)?
            } else {
                verification::clear_submission(&tx, task)?;
                return_for_changes(&tx, task)?;
                let msg = record_notice(
                    &tx,
                    task,
                    &format!(
                        "Independent review round {round} requested changes. Resolve the findings and submit fresh evidence:\n- {}",
                        findings.join("\n- ")
                    ),
                )?;
                deliver_assignment(&tx, member.room_id, msg, assignee)?
            };
            tx.commit()?;
            woken
        };
        if !woken.is_empty() {
            self.wake(&woken);
        }
        Ok(format!(
            "Recorded independent review round {round} for task #{task}"
        ))
    }
}
