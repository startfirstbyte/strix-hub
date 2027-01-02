//! Answer runs: one read-only reply to a queued message, outside the member's turns.
//!
//! A run has no member key and no Hub tool. It writes only its reply and, when the reply
//! declares the message answered, the delivery of that one message.
//!
//! Lock order: the connection, then `answer_runs`.

use super::digest::room_decisions;
use super::turns::cap_reply;
use super::*;
use crate::agents::{AnswerJob, Provider, QueueReason, agy_project_starts_programs};
use anyhow::{Context, bail, ensure};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// How many answer runs may be active at once, apart from the turn slots.
const MAX_ANSWER_RUNS: usize = 3;
/// The last line of a reply that says the message needs nothing more.
pub(crate) const ANSWERED_MARKER: &str = "STRIX_ANSWERED";
/// The most recent messages a run sees, within [`CONTEXT_MESSAGE_BUDGET`].
const CONTEXT_MESSAGES: i64 = 40;
const CONTEXT_MESSAGE_TOKENS: usize = 400;
/// The token budgets of the recent messages and the tasks. agy takes its prompt on the command
/// line, so it gets less.
const CONTEXT_BUDGETS: (usize, usize) = (4_000, 1_500);
const AGY_CONTEXT_BUDGETS: (usize, usize) = (2_000, 800);
/// How much of a task title, tool call or approval request a run sees.
const CONTEXT_DETAIL_CHARS: usize = 120;

/// A run on the active list.
pub(crate) struct ActiveRun {
    message_id: i64,
    cancel: CancellationToken,
    pub(super) exited: CancellationToken,
}

/// Why a queued message cannot be sent now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SendNowBlock {
    /// A run already replied to it, so asking again would only repeat the reply.
    Replied,
    /// It waits neither for the writer lock nor for the member's own turn.
    NotWaiting,
    /// agy starts the project's own MCP servers, hooks and plugins whenever it starts, outside
    /// its deny list.
    ProjectStartsPrograms,
    /// A task waits for the user, so the message is that task's answer.
    TaskWaits,
}

/// The one rule of which queued messages offer **Send now**. The queue strip and the route
/// both read it.
pub(crate) fn send_now_block(
    reason: QueueReason,
    app: &str,
    folder: Option<&str>,
    task_waits: bool,
    replied: bool,
) -> Option<SendNowBlock> {
    let waits_for_a_run = match reason {
        QueueReason::Busy | QueueReason::Working => true,
        QueueReason::Quota | QueueReason::Stopped | QueueReason::Retry | QueueReason::Queued => {
            false
        }
    };
    if replied {
        Some(SendNowBlock::Replied)
    } else if !waits_for_a_run {
        Some(SendNowBlock::NotWaiting)
    } else if Provider::from_stored_app(app) == Provider::Antigravity
        && folder.is_none_or(|folder| agy_project_starts_programs(folder.as_ref()))
    {
        Some(SendNowBlock::ProjectStartsPrograms)
    } else if task_waits {
        Some(SendNowBlock::TaskWaits)
    } else {
        None
    }
}

/// Takes a run off the active list when its job is dropped. Only this removes an entry, so
/// a new run of the member cannot be registered before the old process is gone.
pub(crate) struct AnswerSlot {
    hub: Arc<Hub>,
    member_id: i64,
}

impl Drop for AnswerSlot {
    fn drop(&mut self) {
        if let Some(run) =
            crate::lock_or_recover(&self.hub.answer_runs, "answer_runs").remove(&self.member_id)
        {
            run.exited.cancel();
        }
    }
}

impl Hub {
    /// Register an answer run for the queued message `message_id` of `member_id`.
    ///
    /// # Errors
    /// Fails when the message cannot be sent now, or when no run slot is free.
    pub(crate) fn begin_answer_run(
        self: &Arc<Self>,
        member_id: i64,
        message_id: i64,
    ) -> Result<AnswerJob> {
        ensure!(
            !self.memory_low(),
            "Memory is low. Try again when other agents finish"
        );
        let conn = self.conn();
        let member = member_by_id(&conn, member_id)?;
        self.ensure_sendable(&conn, &member, message_id)?;
        let (model, effort, folder): (Option<String>, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT model, effort, folder FROM members WHERE id = ?1",
                [member_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
        let folder = folder.context("The agent has no project folder")?;
        self.ensure_room_scratch(&conn, member.room_id)?;
        let prompt = self.answer_prompt(&conn, &member, message_id)?;
        let cancel = CancellationToken::new();
        {
            let mut runs = crate::lock_or_recover(&self.answer_runs, "answer_runs");
            ensure!(
                !runs.contains_key(&member_id),
                "{} is already answering",
                member.label
            );
            ensure!(
                runs.len() < MAX_ANSWER_RUNS,
                "{MAX_ANSWER_RUNS} answers are already running. Try again when one ends"
            );
            let run = ActiveRun {
                exited: CancellationToken::new(),
                message_id,
                cancel: cancel.clone(),
            };
            runs.insert(member_id, run);
        }
        tracing::info!(
            room = member.room_id,
            member = member_id,
            request = message_id,
            "Answer run admitted"
        );
        Ok(AnswerJob {
            member_id,
            room_id: member.room_id,
            message_id,
            label: member.label,
            provider: Provider::from_stored_app(&member.app),
            model,
            effort,
            folder: folder.into(),
            prompt,
            cancel,
            _slot: AnswerSlot {
                hub: self.clone(),
                member_id,
            },
        })
    }

    /// Who is running a turn in the project now. A teammate in this room is described by what
    /// it answers, does and waits for. Another room only says that it runs, and whether it
    /// waits for the user.
    fn append_running_turns(
        &self,
        conn: &Connection,
        member: &Member,
        out: &mut String,
    ) -> Result<()> {
        let members: Vec<(i64, String, i64, String)> = conn
            .prepare(
                "SELECT m.id, m.label, r.id, r.name FROM members m JOIN rooms r ON r.id = m.room_id
                 WHERE (r.id = ?1 OR r.project_id = (SELECT project_id FROM rooms WHERE id = ?1))
                   AND m.status != 'removed'
                 ORDER BY r.id != ?1, m.id",
            )?
            .query_map([member.room_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let turns: HashMap<i64, (Vec<i64>, Option<i64>)> =
            crate::lock_or_recover(&self.active_turns, "active_turns")
                .iter()
                .map(|(id, turn)| (*id, (turn.wakes.clone(), turn.exec_task_id)))
                .collect();
        let mut lines = Vec::new();
        for (id, label, room, room_name) in members {
            let Some((wakes, task)) = turns.get(&id) else {
                continue;
            };
            let you = if id == member.id { " (you)" } else { "" };
            let approval: Option<(String, String)> = conn
                .query_row(
                    "SELECT tool_name, command FROM permission_requests
                     WHERE member_id = ?1 AND status = 'pending' ORDER BY id DESC LIMIT 1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if room != member.room_id {
                let waits = approval.map_or("", |_| ", waiting for the user to approve a request");
                lines.push(format!(
                    "- {label}, another room \"{room_name}\": running a turn{waits}"
                ));
                continue;
            }
            let mut line = format!("- {label}{you}, this room: running a turn");
            if !wakes.is_empty() {
                let ids: Vec<String> = wakes.iter().map(|id| format!("#{id}")).collect();
                line.push_str(&format!("; it started for {}", ids.join(", ")));
            }
            if let Some(task) = task {
                let title: String =
                    conn.query_row("SELECT title FROM tasks WHERE id = ?1", [task], |r| {
                        r.get(0)
                    })?;
                line.push_str(&format!("; task #{task} \"{}\"", detail(&title)));
            }
            if let Some(tool) = self.activity_view(id).and_then(|a| a.current) {
                let what = tool.title.unwrap_or(tool.detail);
                line.push_str(&format!("; using {}: {}", tool.tool, detail(&what)));
            }
            if let Some((tool, mut command)) = approval {
                // The arguments of an MCP call and the text of a skill change stay on their card.
                if crate::permissions::is_hub_data_action(&tool) {
                    command.truncate(command.find('\n').unwrap_or(command.len()));
                }
                line.push_str(&format!(
                    "; waiting for the user to approve {tool}: {}",
                    detail(&command)
                ));
            }
            lines.push(line);
        }
        if lines.is_empty() {
            lines.push("- No agent is running a turn.".into());
        } else if !turns.contains_key(&member.id) {
            lines.push(
                "- You are not running a turn. Your queued work starts when the others finish."
                    .into(),
            );
        }
        out.push_str(&format!("\n## Right now\n{}\n", lines.join("\n")));
        Ok(())
    }

    /// Everything a run knows about the room. Reading it marks nothing as read, and it holds
    /// nothing of the member's key or of a running turn.
    fn answer_prompt(&self, conn: &Connection, member: &Member, message_id: i64) -> Result<String> {
        let (room, goal): (String, String) = conn.query_row(
            "SELECT name, goal FROM rooms WHERE id = ?1",
            [member.room_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let folder = if is_general(conn, member.room_id)? {
            "this room's scratch folder"
        } else {
            "the project folder"
        };
        let mut out = format!(
            "You are {label}, answering one message that the user sent in the Strix room \"{room}\". \
Your main run is busy or waiting for another agent, so change nothing: no file, command, task, \
or message. Answer from what you can read in {folder} and from the context below. \
When asked what you or another agent is doing, answer from \"Right now\": it is all you know of \
the running work. Reply in the user's language.\n\n\
If the message is a pure question that needs no action of any kind, end your reply with a last \
line that is exactly {ANSWERED_MARKER}. If it asks for a file change, a task, a decision, a \
command, something to remember, or any other action, say that it will be done when the current \
work ends, and do not add that line.\n",
            label = member.label
        );
        if !goal.is_empty() {
            out.push_str(&format!("\nGoal: {goal}\n"));
        }
        if let Some(decisions) = room_decisions(conn, member)? {
            out.push('\n');
            out.push_str(&decisions.fresh_section());
        }
        let (message_budget, task_budget) =
            if Provider::from_stored_app(&member.app) == Provider::Antigravity {
                AGY_CONTEXT_BUDGETS
            } else {
                CONTEXT_BUDGETS
            };
        out.push_str(&digest_tasks(conn, member.room_id, task_budget)?);
        self.append_running_turns(conn, member, &mut out)?;
        let folders = work_folders(conn, member.id)?;
        let recent = recent_messages(conn, member.room_id, message_id, &folders, message_budget)?;
        out.push_str(&recent);

        let mut asked = load_messages(conn, member.room_id, message_id - 1, message_id, None, 1)?;
        localize_attachments(&mut asked, &folders);
        let asked = asked.first().context("The message no longer exists")?;
        out.push_str(&format!(
            "\n## Message to answer\n{}\n",
            text::format_message(asked)
        ));
        Ok(out)
    }

    /// Refuse a message that the queue strip would not offer to send.
    fn ensure_sendable(&self, conn: &Connection, member: &Member, message_id: i64) -> Result<()> {
        let code: String = conn.query_row(
            "SELECT code FROM rooms WHERE id = ?1",
            [member.room_id],
            |r| r.get(0),
        )?;
        let queued = self
            .queued_requests_in(conn, &code)?
            .into_iter()
            .find(|q| q.member_id == member.id && q.message_id == message_id)
            .context("This message is no longer queued")?;
        match queued.block {
            None => Ok(()),
            Some(SendNowBlock::Replied) => bail!(
                "{} already replied to this message. It runs when the agent is free",
                member.label
            ),
            Some(SendNowBlock::NotWaiting) => bail!(
                "Send now is available only while {} is busy or waiting for another agent",
                member.label
            ),
            Some(SendNowBlock::ProjectStartsPrograms) => bail!(
                "Send now is not available for {} here: the project's .agents folder starts programs of its own",
                member.label
            ),
            Some(SendNowBlock::TaskWaits) => bail!(
                "A task of {} is waiting for your answer, so this message goes to the task",
                member.label
            ),
        }
    }

    /// Admit a run and hand it to the agent loop, which starts its process.
    ///
    /// # Errors
    /// Fails as [`Hub::begin_answer_run`] does.
    pub(crate) fn queue_answer_run(
        self: &Arc<Self>,
        member_id: i64,
        message_id: i64,
    ) -> Result<()> {
        let job = self.begin_answer_run(member_id, message_id)?;
        crate::lock_or_recover(&self.answer_queue, "answer_queue").push(job);
        self.scheduler_wake.notify_one();
        Ok(())
    }

    /// The admitted runs that have not started yet.
    pub(crate) fn take_answer_jobs(&self) -> Vec<AnswerJob> {
        std::mem::take(&mut *crate::lock_or_recover(
            &self.answer_queue,
            "answer_queue",
        ))
    }

    /// The message each member's active run is answering.
    pub(crate) fn answering(&self) -> HashMap<i64, i64> {
        crate::lock_or_recover(&self.answer_runs, "answer_runs")
            .iter()
            .map(|(member, run)| (*member, run.message_id))
            .collect()
    }

    /// Stop every answer run, when the Hub shuts down.
    pub(crate) fn cancel_answer_runs(&self) {
        for run in crate::lock_or_recover(&self.answer_runs, "answer_runs").values() {
            run.cancel.cancel();
        }
        drop(self.take_answer_jobs());
    }

    /// Post the reply of a run, and deliver its message when the reply declares it answered.
    /// A cancelled run, or one whose member or room is gone, writes nothing.
    pub(crate) fn commit_answer_run(&self, job: &AnswerJob, reply: &str) -> Result<()> {
        let (body, answered) = split_marker(reply);
        if body.is_empty() {
            return self.fail_answer_run(job, "The reply was empty");
        }
        let body = cap_reply(body);
        let conn = self.conn();
        if job.cancel.is_cancelled() || !run_target_remains(&conn, job.member_id)? {
            return Ok(());
        }
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO messages(room_id, member_id, kind, reply_to_id, body, tokens, from_answer_run)
             VALUES (?1, ?2, 'chat', ?3, ?4, ?5, 1)",
            params![
                job.room_id,
                job.member_id,
                job.message_id,
                body,
                text::estimate_tokens(&body) as i64
            ],
        )?;
        let reply_id = tx.last_insert_rowid();
        deliver(&tx, job.room_id, Some(job.member_id), reply_id, |_| false)?;
        let delivered = answered
            && tx.execute(
                "UPDATE inbox SET delivered_at = unixepoch()
                 WHERE member_id = ?1 AND message_id = ?2 AND wake = 1 AND delivered_at IS NULL",
                params![job.member_id, job.message_id],
            )? > 0;
        tx.commit()?;
        tracing::info!(
            room = job.room_id,
            member = job.member_id,
            request = job.message_id,
            delivered,
            "Answer run replied"
        );
        Ok(())
    }

    /// Post that a run produced no reply. It records no retry and no usage limit.
    pub(crate) fn fail_answer_run(&self, job: &AnswerJob, reason: &str) -> Result<()> {
        let conn = self.conn();
        if job.cancel.is_cancelled() || !run_target_remains(&conn, job.member_id)? {
            return Ok(());
        }
        insert_event(
            &conn,
            job.room_id,
            &format!(
                "{} could not answer #{}: {}. The message stays queued.",
                job.label,
                job.message_id,
                reason.trim_end_matches('.')
            ),
        )?;
        tracing::warn!(
            room = job.room_id,
            member = job.member_id,
            request = job.message_id,
            "Answer run failed"
        );
        Ok(())
    }

    /// Stop the member's answer run, if it has one.
    pub(crate) fn cancel_answer_run(&self, member_id: i64) {
        let runs = crate::lock_or_recover(&self.answer_runs, "answer_runs");
        if let Some(run) = runs.get(&member_id) {
            run.cancel.cancel();
        }
    }
}

fn run_target_remains(conn: &Connection, member_id: i64) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM members m JOIN rooms r ON r.id = m.room_id
         WHERE m.id = ?1 AND m.status != 'removed' AND r.status = 'open')",
        [member_id],
        |r| r.get(0),
    )?)
}

/// The reply without the marker line, and whether it had one.
fn split_marker(reply: &str) -> (&str, bool) {
    let reply = reply.trim();
    reply
        .strip_suffix(ANSWERED_MARKER)
        .filter(|body| body.is_empty() || body.ends_with('\n'))
        .map_or((reply, false), |body| (body.trim_end(), true))
}

/// One line, cut to what a run needs to name the thing.
fn detail(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= CONTEXT_DETAIL_CHARS {
        return line;
    }
    let cut: String = line.chars().take(CONTEXT_DETAIL_CHARS).collect();
    cut + "…"
}

/// The newest messages that fit, oldest first, without the one to answer.
fn recent_messages(
    conn: &Connection,
    room_id: i64,
    asked: i64,
    folders: &Option<(PathBuf, PathBuf)>,
    budget: usize,
) -> Result<String> {
    let after: i64 = conn
        .query_row(
            "SELECT id FROM messages WHERE room_id = ?1 ORDER BY id DESC LIMIT 1 OFFSET ?2",
            params![room_id, CONTEXT_MESSAGES],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    let mut messages = load_messages(conn, room_id, after, i64::MAX, None, -1)?;
    localize_attachments(&mut messages, folders);
    let mut used = 0;
    let mut lines = Vec::new();
    for message in messages.iter().rev().filter(|m| m.id != asked) {
        let line = clip_message(
            &text::format_message(message),
            CONTEXT_MESSAGE_TOKENS,
            message.id,
        );
        used += text::estimate_tokens(&line);
        if used > budget {
            break;
        }
        lines.push(line);
    }
    if lines.is_empty() {
        return Ok(String::new());
    }
    lines.reverse();
    Ok(format!("\n## Recent messages\n{}\n", lines.join("\n")))
}

#[cfg(test)]
mod tests;
