//! Provider dispatch for discovery, sign-in, session setup, prompting and turn execution.
//! The shared runner calls this module to select an adapter. Each adapter owns
//! its command syntax, output format and provider-specific session data.

pub(super) mod antigravity;
pub(super) mod claude;
pub(super) mod codex;
pub(crate) use antigravity::project_starts_programs as agy_project_starts_programs;
pub(super) mod review_rpc;

use super::{
    AgentEngine, AgentJob, AnswerJob, AuthStatus, Provider, SessionSize, claude_auth, uuid_v4,
};
use super::{TempMcpConfig, agy_config, cli, diagnostics::TurnReport, login};
use crate::hub::Hub;
use crate::permissions::RoomPermissionMode;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

impl Provider {
    /// The name the HTTP API uses.
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Antigravity => "antigravity",
            Self::Codex => "codex",
        }
    }

    /// The name shown to people.
    pub(crate) fn display_name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Antigravity => "Antigravity",
            Self::Codex => "Codex",
        }
    }

    /// The provider of a stored `members.app`, legacy values included. `None` for any other text.
    pub(crate) fn known_app(app: &str) -> Option<Self> {
        // The Gemini CLI became Antigravity, and its stored rows keep the old name.
        let app = if app == "gemini_cli" {
            Self::Antigravity.app()
        } else {
            app
        };
        Self::ALL.into_iter().find(|provider| provider.app() == app)
    }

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
    pub(crate) fn reads_auth_on_cache_hit(self) -> bool {
        match self {
            Self::Claude | Self::Codex => true,
            Self::Antigravity => false,
        }
    }

    /// Valid level of effort of the supplier.
    pub(crate) fn efforts(self) -> &'static [&'static str] {
        match self {
            Self::Codex => &["low", "medium", "high", "xhigh"],
            Self::Claude | Self::Antigravity => &["low", "medium", "high", "xhigh", "max"],
        }
    }
}

/// The model suggests a pop-up add agent, whose alias always refers to the latest version of the line.
pub(crate) fn default_models(p: Provider) -> Vec<&'static str> {
    match p {
        Provider::Claude => vec!["sonnet", "opus", "haiku", "fable"],
        Provider::Antigravity | Provider::Codex => vec!["default"],
    }
}

/// Read the login status of `p` by CLI at `prog` This is the place. `match`
/// Antigravity returns `None`: its state is only decreasing gradually.
/// `agy models` when the probe (see `parse_agy_models_auth`), running `agy` again will flip the window.
pub(crate) async fn auth_status(p: Provider, prog: &Path) -> Option<AuthStatus> {
    match p {
        Provider::Claude => claude_auth(Some(prog.to_path_buf())).await,
        Provider::Codex => codex::auth(prog).await,
        Provider::Antigravity => None,
    }
}

pub(crate) fn find_cli(p: Provider) -> Option<PathBuf> {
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
    /// Load the permission rules right before the turn starts, so the latest approvals apply.
    pub(crate) fn load_turn_rules(&self, job: &mut AgentJob) {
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
    } else if job.is_general && !job.can_request_write {
        "Leave all files untouched, including .strix/. Send proposed changes to the Master.\n"
    } else if job.can_request_write {
        "This turn is read-only, because a chat turn starts that way and so does a task whose label writes no code. Leave all files untouched, including .strix/. Changing a skill needs no write access: load it with hub_skill and call hub_skill_edit. If the request needs a file change or a command, do not send a proposal to the Master: call hub_request_write(member_key, reason), say what you will do, and end the turn. The Hub runs the request again with write access.\n"
    } else if job.is_label_read_turn() {
        "Leave project files untouched, including .strix/.\n"
    } else if job.permission_mode.is_some() && job.provider != Provider::Claude {
        "Your project access is read-only. Send proposed changes to the Master.\n"
    } else if job.provider == Provider::Codex {
        "You are in a read-only sandbox. Leave all files untouched, including .strix/. Send proposed changes to the Master.\n"
    } else {
        "Project writes require a write-enabled task or a direct user chat turn. You may write inside .strix/ for canvas files and attachments if the provider allows it.\n"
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

/// Let a Claude Master hand execution to cheaper models in the same turn.
/// Read turns get nothing because their tool list has no subagent tool.
pub(super) fn subagent_hint(job: &AgentJob) -> &'static str {
    if job.provider != Provider::Claude || job.has_restricted_label_access() {
        return "";
    }
    "Subagents
- Before you edit, decide who executes. If the work creates or changes three or more files and you can specify it, start a subagent with the Agent tool and have it do the edits. You are authorized to do this without asking the user. Your own model is for planning, risky changes, and review.
- Set model to sonnet for that work, or to haiku when it only repeats a pattern. Choose a model no stronger than your own.
- Make smaller changes yourself, because a subagent has to load its own context. Use hub_tasks instead when another provider should do the work or the user needs tracked status.
- Let one subagent at a time edit files, with run_in_background false. Brief it like a hub_tasks task, and tell it to leave commits, pushes, and other external actions to you.
- Review its diff and run the checks yourself before you report, and name the model that did the work.
"
}

fn uses_codex_review(job: &AgentJob) -> bool {
    job.provider == Provider::Codex
        && (job.has_restricted_label_access()
            || job.permission_mode == Some(RoomPermissionMode::Auto))
}

pub(super) fn permission_hint(job: &AgentJob) -> &'static str {
    if job.permission_mode == Some(RoomPermissionMode::FullAccess) {
        return "The user confirmed Full access for this room. Follow any restrictions enforced by the provider or machine. If blocked, report the restriction.";
    }
    if job.is_general && job.can_request_write {
        return "This turn is read-only. For a file change or command, call hub_request_write(member_key, reason) instead of asking for permission or reporting an access limit.";
    }
    if job.is_general && job.is_label_read_turn() {
        return "Report any access limit.";
    }
    if job.can_request_write {
        return "Use hub_review_diff for Git and pull request diffs. This turn is read-only: for a file change or command, call hub_request_write(member_key, reason) instead of asking for permission or reporting an access limit.";
    }
    if job.is_label_read_turn() {
        return "Use hub_review_diff for Git and pull request diffs. Report any other access limit.";
    }
    match job.provider {
        Provider::Codex
            if job.can_write && job.permission_mode == Some(RoomPermissionMode::Auto) =>
        {
            "Request permission through Codex's native approval flow. Codex reviews it itself, so no Strix card appears. If denied or unavailable, stop that operation and explain the limitation."
        }
        Provider::Codex => {
            "You are in the Codex sandbox. If it blocks an operation, stop and explain the limit to the user. Strix permission cards cannot override the Codex sandbox."
        }
        Provider::Claude if job.permission_mode == Some(RoomPermissionMode::Auto) => {
            "Use a tool to request a one-time Strix approval for that action. Wait for the decision before continuing. If it is declined or approval is unavailable, stop the operation and explain the limit."
        }
        Provider::Claude | Provider::Antigravity
            if job.is_general && job.permission_mode.is_none() =>
        {
            "If permission is denied, stop the operation and report the restriction."
        }
        Provider::Claude => {
            "Strix asks the user during the turn when a command requires permission. Wait for the decision before continuing. If a denial instructs you to stop, follow it. If permission is denied without a Strix message, call hub_permission_request(member_key, tool, command, reason) before ending your turn."
        }
        Provider::Antigravity if job.permission_mode == Some(RoomPermissionMode::Auto) => {
            if job.can_write && cfg!(any(windows, target_os = "macos")) {
                "You are in Antigravity's native Auto mode: run commands with run_command. If an action is denied, use hub_run_command(member_key, command) with PowerShell on Windows or POSIX sh on macOS. Strix runs the exact script in the working directory after a one-time approval. Keep credentials out of the script and follow provider and machine policy. Stop after denial or expiry. If the outcome is uncertain, verify the effect before any retry and report BLOCKED if it remains uncertain. For GitHub issue creation, check open and closed issues for a duplicate and verify the resulting URL before reporting success."
            } else {
                "You are in Antigravity Auto. If an action is denied, stop it and report the platform or access limit."
            }
        }
        Provider::Antigravity => {
            "If a command is denied permission, call hub_permission_request(member_key, tool, command, reason) before ending your turn."
        }
    }
}

/// The command of an answer run: a new session that can only read, with no Strix tools.
pub(super) fn answer_command(
    job: &AnswerJob,
    eng: &AgentEngine,
) -> Result<tokio::process::Command> {
    match job.provider {
        Provider::Claude => claude::answer_command(job, eng),
        Provider::Antigravity => antigravity::answer_command(job, eng),
        Provider::Codex => codex::answer_command(job, eng),
    }
}

/// What the run's process reads on stdin. agy takes its prompt as an argument.
pub(super) fn answer_input(job: &AnswerJob) -> Vec<u8> {
    match job.provider {
        Provider::Claude | Provider::Codex => job.prompt.clone().into_bytes(),
        Provider::Antigravity => Vec::new(),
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
        Provider::Antigravity => antigravity::session_size(hub, job, stdout),
        Provider::Codex => codex::session_size(hub, job, stdout),
    }
}

/// The session ID that a line of a running turn reports, if any. Strix chooses Claude Code's ID
/// before the turn.
pub(super) fn reported_session(provider: Provider, line: &[u8]) -> Option<String> {
    match provider {
        Provider::Claude => None,
        Provider::Antigravity => antigravity::reported_session(line),
        Provider::Codex => codex::reported_session(line),
    }
}

/// The usage the provider reported at the end of a run, if any.
pub(super) fn reported_usage(job: &AgentJob, stdout: &[u8]) -> Option<super::turn_usage::Reported> {
    match job.provider {
        Provider::Claude => claude::reported_usage(job, stdout),
        Provider::Antigravity => antigravity::reported_usage(stdout),
        Provider::Codex => None,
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

// Claude probes auth concurrently with version discovery. Antigravity infers auth
// from its model list, while Codex consults its cache before querying auth.
pub(super) async fn probe(
    provider: Provider,
    prog: &Path,
    models: &mut Vec<String>,
) -> (Option<String>, Option<AuthStatus>) {
    match provider {
        Provider::Claude => {
            let path = prog.to_path_buf();
            let auth = tokio::spawn(async move { auth_status(provider, &path).await });
            let version = cli::version(prog).await;
            (version, auth.await.ok().flatten())
        }
        Provider::Antigravity => {
            let version = cli::version(prog).await;
            let auth = if version.is_some() {
                cli::agy_models(prog, models).await
            } else {
                None
            };
            (version, auth)
        }
        Provider::Codex => {
            let version = cli::version(prog).await;
            models.extend(codex::cached_models().await);
            (version, auth_status(provider, prog).await)
        }
    }
}

impl Provider {
    // Preserve the historical fallback for unrecognized stored member apps.
    pub(crate) fn from_stored_app(app: &str) -> Self {
        Self::known_app(app).unwrap_or(Self::Claude)
    }

    // Restart historically assigns a UUID only for the exact stored Claude app.
    // Unknown apps must not inherit the job loader's Claude fallback here.
    pub(super) fn restart_session(app: &str) -> Option<String> {
        (app == Self::Claude.app()).then(uuid_v4)
    }

    pub(super) fn login_spec(self) -> &'static login::LoginSpec {
        match self {
            Self::Claude => &login::CLAUDE_SPEC,
            Self::Antigravity => &login::ANTIGRAVITY_SPEC,
            Self::Codex => &login::CODEX_SPEC,
        }
    }

    pub(super) fn context_window(self, stdout: &[u8]) -> Option<i64> {
        match self {
            Self::Claude => claude::context_window(stdout),
            Self::Antigravity | Self::Codex => None,
        }
    }

    pub(super) fn denials(self, stdout: &[u8]) -> Vec<crate::permissions::Denial> {
        match self {
            Self::Claude => claude::parse_denials(stdout),
            Self::Antigravity | Self::Codex => Vec::new(),
        }
    }
}

pub(super) fn member_mcp(
    job: &AgentJob,
    eng: &AgentEngine,
    path: PathBuf,
) -> Result<Option<TempMcpConfig>> {
    match job.provider {
        Provider::Claude => TempMcpConfig::create(&eng.claude_mcp, path, job).map(Some),
        Provider::Antigravity | Provider::Codex => Ok(None),
    }
}

pub(super) fn write_turn_rules(hub: &Hub, job: &AgentJob) -> Vec<agy_config::WrittenRule> {
    match job.provider {
        Provider::Antigravity => agy_config::write_agy_rules(hub, job),
        Provider::Claude | Provider::Codex => Vec::new(),
    }
}

// Resolve the adapter before spawning a process or creating a member MCP file.
pub(super) async fn prepare_turn(
    job: &AgentJob,
    eng: &AgentEngine,
    cancel: &CancellationToken,
    report: &mut TurnReport,
) -> Result<Option<ReviewAdapter>> {
    match job.provider {
        Provider::Claude => {
            if claude::requires_restricted_profile(job) {
                let verify = async {
                    claude::verify_auto_profile(
                        eng.claude
                            .as_deref()
                            .context("Could not find Claude Code")?,
                        &job.folder,
                    )
                    .await
                };
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {
                        report.cancelled();
                        bail!("Cancelled");
                    },
                    verified = tokio::time::timeout(Duration::from_secs(10), verify) => {
                        verified.context("Timed out checking the provider's permission policy")??;
                    }
                }
            }
            Ok(None)
        }
        Provider::Antigravity => Ok(None),
        Provider::Codex => Ok(uses_codex_review(job).then_some(ReviewAdapter::Codex)),
    }
}

#[derive(Clone, Copy)]
pub(super) enum ReviewAdapter {
    Codex,
}

impl ReviewAdapter {
    fn command(self, job: &AgentJob, engine: &AgentEngine) -> Result<tokio::process::Command> {
        match self {
            Self::Codex => codex::review_command(job, engine),
        }
    }

    async fn run(
        self,
        hub: &std::sync::Arc<Hub>,
        job: &AgentJob,
        rpc: &mut review_rpc::Rpc,
        cancel: &CancellationToken,
    ) -> Result<Option<String>> {
        match self {
            Self::Codex => codex::review_turn(hub, job, rpc, cancel).await,
        }
    }
}
