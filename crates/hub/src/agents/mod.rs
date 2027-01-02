//! Strix-launched agents run Claude Code (`claude -p`) or Antigravity CLI (`agy -p`)
//! in the project directory, one background process per turn, resuming the existing session.
//!
//! Agents keep no process between turns and use no RAM while idle. When a member gets
//! a wake-up message, the runner starts a turn. The agent calls `hub_read`, does
//! its assigned work, replies, and exits. Strix posts the final reply in the room. The session resumes with
//! `--resume` (Claude Code) or `--conversation` (Antigravity), so the agent retains
//! the context from previous turns.

use crate::permissions::{RoomPermissionMode, TurnRule};
pub(crate) use agy_config::{cleanup_once_agy_rules, ensure_agy_config, remove_agy_rule};
#[cfg(test)]
use agy_config::{merge_agy_mcp, merge_agy_permissions};
pub(crate) use answer::AnswerJob;
use anyhow::{Result, bail};
pub(crate) use cli::command;
pub(crate) use cli::{
    AuthStatus, CliInfo, CliProbe, claude_auth, claude_auth_status_blocking, find_agy, probe_cli_at,
};
#[cfg(test)]
use cli::{parse_agy_models_auth, parse_claude_auth_status, parse_model_list};
pub(crate) use mcp::{TempMcpConfig, is_member_mcp_filename, turn_mcp_path};
pub(crate) use mode_restart::{
    CHECK_LAST_ACTION, discard_continue_notices, is_continue_notice, post_continue_notice,
    reopen_read_requests,
};
pub(crate) use prompts::prompt;
pub(crate) use providers::agy_project_starts_programs;
pub(crate) use providers::initial_cli_session;
pub(crate) use providers::{auth_status, default_models, find_cli};
pub use scheduler::agent_loop;
pub(crate) use scheduler::{QueueReason, report_unanswered_requests};
#[cfg(test)]
pub(crate) use scheduler::{ReadRequests, RunningTurns, admit_agent_turn, label_turn_access};
use serde::Serialize;
use serde_json::Value;
pub(crate) use session::move_project_agents;
pub(crate) use session::session_rollover_limit_for;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use turn::SaveTaskActivityGuard;
pub(crate) use turn::run_agent_turn;
pub(crate) use write_request::REQUEST_WRITE_HINT;

const LOG_TARGET: &str = module_path!();

pub(crate) mod activity;
mod agy_config;
pub(crate) mod answer;
mod cli;
pub(crate) mod cli_shim;
mod defaults;
mod diagnostics;
mod jobs;
pub mod login;
mod mcp;
pub mod memguard;
mod mode_restart;
pub mod proctree;
mod prompts;
mod providers;
mod scheduler;
mod session;
mod turn;
mod turn_usage;
mod write_request;

/// Mark the usage rows of runs the previous Hub process never finished.
pub(crate) fn mark_interrupted_turns(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    turn_usage::mark_interrupted(conn)
}
pub(crate) mod usage;
pub(crate) use usage::claude_reset_time;

pub mod runner;

#[cfg(windows)]
mod powershell;
#[cfg(windows)]
pub(crate) use powershell::{execute_powershell, powershell_path};

/// An agent's turn running this far stops (not counting the user's time of authorization).
pub(crate) const TURN_TIMEOUT: Duration = Duration::from_secs(60 * 60);
pub(crate) const TURN_TIMEOUT_ENV: &str = "STRIX_TURN_TIMEOUT_MINS";

pub(crate) fn turn_timeout() -> Duration {
    turn_timeout_from(std::env::var(TURN_TIMEOUT_ENV).ok().as_deref())
}

fn turn_timeout_from(value: Option<&str>) -> Duration {
    value
        .and_then(|n| n.trim().parse::<u64>().ok())
        .and_then(|n| n.checked_mul(60))
        .filter(|secs| *secs > 0)
        .map(Duration::from_secs)
        .filter(|duration| Instant::now().checked_add(*duration).is_some())
        .unwrap_or(TURN_TIMEOUT)
}
/// Write turns running at once on the machine, across rooms. A room runs one at a time.
pub(crate) const MAX_WRITE_TURNS: usize = 3;
/// Read turns running at once on the machine. They have their own slots, so long write turns
/// cannot hold up a review or a plan. Both limits match the former shared limit of three, and
/// [`memguard`] still pauses new turns when memory is low.
pub(crate) const MAX_READ_TURNS: usize = 3;
/// Claude Code's file-editing tool, blocked by a non-writer agent in Automatic mode.
pub(crate) const WRITE_TOOLS: [&str; 4] = ["Edit", "Write", "MultiEdit", "NotebookEdit"];
pub(crate) const TICK: Duration = Duration::from_secs(2);
/// The other agent's messages only wakes up a second later, so the closest messages is delivered.
/// The user and the Hub messages (member_id NULL) wake up immediately.
pub(crate) const AGENT_BATCH_SECS: i64 = 20;
/// The larger version of the agent estimates this token then the next turn opens the new session with the packaging
/// scene instead of continuation (`--resume`/`--conversation`). Replace with `STRIX_SESSION_TOKENS`.
pub(crate) const SESSION_ROLLOVER_TOKENS: i64 = 150_000;
/// For example, the model has a context window of one million tokens.
pub(crate) const LARGE_SESSION_ROLLOVER_TOKENS: i64 = 500_000;
/// Fallback turn growth when Antigravity has no result or Codex lacks rollout context.
pub(crate) const AGY_TURN_TOKENS: i64 = 10_000;
/// Heuristic allowance for agy tool output the Hub cannot see. Tune after a live agy run.
pub(crate) const AGY_TOOL_STEP_TOKENS: i64 = 1_000;

/// The size of the session is measured after one turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionSize {
    /// The true context of the last call.
    Exact(i64),
    /// It's not measurable: add to the estimate.
    Grew(i64),
}

/// Declares `Provider` and `Provider::ALL` from one list, so no variant can be left out of `ALL`.
macro_rules! providers {
    ($($variant:ident),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
        #[serde(rename_all = "lowercase")]
        pub enum Provider {
            $($variant),+
        }

        impl Provider {
            /// Every provider, in the order room defaults list them.
            pub(crate) const ALL: [Self; [$(Self::$variant),+].len()] = [$(Self::$variant),+];
        }
    };
}

providers!(Claude, Antigravity, Codex);

/// Access for a labels-room turn, captured at admission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TurnAccess {
    Read,
    Write,
}

impl TurnAccess {
    pub(crate) fn can_write(self) -> bool {
        matches!(self, Self::Write)
    }

    /// Read turns cannot modify the working tree on any provider, so they run beside a writer.
    pub(super) fn requires_writer_lock(self, _provider: Provider) -> bool {
        self.can_write()
    }
}

/// One-on-one information needs to run.
#[derive(Debug, Clone)]
pub struct AgentJob {
    pub(crate) member_id: i64,
    pub(crate) room_id: i64,
    pub(crate) room_code: String,
    pub key: String,
    pub(crate) label: String,
    pub(crate) labels: Vec<String>,
    pub(crate) is_master: bool,
    pub(crate) provider: Provider,
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<String>,
    pub session: Option<String>,
    pub(crate) handoff_due: bool,
    pub(crate) is_general: bool,
    /// Whether the room has an MCP server enabled, so the prompt names the tools that reach it.
    pub(crate) mcp_tools: bool,
    pub(crate) folder: PathBuf,
    /// The project folder of a room that works in a worktree. The room's writer lock does not
    /// cover it, so a turn must not edit it.
    pub(crate) protected_folder: Option<PathBuf>,
    pub(crate) mode: String,
    pub(crate) permission_mode: Option<RoomPermissionMode>,
    pub(crate) turn_access: Option<TurnAccess>,
    /// The initial member capability, replaced with task access at labels-room admission.
    pub(crate) can_write: bool,
    /// The turn is read-only and `hub_request_write` is open to it.
    pub(crate) can_request_write: bool,
    /// The authorization rule has been approved for this turn.
    pub(crate) turn_rules: Vec<TurnRule>,
    /// The Claude-type rule (`Bash(npx tsc:*)`) is transmitted to `--allowedTools`.
    pub(crate) claude_rules: Vec<String>,
}

impl AgentJob {
    pub(super) fn has_restricted_label_access(&self) -> bool {
        self.turn_access.is_some() && !self.can_write
    }

    pub(super) fn is_label_read_turn(&self) -> bool {
        self.turn_access == Some(TurnAccess::Read)
    }
}

/// General configuration for the agents.
#[derive(Debug, Clone)]
pub struct AgentEngine {
    pub claude: Option<PathBuf>,
    pub antigravity: Option<PathBuf>,
    pub codex: Option<PathBuf>,
    /// The original MCP configuration for Claude Code (`claude-mcp.json` in the data folder).
    pub claude_mcp: PathBuf,
    pub timeout: Duration,
}

/// Customize and test the `(model, effort)` pairs for suppliers.
pub(crate) fn normalize_provider_opts(
    provider: Provider,
    model: Option<&str>,
    effort: Option<&str>,
) -> Result<(Option<String>, Option<String>)> {
    let effort = effort
        .map(|e| e.trim().to_ascii_lowercase())
        .filter(|e| !e.is_empty());
    if let Some(e) = &effort
        && !provider.efforts().contains(&e.as_str())
    {
        bail!(
            "Invalid effort {e}. Choose one of {}",
            provider.efforts().join(", ")
        );
    }
    let model = model
        .map(str::trim)
        .filter(|m| !m.is_empty() && *m != "default")
        .map(String::from);
    Ok((model, effort))
}

/// UUID v4 is random for `claude --session-id`.
pub(crate) fn uuid_v4() -> String {
    let mut b: [u8; 16] = rand::random();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = hex::encode(b);
    format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    )
}

/// The last NDJSON event in the stdout releases `want`; non-JSON lines are omitted.
pub(crate) fn last_event(stdout: &[u8], want: impl Fn(&Value) -> bool) -> Option<Value> {
    stdout
        .split(|b| *b == b'\n')
        .rev()
        .map(<[u8]>::trim_ascii)
        .filter(|l| l.starts_with(b"{"))
        .filter_map(|l| serde_json::from_slice::<Value>(l).ok())
        .find(|v| want(v))
}

/// The line belongs to the event line of the CLI (not error message to give to the user).
fn is_stream_event(line: &str) -> bool {
    serde_json::from_str::<Value>(line)
        .is_ok_and(|v| v.get("type").is_some() || v.get("event").is_some())
}

/// The first line of error is given to the user when the CLI does not report the reason for the error: taken from stderr,
/// If you don't have stdout, drop the JSON event line.
pub(crate) fn first_error_line(stdout: &[u8], stderr: &[u8]) -> String {
    let out_text = String::from_utf8_lossy(stdout);
    let err_text = String::from_utf8_lossy(stderr);
    let src = if err_text.trim().is_empty() {
        out_text.as_ref()
    } else {
        err_text.as_ref()
    };
    src.lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !is_stream_event(l))
        .unwrap_or("Unknown error")
        .chars()
        .take(200)
        .collect::<String>()
}

#[cfg(test)]
mod tests;
