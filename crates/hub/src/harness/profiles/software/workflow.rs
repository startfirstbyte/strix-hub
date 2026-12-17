use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, params};

use super::verification::{self, Decision};
use crate::{
    harness::context::ReadQueries,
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
        "event",
        &format!("Task #{task}: {notice}"),
        None,
        "labels",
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
                        "Two independent review rounds are complete. User decision required for the remaining findings:\n- {}",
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
