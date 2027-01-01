//! Plans and tasks for label-based rooms (#63).
//! The Master breaks requests into tasks through `hub_tasks`. The Hub dispatches ready
//! tasks to the assigned providers, records turn activity on each task, and notifies
//! the Master when the plan completes or is blocked.

mod actions;
mod assignment;
mod dispatch;
mod gate_timeouts;
mod handoff;
mod plan;
mod question;
pub(crate) mod quota;
pub(crate) mod retry;
mod settlement;
mod stage_history;
mod status;
mod wait;
pub(crate) use gate_timeouts::gate_timeout_loop;
pub(crate) use question::forget_room as forget_room_questions;
pub(crate) use settlement::TaskTurnOutcome;
pub(crate) use status::cancel_tasks_at_v17;
#[cfg(test)]
pub(crate) mod tests;

pub(crate) use dispatch::{
    block_after_expired_permission, deliver_assignment, dispatch_and_report, on_member_added,
    on_member_labels_changed, on_member_removed, open_task_for_member, pending_result_for_member,
    prepare_task_state, settle_inbox_through,
};

pub(crate) use status::{TaskStatus, requeue_after_turn, return_for_changes};

pub(crate) use stage_history::{WaitReason, record_member_wait, record_task_wait};

use anyhow::{Result, bail};
use rmcp::schemars;
use serde::{Deserialize, Serialize};

use crate::activity::{DoneTool, Step};

const LOG_TARGET: &str = module_path!();

/// Maximum number of unfinished jobs in a room.
pub(crate) const MAX_OPEN_TASKS: usize = 20;
/// Open the messages event to summarize the Master's plans.
pub(crate) const PLAN_REPORT_PREFIX: &str = "Plan #";
pub(crate) const LEGACY_PLAN_REPORT_PREFIX: &str = "Kế hoạch #";

const MAX_NOTE_CHARS: usize = 200;

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
pub(crate) struct TaskSpec {
    /// Short reference mark in the same `hub_tasks` phase, for the other to be written in `after`.
    #[serde(rename = "ref")]
    pub(crate) ref_id: Option<String>,
    /// The name of the job (planning, code, design...).
    pub(crate) label: String,
    /// Provider designates (claude or antigravity); leave blank for the Hub to select by label.
    pub(crate) provider: Option<String>,
    /// A brief summary of the case.
    pub(crate) title: String,
    /// Request details from the provider.
    pub(crate) brief: Option<String>,
    /// The list of `ref` in phase or `#id`/`id` of existing in the room must be completed first.
    pub(crate) after: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct TaskView {
    pub(crate) id: i64,
    pub(crate) member_id: i64,
    pub(crate) provider: String,
    pub(crate) label: String,
    pub(crate) title: String,
    pub(crate) state: String,
    pub(crate) waiting_for: Option<String>,
    /// Why the task is not progressing, when the Hub knows.
    pub(crate) wait: Option<wait::TaskWait>,
    /// The review is stuck, and the user may ask for another one with the `review` action.
    pub(crate) can_request_review: bool,
    pub(crate) note: Option<String>,
    pub(crate) run_seconds: i64,
    pub(crate) tool_count: i64,
    pub(crate) steps: Vec<Step>,
    pub(crate) tools: Vec<DoneTool>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PlanView {
    pub(crate) id: i64,
    pub(crate) message_id: Option<i64>,
    pub(crate) created_at: i64,
    pub(crate) tasks: Vec<TaskView>,
}

fn one_line(s: &str, max_chars: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        flat
    } else {
        let mut cut: String = flat.chars().take(max_chars.saturating_sub(1)).collect();
        cut = cut.trim_end().to_string();
        cut.push('…');
        cut
    }
}

pub(super) fn short_summary(s: &str) -> Option<String> {
    let out = one_line(s, MAX_NOTE_CHARS);
    (!out.is_empty()).then_some(out)
}

/// Who a task is waiting on (`tasks.waiting_on`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WaitingOn {
    User,
    Provider,
}

impl WaitingOn {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Provider => "provider",
        }
    }

    pub(super) fn parse(s: &str) -> Option<Self> {
        match s {
            "user" => Some(Self::User),
            "provider" => Some(Self::Provider),
            _ => None,
        }
    }
}

/// States a member may set through `hub_task_update`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UpdateState {
    Done,
    Waiting(WaitingOn),
    Blocked,
    Cancelled,
}

impl UpdateState {
    pub(super) fn parse(s: &str, waiting_on: Option<&str>) -> Result<Self> {
        match s {
            "done" => Ok(Self::Done),
            "waiting" => {
                let Some(target) = waiting_on.map(str::trim).and_then(WaitingOn::parse) else {
                    bail!("The waiting state requires waiting_on to be user or provider");
                };
                Ok(Self::Waiting(target))
            }
            "blocked" => Ok(Self::Blocked),
            "cancelled" => Ok(Self::Cancelled),
            _ => bail!("State must be done, waiting, blocked, or cancelled"),
        }
    }
}
