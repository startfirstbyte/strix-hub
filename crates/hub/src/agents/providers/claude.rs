//! Build a Claude Code turn (`claude -p`), parse `stream-json` output, and measure the context window.
//! The shared agent runner handles process execution, timeouts, and session persistence.
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;

use crate::{
    agents::{
        AgentEngine, AgentJob, AnswerJob, SessionSize, WRITE_TOOLS, command, first_error_line,
        last_event, uuid_v4,
    },
    permissions::{Denial, RoomPermissionMode},
    runner,
};

pub(crate) fn find_cli() -> Option<PathBuf> {
    runner::find_claude()
}

/// Managed policy can keep lifecycle hooks active even in restricted mode.
pub(crate) async fn verify_auto_profile(program: &Path, folder: &Path) -> Result<()> {
    verify_restricted_profile(program, "Auto", Some(folder)).await
}

async fn verify_restricted_profile(
    program: &Path,
    mode: &str,
    folder: Option<&Path>,
) -> Result<()> {
    let managed =
        local_managed_policy().context("Could not check Claude Code's managed settings")?;
    ensure!(
        !managed,
        "Claude Code {mode} is unavailable with managed settings"
    );

    let mut probe = command(program);
    if let Some(folder) = folder {
        probe.current_dir(folder);
    }
    probe
        .args(["--restricted", "auth", "status", "--json"])
        .stdin(std::process::Stdio::null());
    let output = probe
        .output()
        .await
        .with_context(|| format!("Could not check Claude Code's {mode} profile"))?;
    let status: Value = serde_json::from_slice(&output.stdout)
        .with_context(|| format!("Could not verify Claude Code's {mode} profile"))?;
    ensure!(
        output.status.success()
            && personal_profile(&status)
            && std::env::var_os("CLAUDE_CODE_OAUTH_TOKEN").is_none()
            && std::env::var_os("ANTHROPIC_API_KEY").is_none()
            && std::env::var_os("ANTHROPIC_AUTH_TOKEN").is_none(),
        "Claude Code {mode} requires an unmanaged personal sign-in"
    );
    Ok(())
}

fn personal_profile(status: &Value) -> bool {
    status["loggedIn"] == true
        && status["authMethod"] == "claude.ai"
        && status["apiProvider"] == "firstParty"
        && matches!(
            status["subscriptionType"].as_str(),
            Some("free" | "pro" | "max" | "max_5x" | "max_20x")
        )
}

fn local_managed_policy() -> Result<bool> {
    #[cfg(windows)]
    let directory = PathBuf::from(
        std::env::var_os("ProgramFiles").context("Missing Windows Program Files directory")?,
    )
    .join("ClaudeCode");
    #[cfg(target_os = "macos")]
    let directory = PathBuf::from("/Library/Application Support/ClaudeCode");
    #[cfg(all(unix, not(target_os = "macos")))]
    let directory = PathBuf::from("/etc/claude-code");

    let mut paths = [
        "managed-settings.json",
        "managed-settings.d",
        "managed-mcp.json",
    ]
    .map(|file| directory.join(file))
    .to_vec();
    #[cfg(target_os = "macos")]
    {
        let domain = "com.anthropic.claudecode.plist";
        let preferences = Path::new("/Library/Managed Preferences");
        paths.push(preferences.join(domain));
        if let Some(user) = std::env::var_os("USER") {
            paths.push(preferences.join(user).join(domain));
        }
    }
    for path in paths.drain(..) {
        match path.symlink_metadata() {
            Ok(_) => return Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    #[cfg(windows)]
    return windows_managed_policy();
    #[cfg(all(unix, not(target_os = "macos")))]
    return Ok(std::env::var_os("WSL_DISTRO_NAME").is_some());
    #[cfg(target_os = "macos")]
    Ok(false)
}

#[cfg(windows)]
fn windows_managed_policy() -> Result<bool> {
    use windows_sys::Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_ANY, RegGetValueW},
    };
    let key: Vec<u16> = "SOFTWARE\\Policies\\ClaudeCode\0".encode_utf16().collect();
    let value: Vec<u16> = "Settings\0".encode_utf16().collect();
    for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        let mut size = 0;
        // SAFETY: the key and value are NUL-terminated and outlive the call. A null data buffer
        // asks only for the size, which is written to `size`.
        let status = unsafe {
            RegGetValueW(
                root,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_ANY,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut size,
            )
        };
        match status {
            ERROR_SUCCESS => return Ok(true),
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => {}
            other => return Err(std::io::Error::from_raw_os_error(other as i32).into()),
        }
    }
    Ok(false)
}

/// Claude-style rules for file editing tools (`Edit(...)`, `Write` bare...) but not only
/// targeting the `.strix/`.
fn is_write_rule_outside_strix(rule: &str) -> bool {
    let Some(tool) = WRITE_TOOLS
        .iter()
        .find(|t| rule == **t || rule.starts_with(&format!("{t}(")))
    else {
        return false;
    };
    let inner = rule[tool.len()..]
        .trim_start_matches('(')
        .trim_end_matches(')')
        .trim();
    let inner = inner.trim_start_matches("./");
    !(inner.starts_with(".strix/") && !inner.contains(".."))
}

pub(in crate::agents) fn uses_saved_rule(job: &AgentJob, rule: &str) -> bool {
    !requires_restricted_profile(job)
        && !(!job.can_write && is_write_rule_outside_strix(rule.trim()))
}

/// The directory contains transcripts of sessions of Claude Code (`~/.claude/projects`).
fn projects_dir(folder: &Path) -> Option<PathBuf> {
    let config = match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(path) => folder.join(path),
        None => dirs::home_dir()?.join(".claude"),
    };
    Some(config.join("projects"))
}

pub(super) fn requires_restricted_profile(job: &AgentJob) -> bool {
    job.has_restricted_label_access() || job.permission_mode == Some(RoomPermissionMode::Auto)
}

const AUTO_REVIEW_TOOLS: [&str; 4] = ["Bash", "PowerShell", "WebFetch", "WebSearch"];
const EDIT_TOOLS: &str = "Read,Grep,Glob,Edit,Write,MultiEdit,NotebookEdit";
/// Kept out of `AUTO_REVIEW_TOOLS` because that list becomes "ask" rules. A
/// subagent inherits the turn's tools and permission callback, so starting one
/// needs no approval of its own.
const SUBAGENT_TOOL: &str = "Agent";

// Restricted mode disables unmanaged settings. Retain their permission
// restrictions for this turn. Native Windows resolves both project files in cwd.
fn auto_settings(config: &Path, folder: &Path, writer: bool) -> Result<Value> {
    let project = folder.join(".claude");
    let mut ask = if writer {
        AUTO_REVIEW_TOOLS.to_vec()
    } else {
        WRITE_TOOLS.to_vec()
    }
    .into_iter()
    .map(str::to_owned)
    .collect::<Vec<_>>();
    let mut deny = Vec::new();
    for (path, user_settings) in [
        (config.join("settings.json"), true),
        (project.join("settings.json"), false),
        (project.join("settings.local.json"), false),
    ] {
        let body = match std::fs::read(&path) {
            Ok(body) => body,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error).with_context(|| format!("Could not read {}", path.display()));
            }
        };
        let settings: Value = serde_json::from_slice(&body)
            .with_context(|| format!("Could not parse {}", path.display()))?;
        for (key, rules) in [("ask", &mut ask), ("deny", &mut deny)] {
            if let Some(value) = settings["permissions"].get(key) {
                let entries: Vec<String> = serde_json::from_value(value.clone())
                    .with_context(|| format!("Invalid permissions.{key} in {}", path.display()))?;
                ensure!(
                    !entries.iter().any(|entry| {
                        let Some((tool, pattern)) = entry.trim().split_once('(') else {
                            return false;
                        };
                        let pattern = pattern.trim_start();
                        matches!(tool.trim(), "Read" | "Edit" | "Cd")
                            && (pattern.starts_with('!')
                                || (user_settings
                                    && pattern.starts_with('/')
                                    && !pattern.starts_with("//")))
                    }),
                    "Claude Code Auto cannot preserve source-specific permission rules from {}",
                    path.display()
                );
                rules.extend(entries);
            }
        }
    }
    Ok(serde_json::json!({
        "disableAllHooks": true,
        "autoMemoryEnabled": false,
        "permissions": {"ask": ask, "deny": deny},
    }))
}

/// An answer run: a new session with read tools only, no MCP server, and nothing saved.
pub(super) fn answer_command(
    job: &AnswerJob,
    eng: &AgentEngine,
) -> Result<tokio::process::Command> {
    answer_command_in(job, eng, projects_dir(&job.folder).as_deref())
}

fn answer_command_in(
    job: &AnswerJob,
    eng: &AgentEngine,
    projects: Option<&Path>,
) -> Result<tokio::process::Command> {
    let Some(prog) = &eng.claude else {
        bail!("Could not find claude. Install Claude Code and sign in");
    };
    let config = projects
        .and_then(Path::parent)
        .context("Could not locate Claude Code's settings directory")?;
    let settings = auto_settings(config, &job.folder, false)?;
    let mut cmd = command(prog);
    cmd.arg("-p")
        .args(["--output-format", "stream-json", "--verbose"])
        .arg("--no-session-persistence")
        .args(["--permission-mode", "default", "--strict-mcp-config"])
        .args(["--restricted", "--tools", "Read,Grep,Glob"])
        .args(["--settings", &settings.to_string()]);
    if let Some(model) = &job.model {
        cmd.args(["--model", model]);
    }
    if let Some(effort) = &job.effort {
        cmd.args(["--effort", effort]);
    }
    cmd.current_dir(&job.folder);
    Ok(cmd)
}

/// Order a turn of Claude Code.
/// `mcp_config`: the MCP configuration path of the turn, transmitted to `--mcp-config`.
pub(crate) fn build_command(
    job: &AgentJob,
    eng: &AgentEngine,
    mcp_config: &Path,
) -> Result<tokio::process::Command> {
    build_command_in(job, eng, projects_dir(&job.folder).as_deref(), mcp_config)
}

/// Like `build_command`, but the transcript directory is assigned by the caller (the test does not touch the real HOME).
fn build_command_in(
    job: &AgentJob,
    eng: &AgentEngine,
    projects: Option<&Path>,
    mcp_config: &Path,
) -> Result<tokio::process::Command> {
    ensure!(
        job.permission_mode != Some(RoomPermissionMode::FullAccess) || job.can_write,
        "Full access requires a writer"
    );
    let Some(prog) = &eng.claude else {
        bail!("Could not find claude. Install Claude Code and sign in");
    };
    let mut cmd = command(prog);
    // Each event has a line to follow the turn; `-p` requires `--verbose` for this format.
    cmd.arg("-p")
        .args(["--output-format", "stream-json", "--verbose"]);
    if let Some(m) = &job.model {
        cmd.args(["--model", m]);
    }
    if let Some(e) = &job.effort {
        cmd.args(["--effort", e]);
    }
    let session = job.session.clone().unwrap_or_else(uuid_v4);
    if job.session.is_some() && session_started_in(projects, job) {
        cmd.args(["--resume", &session]);
    } else {
        cmd.args(["--session-id", &session]);
    }
    configure_permissions(&mut cmd, job, projects, mcp_config)?;
    // Claude Code is not exempt from the user waiting permission request: it defaulted to push the
    // MCP call to the background for more than two minutes and in -p mode it lost results, and it
    // aborts a call that stays silent for five minutes. The limits cover the approval wait and a
    // skill script run, so a slow call is not retried.
    let wait_ms = crate::permissions::MCP_CALL_BUDGET.as_millis().to_string();
    cmd.env("MCP_TOOL_TIMEOUT", &wait_ms)
        .env("CLAUDE_CODE_MCP_TOOL_IDLE_TIMEOUT", &wait_ms)
        .env("CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS", &wait_ms);
    configure_tool_rules(&mut cmd, job);
    cmd.current_dir(&job.folder);
    Ok(cmd)
}

fn configure_permissions(
    cmd: &mut tokio::process::Command,
    job: &AgentJob,
    projects: Option<&Path>,
    mcp_config: &Path,
) -> Result<()> {
    // Automatic mode: let Claude Code self-assess the risk.
    let mode = match job.permission_mode {
        Some(RoomPermissionMode::FullAccess) => "auto",
        Some(RoomPermissionMode::Auto) if job.can_write => "acceptEdits",
        Some(RoomPermissionMode::Auto) => "default",
        None if job.is_label_read_turn() => "default",
        None if job.mode == "auto" => "auto",
        None if job.can_write => "acceptEdits",
        None => "default",
    };
    cmd.args(["--permission-mode", mode])
        .arg("--strict-mcp-config")
        .arg("--mcp-config")
        .arg(mcp_config)
        // Right in the middle of the turn, ask the Hub, the Hub holds until the user clicks.
        .args(["--permission-prompt-tool", "mcp__strix__hub_permission"]);
    if requires_restricted_profile(job) {
        let config = projects
            .and_then(Path::parent)
            .context("Could not locate Claude Code's settings directory")?;
        let tools = if job.is_label_read_turn() {
            "Read,Grep,Glob".to_owned()
        } else if job.can_write {
            format!(
                "{EDIT_TOOLS},{},{SUBAGENT_TOOL}",
                AUTO_REVIEW_TOOLS.join(",")
            )
        } else {
            EDIT_TOOLS.to_owned()
        };
        let settings = auto_settings(config, &job.folder, job.can_write)?;
        cmd.arg("--restricted")
            .args(["--tools", &tools, "--settings", &settings.to_string()]);
    }
    Ok(())
}

fn configure_tool_rules(cmd: &mut tokio::process::Command, job: &AgentJob) {
    // The Strix tool, plus the user's browsed rule; each rule has its own argument.
    let mut allowed: Vec<&str> = vec!["mcp__strix"];
    for r in &job.claude_rules {
        let r = r.trim();
        // Project edit rules would let Claude skip the Hub callback.
        if !uses_saved_rule(job, r) {
            continue;
        }
        // The incorrect rule (from before the Hub check) causes Claude Code to misread as a
        // reminder and refuse to run the entire turn: ignore instead of spoiling every subsequent turn.
        if r.is_empty() {
            continue;
        }
        if !crate::permissions::well_formed_rule(r) {
            tracing::warn!("Ignoring a malformed rule in --allowedTools");
            continue;
        }
        if !allowed.contains(&r) {
            allowed.push(r);
        }
    }
    cmd.arg("--allowedTools").args(allowed);
    // Automatic mode doesn't ask the Hub before fixing: it completely blocks the file repair tool.
    if job.permission_mode.is_none() && !job.can_write && job.mode == "auto" {
        cmd.arg("--disallowedTools").args(WRITE_TOOLS);
    }
}

mod model_usage;
mod transcript;
pub(crate) use transcript::*;
/// The result of a turn of Claude Code: the last `result` event in NDJSON (`stream-json`),
/// or the old `json` form (an object, or event array).
fn claude_result(stdout: &[u8]) -> Option<Value> {
    match serde_json::from_slice::<Value>(stdout) {
        Ok(Value::Array(mut items)) => {
            let i = items
                .iter()
                .rposition(|e| e["type"] == "result")
                .or_else(|| {
                    items
                        .iter()
                        .rposition(|e| e.get("permission_denials").is_some())
                })?;
            Some(items.swap_remove(i))
        }
        // Only one other line of events `result` is not a result.
        Ok(v) => v.get("type").is_none_or(|t| t == "result").then_some(v),
        Err(_) => last_event(stdout, |v| v["type"] == "result"),
    }
}

/// Usage of the whole turn, from the `result` event, and what each model used.
/// `result.usage` leaves out subagents on other models, which only the per-model figures show.
pub(crate) fn reported_usage(
    job: &AgentJob,
    stdout: &[u8],
) -> Option<crate::agents::turn_usage::Reported> {
    let counters = claude_result(stdout)
        .and_then(|result| crate::agents::turn_usage::anthropic_counters(&result["usage"]))
        .unwrap_or_default();
    let models = model_usage::per_turn(stdout, job.session.is_some());
    (!counters.is_empty() || !models.is_empty()).then_some(crate::agents::turn_usage::Reported {
        counters,
        cumulative: false,
        conversation: None,
        models,
    })
}

/// Use the main model's context window from the `init` event. If `init` is missing,
/// use the smallest observed window so the session stays within budget even if the window came from a secondary model.
pub(crate) fn context_window(stdout: &[u8]) -> Option<i64> {
    let result = claude_result(stdout)?;
    let usage = result["modelUsage"].as_object()?;
    let window = |model: &Value| model["contextWindow"].as_i64().filter(|n| *n > 0);
    if let Some(init) = last_event(stdout, |v| v["type"] == "system" && v["subtype"] == "init")
        && let Some(model) = init["model"].as_str()
    {
        if let Some(n) = usage.get(model).and_then(window) {
            return Some(n);
        }
        let base = model
            .strip_suffix("[1m]")
            .or_else(|| model.strip_suffix("[1M]"))
            .unwrap_or(model);
        return usage
            .iter()
            .filter(|(id, entry)| {
                id.as_str() == base || entry["canonicalModel"].as_str() == Some(base)
            })
            .filter_map(|(_, entry)| window(entry))
            .min();
    }
    usage.values().filter_map(window).min()
}

/// First turn result: error (if any); Claude did not return the new session id so the second part was None.
pub(crate) fn parse_output(
    ok: bool,
    stdout: &[u8],
    stderr: &[u8],
) -> (Option<String>, Option<String>) {
    let v = claude_result(stdout);
    let is_error = v
        .as_ref()
        .and_then(|v| v["is_error"].as_bool())
        .unwrap_or(false);
    if ok && !is_error {
        return (None, None);
    }
    let msg = v
        .as_ref()
        // Some errors (`error_max_turns`...) do not have `result` but have `errors` arrays.
        .and_then(|v| v["result"].as_str().or_else(|| v["errors"][0].as_str()))
        .map(str::to_string)
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| first_error_line(stdout, stderr));
    (Some(msg), None)
}

/// The final answer of a successful turn: `result` in the result of Claude Code.
pub(crate) fn final_reply(stdout: &[u8]) -> Option<String> {
    claude_result(stdout)?["result"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// The times the tool was denied rights in the result of Claude Code
/// (`permission_denials`) Defender: School missing, not plate or element
/// Strange to ignore, never spoil the turn.
pub(crate) fn parse_denials(stdout: &[u8]) -> Vec<Denial> {
    let Some(v) = claude_result(stdout) else {
        return Vec::new();
    };
    v["permission_denials"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|d| serde_json::from_value::<Denial>(d.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
