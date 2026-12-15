//! Adapters for the CLIs used by the shared agent runner.

pub(super) mod antigravity;
#[cfg(any(windows, test))]
pub(super) mod antigravity_review;
pub(super) mod claude;
pub(super) mod codex;
pub(super) mod review_rpc;

use super::session::isolated_antigravity_session;
use super::{AgentEngine, AgentJob, AuthStatus, Provider, SessionSize, claude_auth, uuid_v4};
use crate::hub::Hub;
use crate::permissions::RoomPermissionMode;
use anyhow::{Result, bail};
use std::path::{Path, PathBuf};

impl Provider {
    pub fn parse(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "claude" | "claude_code" => Ok(Self::Claude),
            "antigravity" | "agy" | "gemini" | "gemini_cli" => Ok(Self::Antigravity),
            "codex" => Ok(Self::Codex),
            _ => bail!("Provider must be claude, antigravity, or codex"),
        }
    }

    pub fn app(self) -> &'static str {
        match self {
            Self::Claude => "claude_code",
            Self::Antigravity => "antigravity",
            Self::Codex => "codex",
        }
    }

    /// When the cache runs out, it reads the login status.
    /// Now, there's a window, and Antigravity doesn't, because running `agy` can make it open the background update process.
    /// and flipped the window on Windows.
    pub fn reads_auth_on_cache_hit(self) -> bool {
        match self {
            Self::Claude | Self::Codex => true,
            Self::Antigravity => false,
        }
    }

    /// Valid level of effort of the supplier.
    pub fn efforts(self) -> &'static [&'static str] {
        match self {
            Self::Codex => &["low", "medium", "high", "xhigh"],
            Self::Claude | Self::Antigravity => &["low", "medium", "high", "xhigh", "max"],
        }
    }
}

/// The model suggests a pop-up add agent, whose alias always refers to the latest version of the line.
pub fn default_models(p: Provider) -> Vec<&'static str> {
    match p {
        Provider::Claude => vec!["sonnet", "opus", "haiku", "fable"],
        Provider::Antigravity | Provider::Codex => vec!["default"],
    }
}

/// Read the login status of `p` by CLI at `prog` This is the place. `match`
/// Antigravity returns `None`: its state is only decreasing gradually.
/// `agy models` when the probe (see `parse_agy_models_auth`), running `agy` again will flip the window.
pub async fn auth_status(p: Provider, prog: &Path) -> Option<AuthStatus> {
    match p {
        Provider::Claude => claude_auth(Some(prog.to_path_buf())).await,
        Provider::Codex => codex::auth(prog).await,
        Provider::Antigravity => None,
    }
}

pub fn find_cli(p: Provider) -> Option<PathBuf> {
    match p {
        Provider::Claude => claude::find_cli(),
        Provider::Antigravity => antigravity::find_cli(),
        Provider::Codex => codex::find_cli(),
    }
}

/// The CLI session id initiates an open Strix member.
pub(crate) fn initial_cli_session(provider: Provider) -> Option<String> {
    match provider {
        Provider::Claude => Some(uuid_v4()),
        Provider::Antigravity | Provider::Codex => None,
    }
}

impl Hub {
    /// Re-read the rule of thumb for the turn.
    /// Wait for the runway (`MAX_PARALLEL`), and the user navigation rule at that time must be present.
    pub fn load_turn_rules(&self, job: &mut AgentJob) {
        // Codex exec has no adapter for Strix's per-command approval rules yet.
        if job.provider == Provider::Codex {
            return;
        }
        match self.turn_rules(job.member_id) {
            Ok(mut rules) => {
                if job.provider == Provider::Claude {
                    rules.retain(|rule| {
                        rule.provider != Provider::Claude.app()
                            || claude::uses_saved_rule(job, &rule.rule)
                    });
                }
                job.claude_rules = rules
                    .iter()
                    .filter(|r| r.provider == Provider::Claude.app())
                    .map(|r| r.rule.clone())
                    .collect();
                job.turn_rules = rules;
            }
            Err(e) => {
                tracing::warn!(target: super::LOG_TARGET, "{}: could not read permission rules: {e}", job.label)
            }
        }
    }
}

/// The alert line for the agent is not the writer.
/// file editing tool, so the writing part in `.strix/` is not promised.
pub(super) fn writer_hint(job: &AgentJob) -> &'static str {
    if job.can_write {
        ""
    } else if job.permission_mode.is_some() && job.provider != Provider::Claude {
        "Your project access is read-only. Send proposed changes to the Master or the designated writer.\n"
    } else if job.provider == Provider::Codex {
        "You are in a read-only sandbox. Leave all files untouched, including .strix/. Send proposed changes to the Master or the designated writer.\n"
    } else if job.flow == "labels" {
        "You may write project files during a turn for a Code task assigned to you, or if you hold the Code label. Otherwise, notify the Master when project files need changes. You may write only inside .strix/ for canvas files and attachments, including when using shell commands.\n"
    } else if job.provider == Provider::Claude && job.mode == "auto" {
        "You are not the designated writer. Leave all files untouched, including .strix/ and when using shell commands. Mention the writer's role and describe the changes needed.\n"
    } else {
        "You are not the designated writer. Mention the writer's role and describe the project changes needed. You may write only inside .strix/ for canvas files and attachments, including when using shell commands.\n"
    }
}

/// Tell the plan to keep track of the turn.
pub(super) fn plan_hint(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude | Provider::Codex => {
            "For multi-step work, call hub_plan(member_key, steps) at the start and after completing each step."
        }
        Provider::Antigravity => {
            "For multi-step work, update the plan (update_steps or hub_plan) at the start and after completing each step."
        }
    }
}

pub(super) fn uses_codex_review(job: &AgentJob) -> bool {
    job.provider == Provider::Codex
        && matches!(
            job.permission_mode,
            Some(
                RoomPermissionMode::Manual
                    | RoomPermissionMode::AcceptEdits
                    | RoomPermissionMode::Auto,
            )
        )
}

pub(super) fn permission_hint(job: &AgentJob) -> &'static str {
    if job.permission_mode == Some(RoomPermissionMode::FullAccess) {
        return "The user confirmed Full access for this room. Follow any restrictions enforced by the provider or machine. If blocked, report the restriction.";
    }
    match job.provider {
        Provider::Codex
            if job.can_write && job.permission_mode == Some(RoomPermissionMode::Auto) =>
        {
            "Request permission through Codex's native approval flow. Codex reviews it itself, so no Strix card appears. If denied or unavailable, stop that operation and explain the limitation."
        }
        Provider::Codex if job.can_write && uses_codex_review(job) => {
            "For project edits or commands that require permission, use Codex's native approval flow. Strix will show the user a card. Wait for the decision. If denied or unavailable, stop that operation and explain the limitation."
        }
        Provider::Codex => {
            "You are in the Codex sandbox. If it blocks an operation, stop and explain the limit to the user. Strix permission cards cannot override the Codex sandbox."
        }
        Provider::Claude if job.permission_mode == Some(RoomPermissionMode::Auto) => {
            "Use a tool to request a one-time Strix approval for that action. Wait for the decision before continuing. If it is declined or approval is unavailable, stop the operation and explain the limit."
        }
        Provider::Claude => {
            "Strix asks the user during the turn when a command requires permission. Wait for the decision before continuing. If a denial instructs you to stop, follow it. If permission is denied without a Strix message, call hub_permission_request(member_key, tool, command, reason) before ending your turn."
        }
        Provider::Antigravity if job.permission_mode == Some(RoomPermissionMode::Auto) => {
            if job.can_write
                && cfg!(any(windows, target_os = "macos"))
                && isolated_antigravity_session(job).is_none()
            {
                "You are in Antigravity's native Auto mode: run project commands with run_command. If an action is denied, use hub_run_command(member_key, command) with PowerShell on Windows or POSIX sh on macOS. Strix runs the exact script in the project directory after a one-time approval. Keep credentials out of the script and follow provider and machine policy. Stop after denial or expiry. If the outcome is uncertain, verify the effect before any retry and report BLOCKED if it remains uncertain. For GitHub issue creation, check open and closed issues for a duplicate and verify the resulting URL before reporting success."
            } else {
                "You are in Antigravity Auto. If an action is denied, stop it and report the platform or access limit."
            }
        }
        Provider::Antigravity => {
            "If a command is denied permission, call hub_permission_request(member_key, tool, command, reason) before ending your turn."
        }
    }
}

/// Order a shift of agents.
/// `mcp_config`: the path of the turn's own MCP configuration (Claude only used; file not required).
pub(super) fn build_command(
    job: &AgentJob,
    eng: &AgentEngine,
    mcp_config: &Path,
) -> Result<tokio::process::Command> {
    match job.provider {
        Provider::Claude => claude::build_command(job, eng, mcp_config),
        Provider::Antigravity => antigravity::build_command(job, eng),
        Provider::Codex => codex::build_command(job, eng),
    }
}

/// The size of the session after a turn, measured by the module of each supplier.
pub(super) fn session_size(hub: &Hub, job: &AgentJob, stdout: &[u8]) -> Option<SessionSize> {
    match job.provider {
        Provider::Claude => claude::session_size(job, stdout),
        Provider::Antigravity => antigravity::session_size(),
        Provider::Codex => codex::session_size(hub, job, stdout),
    }
}

/// Results one turn: error (if any) and new Antigravity session id (if any).
pub(super) fn parse_output(
    provider: Provider,
    ok: bool,
    stdout: &[u8],
    stderr: &[u8],
) -> (Option<String>, Option<String>) {
    match provider {
        Provider::Claude => claude::parse_output(ok, stdout, stderr),
        Provider::Antigravity => antigravity::parse_output(ok, stdout, stderr),
        Provider::Codex => codex::parse_output(ok, stdout, stderr),
    }
}

/// The final answer to a successful turn: `result` in the results of Claude Code,
/// `response` in the result of the agy.
pub(super) fn final_reply(provider: Provider, stdout: &[u8]) -> Option<String> {
    match provider {
        Provider::Claude => claude::final_reply(stdout),
        Provider::Antigravity => antigravity::final_reply(stdout),
        Provider::Codex => codex::final_reply(stdout),
    }
}
