//! Moving the open tasks of a member that left to members still in the room.

use crate::hub::MessageKind;
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};

use super::assignment::{self, Candidate};
use super::dispatch::{cascade_cancel_dependents, open_task_for_member};
use super::retry::{self, MAX_TURN_ATTEMPTS};
use super::status::{self, Actor, Event, Target, TaskStatus};
use super::{WaitingOn, quota};
use crate::{
    harness::{self, profiles::software::workflow},
    hub::{deliver, insert_message},
};

/// An unfinished task of the member that left.
struct Leftover {
    id: i64,
    status: TaskStatus,
    waiting_on: Option<WaitingOn>,
    label_id: i64,
    turn_failures: u32,
    note: Option<String>,
}

/// Where a leftover task goes.
struct Receiver {
    index: usize,
    /// The task keeps its wait, so its new assignee is not woken before the answer.
    keeps_wait: bool,
}

/// Give each open task of `from` to a member still in the room, and cancel them only when the room
/// has no member left. Call it after `from` is marked removed, in the same transaction.
pub(super) fn hand_off_tasks(conn: &Connection, room_id: i64, from: i64) -> Result<()> {
    let tasks = leftovers(conn, room_id, from)?;
    if tasks.is_empty() {
        return Ok(());
    }
    let mut members = assignment::load_candidates(conn, room_id, None)?;
    if members.is_empty() {
        return cancel(conn, room_id, &tasks);
    }
    let from_label: String =
        conn.query_row("SELECT label FROM members WHERE id = ?1", [from], |r| {
            r.get(0)
        })?;
    for task in &tasks {
        let Some(receiver) = choose_receiver(conn, &members, task)? else {
            continue;
        };
        let to = &members[receiver.index];
        if !receiver.keeps_wait {
            release(conn, task)?;
        }
        crate::permissions::expire_task_permissions(conn, task.id, from)?;
        reassign(conn, task.id, from, to.id)?;
        announce(conn, room_id, task, &from_label, to, receiver.keeps_wait)?;
        tracing::info!(target: super::LOG_TARGET, room = room_id, task = task.id,
            previous_member = from, member = to.id, keeps_wait = receiver.keeps_wait,
            "Handed off task of a removed member");
        members[receiver.index].open_tasks += 1;
    }
    Ok(())
}

/// What an assignment says about a task that another member ran before leaving.
pub(super) fn assignment_context(conn: &Connection, task: i64) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT m.label, t.note FROM tasks t JOIN members m ON m.id = t.handed_off_from
             WHERE t.id = ?1",
            [task],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
        )
        .optional()?
        .map(|(previous, note)| {
            let mut context = continue_from(&previous);
            if let Some(note) = note {
                context.push_str("\nLast note on the task: ");
                context.push_str(&note);
            }
            context
        }))
}

pub(super) fn continue_from(previous: &str) -> String {
    format!(
        "\nContinue the unfinished work from @{previous}. Review `git status` and `git diff` in the project before making changes."
    )
}

/// The tasks that can hold a turn come first, so they get the first pick of free members.
fn leftovers(conn: &Connection, room_id: i64, from: i64) -> Result<Vec<Leftover>> {
    Ok(conn
        .prepare(
            "SELECT t.id, t.status, t.waiting_on, t.label_id, t.turn_failures, t.note
             FROM tasks t JOIN plans p ON p.id = t.plan_id
             WHERE p.room_id = ?1 AND t.member_id = ?2 AND t.status NOT IN ('done', 'cancelled')
             ORDER BY t.status NOT IN ('queued', 'running', 'failed'), t.id",
        )?
        .query_map(params![room_id, from], |r| {
            Ok(Leftover {
                id: r.get(0)?,
                status: r.get(1)?,
                waiting_on: r
                    .get::<_, Option<String>>(2)?
                    .as_deref()
                    .and_then(WaitingOn::parse),
                label_id: r.get(3)?,
                turn_failures: r.get(4)?,
                note: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn cancel(conn: &Connection, room_id: i64, tasks: &[Leftover]) -> Result<()> {
    for task in tasks {
        status::apply(conn, Target::Task(task.id), Actor::Hub, Event::Cancel(None))?;
    }
    let ids: Vec<i64> = tasks.iter().map(|task| task.id).collect();
    cascade_cancel_dependents(conn, room_id, &ids)?;
    Ok(())
}

/// A task that waits for an answer keeps its wait on a member with no other open task, because a
/// turn runs one task of its member. A gate or review wait is not an answer, so it does not count.
fn choose_receiver(
    conn: &Connection,
    members: &[Candidate],
    task: &Leftover,
) -> Result<Option<Receiver>> {
    let failures = quota::task_failures(conn, task.id)?;
    let rank = |member: &Candidate| {
        let holds_label = member.labels.contains(&task.label_id);
        let availability = match (member.out_of_quota, holds_label) {
            (false, true) => 0,
            (false, false) => 1,
            (true, true) => 2,
            (true, false) => 3,
        };
        (
            availability,
            failures.contains_key(&member.id),
            member.open_tasks,
            member.is_master,
            member.id,
        )
    };
    let waits_for_answer = task.status == TaskStatus::Running
        && task.waiting_on.is_some()
        && harness::pending_completion(conn, task.id)?.is_none();
    if waits_for_answer {
        let mut free = Vec::new();
        for (index, member) in members.iter().enumerate() {
            if open_task_for_member(conn, member.id)?.is_none() {
                free.push((index, member));
            }
        }
        if let Some((index, _)) = free.into_iter().min_by_key(|(_, member)| rank(member)) {
            return Ok(Some(Receiver {
                index,
                keeps_wait: true,
            }));
        }
    }
    Ok(members
        .iter()
        .enumerate()
        .min_by_key(|(_, member)| rank(member))
        .map(|(index, _)| Receiver {
            index,
            keeps_wait: false,
        }))
}

/// Put the task in a state its new assignee can start from, and drop the old verification.
fn release(conn: &Connection, task: &Leftover) -> Result<()> {
    let target = Target::Known(task.id, task.status);
    match task.status {
        // A stopped task would occupy its new assignee, so it becomes blocked until Retry.
        TaskStatus::Failed if task.turn_failures >= MAX_TURN_ATTEMPTS => {
            status::apply(conn, target, Actor::Hub, Event::SetAside)?;
        }
        TaskStatus::Queued | TaskStatus::Running | TaskStatus::Failed => {
            status::apply(conn, target, Actor::Hub, Event::HandOff)?;
            retry::clear(conn, task.id)?;
        }
        TaskStatus::Todo | TaskStatus::Blocked | TaskStatus::Done | TaskStatus::Cancelled => {}
    }
    workflow::discard_verification(conn, task.id)
}

/// Move the task. It remembers `from` only when a turn ran for it. The move unpins it, so dispatch
/// can still give a `todo` task to a free member.
fn reassign(conn: &Connection, task: i64, from: i64, to: i64) -> Result<()> {
    conn.execute(
        "UPDATE tasks SET member_id = ?3, provider_pinned = 0,
                handed_off_from = CASE WHEN EXISTS(
                    SELECT 1 FROM task_stage_history WHERE task_id = ?1 AND stage = 'run'
                ) THEN ?2 ELSE handed_off_from END
         WHERE id = ?1 AND member_id = ?2",
        params![task, from, to],
    )?;
    Ok(())
}

fn announce(
    conn: &Connection,
    room_id: i64,
    task: &Leftover,
    from_label: &str,
    to: &Candidate,
    keeps_wait: bool,
) -> Result<()> {
    let mut body = format!(
        "Task #{} moved from @{from_label} to @{} because @{from_label} left the room.",
        task.id, to.label
    );
    if keeps_wait {
        body.push_str(match task.waiting_on {
            Some(WaitingOn::Provider) => " It still waits for another agent.",
            Some(WaitingOn::User) | None => " It still waits for you.",
        });
        if let Some(note) = &task.note {
            body.push(' ');
            body.push_str(note);
        }
    }
    let message = insert_message(
        conn,
        room_id,
        None,
        MessageKind::Event,
        &body,
        None,
        Some(task.id),
    )?;
    deliver(conn, room_id, None, message, |_| false)?;
    Ok(())
}
