//! Why an open task waits, for the task list. It only reads what the Hub already stores, and
//! scheduling does not consult it.

use std::collections::HashMap;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use super::{TaskStatus, WaitingOn, question, retry, short_summary};
use crate::{harness, hub::room_members, permissions::REQUEST_TTL_SECS, text};

/// An unfinished task that another task depends on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct BlockingTask {
    pub(crate) id: i64,
    pub(crate) label: String,
    pub(crate) title: String,
}

/// What the assignee asked the user, in full.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct TaskAsk {
    pub(crate) text: String,
    /// The reply that asked, when the Hub kept which message it was.
    pub(crate) message_id: Option<i64>,
}

/// What holds a task. Times are Unix seconds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum TaskWait {
    Dependencies {
        tasks: Vec<BlockingTask>,
    },
    Approval {
        request_id: i64,
    },
    User {
        question: Option<String>,
        /// Absent when the wait is a gate or review decision, which the task's controls make, and
        /// while the assignee's turn still runs.
        ask: Option<TaskAsk>,
    },
    /// `retry_at` is set when the provider that must answer is out of quota.
    Provider {
        question: Option<String>,
        retry_at: Option<i64>,
    },
    /// The assignee is out of quota. `retry_at` is absent when the provider reported no reset.
    Quota {
        retry_at: Option<i64>,
    },
    /// The last turn failed and the Hub starts another one.
    Retry {
        retry_at: i64,
    },
}

/// The stored fields of a task that decide what it waits for.
pub(super) struct Subject<'a> {
    pub(super) id: i64,
    pub(super) member_id: i64,
    pub(super) status: TaskStatus,
    pub(super) waiting_on: Option<&'a str>,
    pub(super) note: Option<&'a str>,
}

/// The state the task list shows, and what holds the task.
pub(super) struct Shown {
    pub(super) state: &'static str,
    /// The labels or the provider the task waits for.
    pub(super) waiting_for: Option<String>,
    pub(super) wait: Option<TaskWait>,
}

impl Shown {
    fn new(state: &'static str, wait: Option<TaskWait>) -> Self {
        Self {
            state,
            waiting_for: None,
            wait,
        }
    }
}

/// What the tasks of one room are checked against.
pub(super) struct Blockers {
    dependencies: HashMap<i64, Vec<BlockingTask>>,
    /// The oldest pending permission request of each task.
    approvals: HashMap<i64, i64>,
    /// When the next automatic attempt of each member is due.
    retries: HashMap<i64, i64>,
}

impl Blockers {
    pub(super) fn load(
        conn: &Connection,
        room_id: i64,
        retries: HashMap<i64, i64>,
    ) -> Result<Self> {
        Ok(Self {
            dependencies: unfinished_dependencies(conn, room_id)?,
            approvals: pending_approvals(conn, room_id)?,
            retries,
        })
    }

    pub(super) fn show(&self, conn: &Connection, room_id: i64, task: &Subject) -> Result<Shown> {
        let status = task.status.as_str();
        Ok(match task.status {
            TaskStatus::Todo => match self.dependencies.get(&task.id) {
                Some(tasks) => waiting_for_dependencies(tasks),
                None => Shown::new(status, self.queue_wait(conn, task)?),
            },
            TaskStatus::Queued => Shown::new(status, self.queue_wait(conn, task)?),
            TaskStatus::Running => self.show_running(conn, room_id, task)?,
            TaskStatus::Failed => Shown::new(status, self.retry_wait(conn, task)?),
            TaskStatus::Done | TaskStatus::Blocked | TaskStatus::Cancelled => {
                Shown::new(status, None)
            }
        })
    }

    fn show_running(&self, conn: &Connection, room_id: i64, task: &Subject) -> Result<Shown> {
        if let Some(&request_id) = self.approvals.get(&task.id) {
            let wait = TaskWait::Approval { request_id };
            return Ok(Shown::new("needs_user", Some(wait)));
        }
        Ok(match task.waiting_on.and_then(WaitingOn::parse) {
            Some(WaitingOn::User) => {
                let wait = TaskWait::User {
                    question: summary(conn, task)?,
                    ask: full_ask(conn, room_id, task)?,
                };
                Shown::new("needs_user", Some(wait))
            }
            Some(WaitingOn::Provider) => waiting_for_provider(conn, room_id, task)?,
            None => Shown::new(task.status.as_str(), None),
        })
    }

    /// Why a task that is ready to run has not started, when the cause has a retry or needs one.
    fn queue_wait(&self, conn: &Connection, task: &Subject) -> Result<Option<TaskWait>> {
        // A quota without a reported reset is only known from the dispatcher's last observation.
        let (retry_at, observed): (Option<i64>, bool) = conn.query_row(
            "SELECT CASE WHEN m.quota_until > unixepoch() THEN m.quota_until END,
                    COALESCE((SELECT stage = 'wait' AND reason = 'quota' FROM task_stage_history
                              WHERE task_id = ?1 ORDER BY id DESC LIMIT 1), 0)
             FROM members m WHERE m.id = ?2",
            params![task.id, task.member_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if retry_at.is_some() || observed {
            return Ok(Some(TaskWait::Quota { retry_at }));
        }
        self.retry_wait(conn, task)
    }

    fn retry_wait(&self, conn: &Connection, task: &Subject) -> Result<Option<TaskWait>> {
        let Some(&retry_at) = self.retries.get(&task.member_id) else {
            return Ok(None);
        };
        // The member's pause holds this task only if a message of the task still has to wake it.
        let holds = retry::has_unread_wake(conn, task.id, task.member_id)?;
        Ok(holds.then_some(TaskWait::Retry { retry_at }))
    }
}

fn unfinished_dependencies(
    conn: &Connection,
    room_id: i64,
) -> Result<HashMap<i64, Vec<BlockingTask>>> {
    let mut statement = conn.prepare(
        "SELECT d.task_id, dep.id, l.name, dep.title
         FROM task_deps d
         JOIN tasks t ON t.id = d.task_id
         JOIN plans p ON p.id = t.plan_id
         JOIN tasks dep ON dep.id = d.depends_on
         JOIN labels l ON l.id = dep.label_id
         WHERE p.room_id = ?1
           AND (dep.status != 'done' OR dep.id IN (SELECT task_id FROM temp.pending_results))
         ORDER BY dep.id ASC",
    )?;
    let rows = statement.query_map([room_id], |r| {
        let blocking = BlockingTask {
            id: r.get(1)?,
            label: r.get(2)?,
            title: r.get(3)?,
        };
        Ok((r.get::<_, i64>(0)?, blocking))
    })?;
    let mut dependencies: HashMap<i64, Vec<BlockingTask>> = HashMap::new();
    for row in rows {
        let (task, blocking) = row?;
        dependencies.entry(task).or_default().push(blocking);
    }
    Ok(dependencies)
}

fn pending_approvals(conn: &Connection, room_id: i64) -> Result<HashMap<i64, i64>> {
    Ok(conn
        .prepare(
            "SELECT task_id, min(id) FROM permission_requests
             WHERE room_id = ?1 AND task_id IS NOT NULL AND status = 'pending'
               AND created_at >= unixepoch() - ?2
             GROUP BY task_id",
        )?
        .query_map(params![room_id, REQUEST_TTL_SECS], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<Result<_, _>>()?)
}

fn waiting_for_dependencies(tasks: &[BlockingTask]) -> Shown {
    let labels: Vec<&str> = tasks.iter().map(|task| task.label.as_str()).collect();
    Shown {
        state: "waiting_dep",
        waiting_for: Some(labels.join(", ")),
        wait: Some(TaskWait::Dependencies {
            tasks: tasks.to_vec(),
        }),
    }
}

fn waiting_for_provider(conn: &Connection, room_id: i64, task: &Subject) -> Result<Shown> {
    let target = target_provider(conn, room_id, task)?;
    let retry_at = match &target {
        Some((member, _)) => conn.query_row(
            "SELECT CASE WHEN quota_until > unixepoch() THEN quota_until END
             FROM members WHERE id = ?1",
            [member],
            |r| r.get(0),
        )?,
        None => None,
    };
    Ok(Shown {
        state: "waiting_provider",
        waiting_for: target.map(|(_, label)| label),
        wait: Some(TaskWait::Provider {
            question: summary(conn, task)?,
            retry_at,
        }),
    })
}

/// The member the assignee asked: the first one named in the note, else in its last message.
fn target_provider(
    conn: &Connection,
    room_id: i64,
    task: &Subject,
) -> Result<Option<(i64, String)>> {
    let members = room_members(conn, room_id)?;
    let named_in = |body: &str| {
        text::mentions(body).iter().find_map(|name| {
            members
                .iter()
                .find(|m| m.id != task.member_id && text::same_name(name, &m.label))
                .map(|m| (m.id, m.label.clone()))
        })
    };
    if let Some(found) = task.note.and_then(named_in) {
        return Ok(Some(found));
    }
    Ok(last_message(conn, task)?.as_deref().and_then(named_in))
}

/// What the assignee asked, shortened: the note of the wait, else its last message on the task.
fn summary(conn: &Connection, task: &Subject) -> Result<Option<String>> {
    if let Some(question) = task.note.and_then(short_summary) {
        return Ok(Some(question));
    }
    Ok(last_message(conn, task)?.as_deref().and_then(short_summary))
}

/// The question in full: the reply that asked, else the note, else the last message on the task.
fn full_ask(conn: &Connection, room_id: i64, task: &Subject) -> Result<Option<TaskAsk>> {
    if harness::pending_completion(conn, task.id)?.is_some() || replying(conn, task.member_id)? {
        return Ok(None);
    }
    let asked = question::reply(conn, room_id, task.member_id, task.id, task.note)?;
    if let Some((id, text)) = asked {
        return Ok(Some(TaskAsk {
            text,
            message_id: Some(id),
        }));
    }
    let text = match task.note.filter(|note| !note.trim().is_empty()) {
        Some(note) => Some(note.to_owned()),
        None => last_message(conn, task)?,
    };
    Ok(text.map(|text| TaskAsk {
        text,
        message_id: None,
    }))
}

/// Whether a turn that the Hub started for the member still runs. Its reply is not posted yet, so
/// the question is not complete and an answer could be asked for twice.
fn replying(conn: &Connection, member_id: i64) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT launched_by_hub = 1 AND status = 'working' FROM members WHERE id = ?1",
        [member_id],
        |r| r.get(0),
    )?)
}

fn last_message(conn: &Connection, task: &Subject) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT body FROM messages WHERE task_id = ?1 AND member_id = ?2
             ORDER BY id DESC LIMIT 1",
            params![task.id, task.member_id],
            |r| r.get(0),
        )
        .optional()?)
}
