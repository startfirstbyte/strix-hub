//! Observations of task progress. Scheduling only consults task and member state.

use rusqlite::{Connection, params};

use crate::hub::Hub;

#[derive(Clone, Copy, Debug)]
pub(crate) enum WaitReason {
    Dependency,
    ProviderBusy,
    WriterLock,
    Quota,
    Memory,
    MessageBatch,
}

impl WaitReason {
    fn as_str(self) -> &'static str {
        match self {
            Self::Dependency => "dependency",
            Self::ProviderBusy => "provider_busy",
            Self::WriterLock => "writer_lock",
            Self::Quota => "quota",
            Self::Memory => "memory",
            Self::MessageBatch => "message_batch",
        }
    }

    /// Whether the failure is a usage limit of the account, not a short rate limit.
    pub(super) fn is_usage_limit(error: &str) -> bool {
        let without_rate_limit = error
            .to_ascii_lowercase()
            .replace("rate limit exceeded", "")
            .replace("rate_limit_exceeded", "");
        Self::from_failure(&without_rate_limit).is_some()
    }

    pub(super) fn from_failure(error: &str) -> Option<Self> {
        let error = error.trim().to_ascii_lowercase();
        (error == "quota"
            || [
                "quota exceeded",
                "quota reached",
                "usage limit",
                "usage_limit_reached",
                "rate limit exceeded",
                "rate_limit_exceeded",
                "hit your limit",
                "out of usage credits",
            ]
            .iter()
            .any(|pattern| error.contains(pattern))
            // Claude can name the limit window, for example "your 5-hour limit".
            || error.split("hit your ").skip(1).any(|suffix| {
                suffix
                    .split_whitespace()
                    .nth(1)
                    .is_some_and(|word| {
                        word.trim_end_matches(|ch: char| ch.is_ascii_punctuation()) == "limit"
                    })
            }))
        .then_some(Self::Quota)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Stage {
    Clarify,
    Plan,
    Wait(Option<WaitReason>),
    Run,
}

pub(super) fn record(conn: &Connection, task_id: i64, stage: Stage) {
    let (stage, reason) = match stage {
        Stage::Clarify => ("clarify", None),
        Stage::Plan => ("plan", None),
        Stage::Wait(reason) => ("wait", reason.map(WaitReason::as_str)),
        Stage::Run => ("run", None),
    };
    // Compare and append in a single statement, including when the reason is NULL.
    let inserted = conn.execute(
        "INSERT INTO task_stage_history(task_id, stage, reason)
         SELECT ?1, ?2, ?3
         WHERE NOT EXISTS (
             SELECT 1 FROM (
                 SELECT stage, reason FROM task_stage_history
                 WHERE task_id = ?1 ORDER BY id DESC LIMIT 1
             ) WHERE stage = ?2 AND reason IS ?3
         )",
        params![task_id, stage, reason],
    );
    match inserted {
        Ok(0) => {}
        Ok(_) => tracing::debug!(task = task_id, stage, reason, "Recorded task stage"),
        Err(_) => tracing::warn!(task = task_id, stage, reason, "Could not record task stage"),
    }
}

pub(crate) fn record_task_wait(conn: &Connection, task_id: i64, reason: WaitReason) {
    record(conn, task_id, Stage::Wait(Some(reason)));
}

pub(crate) fn record_member_wait(conn: &Connection, member_id: i64, reason: WaitReason) {
    // Use the same task attribution as admission so a side chat never marks an open task.
    match Hub::capture_turn_start(conn, member_id, None, None) {
        Ok(turn) => {
            if let Some(task) = turn.exec_task_id {
                record_task_wait(conn, task, reason);
            }
        }
        Err(_) => tracing::warn!(
            member = member_id,
            reason = reason.as_str(),
            "Could not identify the task waiting for a turn"
        ),
    }
}
