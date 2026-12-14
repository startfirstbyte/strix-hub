//! Build a Claude Code turn (`claude -p`), parse `stream-json` output, and measure the context window.
//! The shared agent runner handles process execution, timeouts, and session persistence.
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;

use crate::{
    agents::{
        AgentEngine, AgentJob, SessionSize, WRITE_TOOLS, command, first_error_line, last_event,
        uuid_v4,
    },
    permissions::{Denial, RoomPermissionMode},
    runner,
};

pub(crate) fn find_cli() -> Option<PathBuf> {
    runner::find_claude()
}

/// Managed policy can keep lifecycle hooks active even in restricted mode.
pub(crate) async fn verify_plan_profile(program: &Path) -> Result<()> {
    verify_restricted_profile(program, "Plan", None).await
}

pub(crate) async fn verify_auto_profile(program: &Path, folder: &Path) -> Result<()> {
    ensure!(
        cfg!(windows),
        "Claude Code Auto approvals have only been verified on native Windows"
    );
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
        // The key and value are NUL-terminated, and a null data buffer queries only the size.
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
    job.permission_mode != Some(RoomPermissionMode::Auto)
        && !((job.permission_mode == Some(RoomPermissionMode::Manual) || !job.can_write)
            && is_write_rule_outside_strix(rule.trim()))
}

/// The directory contains transcripts of sessions of Claude Code (`~/.claude/projects`).
fn projects_dir(folder: &Path) -> Option<PathBuf> {
    let config = match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(path) => folder.join(path),
        None => dirs::home_dir()?.join(".claude"),
    };
    Some(config.join("projects"))
}

const AUTO_REVIEW_TOOLS: [&str; 4] = ["Bash", "PowerShell", "WebFetch", "WebSearch"];
const EDIT_TOOLS: &str = "Read,Grep,Glob,Edit,Write,MultiEdit,NotebookEdit";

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
    // Automatic mode: let Claude Code self-assess the risk.
    // Not the writer in Extreme mode: every time the edit asks
    // the Hub, the Hub directs the edit in `.strix/` (canvas, attachment).
    let mode = match job.permission_mode {
        Some(RoomPermissionMode::Plan) => "plan",
        Some(RoomPermissionMode::FullAccess) => "bypassPermissions",
        Some(RoomPermissionMode::Auto) if job.can_write => "acceptEdits",
        Some(RoomPermissionMode::AcceptEdits) if job.can_write => "acceptEdits",
        Some(_) => "default",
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
    let plan = job.permission_mode == Some(RoomPermissionMode::Plan);
    let auto = job.permission_mode == Some(RoomPermissionMode::Auto);
    let strix_only = job.permission_mode.is_some() && !job.can_write && !plan;
    if plan {
        cmd.arg("--restricted")
            .args(["--tools", "Read,Grep,Glob"])
            .args([
                "--settings",
                r#"{"disableAllHooks":true,"autoMemoryEnabled":false}"#,
            ]);
    } else if auto {
        let config = projects
            .and_then(Path::parent)
            .context("Could not locate Claude Code's settings directory")?;
        let tools = if job.can_write {
            format!("{EDIT_TOOLS},{}", AUTO_REVIEW_TOOLS.join(","))
        } else {
            EDIT_TOOLS.to_owned()
        };
        let settings = auto_settings(config, &job.folder, job.can_write)?;
        cmd.arg("--restricted")
            .args(["--tools", &tools, "--settings", &settings.to_string()]);
    } else if strix_only {
        // The Hub can approve writes under .strix/ when Claude asks per file.
        cmd.args(["--tools", EDIT_TOOLS]);
    }
    let manual = job.permission_mode == Some(RoomPermissionMode::Manual);
    if !auto && (strix_only || manual) {
        let mut ask = WRITE_TOOLS.to_vec();
        if !strix_only {
            ask.extend(["Bash", "PowerShell"]);
        }
        let settings = serde_json::json!({"permissions": {"ask": ask}});
        cmd.args(["--settings", &settings.to_string()]);
    }
    // Claude Code is not exempt from the user waiting permission request: it defaulted to push the
    // MCP call to the background for more than two minutes and in -p mode it lost results.
    let wait_ms = (crate::permissions::PERMISSION_PROMPT_WAIT + Duration::from_secs(60))
        .as_millis()
        .to_string();
    cmd.env("MCP_TOOL_TIMEOUT", &wait_ms)
        .env("CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS", &wait_ms);
    // The Strix tool, plus the user's browsed rule; each rule has its own argument.
    let mut allowed: Vec<&str> = vec!["mcp__strix"];
    for r in job.claude_rules.iter().filter(|_| !plan) {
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
            tracing::warn!(rule = r, "Ignoring a malformed rule in --allowedTools");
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
    cmd.current_dir(&job.folder);
    Ok(cmd)
}

/// The Claude Code version was created in a previous run (the transcript file is available on the drive).
fn session_started_in(projects: Option<&Path>, job: &AgentJob) -> bool {
    match (projects, job.session.as_deref()) {
        (Some(dir), Some(id)) => claude_transcript_in(dir, id).is_some(),
        _ => false,
    }
}

/// Session transcript under `projects` (`<projects>/<directory>/<session>.jsonl`).
fn claude_transcript_in(projects: &Path, session: &str) -> Option<PathBuf> {
    std::fs::read_dir(projects)
        .into_iter()
        .flatten()
        .flatten()
        .map(|d| d.path().join(format!("{session}.jsonl")))
        .find(|p| p.is_file())
}

/// The number of tokens of an Anthropic-type `usage` object: read-in (including cache) plus written-in.
fn usage_tokens(u: &Value, with_cache_read: bool) -> Option<i64> {
    if !u.is_object() {
        return None;
    }
    let f = |k: &str| u[k].as_i64().unwrap_or(0);
    let read = if with_cache_read {
        f("cache_read_input_tokens")
    } else {
        0
    };
    let n = f("input_tokens") + f("cache_creation_input_tokens") + read + f("output_tokens");
    (n > 0).then_some(n)
}

/// Context size of the final model call in the Claude Code transcript: `usage` of the line
/// After Claude Code summarized the session himself, the number itself shrank.
fn transcript_context_tokens(text: &str) -> Option<i64> {
    text.lines().rev().find_map(|line| {
        let line = line.trim();
        if !line.starts_with('{') || !line.contains("\"usage\"") {
            return None;
        }
        let v: Value = serde_json::from_str(line).ok()?;
        usage_tokens(&v["message"]["usage"], true)
    })
}

/// Read the end of the transcript (maximum 2 MB) to take context size.
fn transcript_tail_tokens(path: &Path) -> Option<i64> {
    use std::io::{Read, Seek, SeekFrom};
    const TAIL: u64 = 2 * 1024 * 1024;
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(TAIL))).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    transcript_context_tokens(&String::from_utf8_lossy(&buf))
}

/// Sessions after a turn: taken from the transcript; otherwise, the new addition of the next turn
/// `usage` in the JSON result (excluding the cached reads).
pub(crate) fn session_size(job: &AgentJob, stdout: &[u8]) -> Option<SessionSize> {
    session_size_in(projects_dir(&job.folder).as_deref(), job, stdout)
}

fn session_size_in(projects: Option<&Path>, job: &AgentJob, stdout: &[u8]) -> Option<SessionSize> {
    if let Some(n) = projects
        .zip(job.session.as_deref())
        .and_then(|(dir, id)| claude_transcript_in(dir, id))
        .and_then(|p| transcript_tail_tokens(&p))
    {
        return Some(SessionSize::Exact(n));
    }
    let v = claude_result(stdout)?;
    usage_tokens(&v["usage"], false).map(SessionSize::Grew)
}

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
pub fn parse_denials(stdout: &[u8]) -> Vec<Denial> {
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
mod tests {
    use super::*;
    use crate::{
        agents::{Provider, TempMcpConfig, turn_mcp_path},
        hub::Hub,
    };
    use serde_json::json;

    fn test_mcp() -> &'static Path {
        Path::new("agent-mcp-test.json")
    }

    fn args_of(cmd: &tokio::process::Command) -> Vec<String> {
        cmd.as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    fn job_in(dir: &Path, session: Option<&str>) -> AgentJob {
        AgentJob {
            member_id: 3,
            room_id: 1,
            room_code: "abcd".into(),
            flow: "roles".into(),
            key: "mk_3".into(),
            label: "Claude Code 1".into(),
            role: "Coder".into(),
            labels: Vec::new(),
            is_master: false,
            provider: Provider::Claude,
            model: None,
            effort: None,
            session: session.map(String::from),
            folder: dir.to_path_buf(),
            mode: "review".into(),
            permission_mode: None,
            can_write: true,
            turn_rules: Vec::new(),
            claude_rules: Vec::new(),
        }
    }

    fn engine_in(dir: &Path) -> AgentEngine {
        AgentEngine {
            claude: Some(PathBuf::from("claude")),
            antigravity: None,
            codex: None,
            claude_mcp: dir.join("mcp.json"),
            timeout: Duration::from_secs(30),
        }
    }

    /// Create `<projects>/<project directory>/<session>.jsonl` in Claude Code's format.
    fn write_transcript(projects: &Path, session: &str, body: &str) -> PathBuf {
        let proj = projects.join("-tmp-du-an");
        std::fs::create_dir_all(&proj).unwrap();
        let path = proj.join(format!("{session}.jsonl"));
        std::fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn new_session_starts_with_session_id() {
        let dir = tempfile::tempdir().unwrap();
        let projects = dir.path().join("projects");
        std::fs::create_dir_all(&projects).unwrap();
        let eng = engine_in(dir.path());
        // There is no session: new UUID is born for `--session-id`, not `--resume`.
        let args = args_of(
            &build_command_in(&job_in(dir.path(), None), &eng, Some(&projects), test_mcp())
                .unwrap(),
        );
        let i = args
            .iter()
            .position(|a| a == "--session-id")
            .expect("expected --session-id");
        assert_eq!(args[i + 1].len(), 36, "{args:?}");
        assert!(!args.iter().any(|a| a == "--resume"), "{args:?}");
        // There is a session id but no transcript: still create a session with that id.
        let id = "22222222-2222-4222-8222-222222222222";
        let args = args_of(
            &build_command_in(
                &job_in(dir.path(), Some(id)),
                &eng,
                Some(&projects),
                test_mcp(),
            )
            .unwrap(),
        );
        assert!(
            args.windows(2).any(|w| w == ["--session-id", id]),
            "{args:?}"
        );
        assert!(!args.iter().any(|a| a == "--resume"), "{args:?}");
        // Couldn't find the transcript folder: it looks like it hasn't started.
        let args = args_of(
            &build_command_in(&job_in(dir.path(), Some(id)), &eng, None, test_mcp()).unwrap(),
        );
        assert!(
            args.windows(2).any(|w| w == ["--session-id", id]),
            "{args:?}"
        );
    }

    #[test]
    fn plan_profile_requires_an_unmanaged_personal_account() {
        let mut status = serde_json::json!({
            "loggedIn": true, "authMethod": "claude.ai", "apiProvider": "firstParty",
            "subscriptionType": "pro",
        });
        assert!(personal_profile(&status));
        status["subscriptionType"] = serde_json::json!("team");
        assert!(!personal_profile(&status));
        status["subscriptionType"] = serde_json::json!("max");
        status["authMethod"] = serde_json::json!("api_key");
        assert!(!personal_profile(&status));
    }

    #[test]
    fn explicit_mode_overrides_the_legacy_room_setting_on_resume() {
        let dir = tempfile::tempdir().unwrap();
        let projects = dir.path().join("projects");
        let id = "33333333-3333-4333-8333-333333333333";
        write_transcript(&projects, id, "existing conversation");
        let eng = engine_in(dir.path());
        let mut job = job_in(dir.path(), Some(id));
        job.mode = "auto".into();
        job.can_write = true;
        for (mode, cli_mode) in [
            (RoomPermissionMode::Auto, "acceptEdits"),
            (RoomPermissionMode::Manual, "default"),
            (RoomPermissionMode::AcceptEdits, "acceptEdits"),
            (RoomPermissionMode::Plan, "plan"),
            (RoomPermissionMode::FullAccess, "bypassPermissions"),
        ] {
            job.permission_mode = Some(mode);
            let args = args_of(&build_command_in(&job, &eng, Some(&projects), test_mcp()).unwrap());
            assert!(args.windows(2).any(|pair| pair == ["--resume", id]));
            assert!(
                args.windows(2)
                    .any(|pair| pair == ["--permission-mode", cli_mode])
            );
            if mode == RoomPermissionMode::Plan {
                assert!(args.iter().any(|arg| arg == "--restricted"));
                let settings = args
                    .windows(2)
                    .find(|pair| pair[0] == "--settings")
                    .unwrap();
                let settings: Value = serde_json::from_str(&settings[1]).unwrap();
                assert_eq!(settings["disableAllHooks"], true);
                assert_eq!(settings["autoMemoryEnabled"], false);
                assert!(
                    args.windows(2)
                        .any(|pair| pair == ["--tools", "Read,Grep,Glob"])
                );
            }
        }
        job.permission_mode = Some(RoomPermissionMode::Auto);
        job.can_write = false;
        let args = args_of(&build_command_in(&job, &eng, Some(&projects), test_mcp()).unwrap());
        assert!(args.windows(2).any(|pair| {
            pair == [
                "--tools",
                "Read,Grep,Glob,Edit,Write,MultiEdit,NotebookEdit",
            ]
        }));
        let settings = args
            .windows(2)
            .find(|pair| pair[0] == "--settings")
            .unwrap();
        let settings: Value = serde_json::from_str(&settings[1]).unwrap();
        assert_eq!(
            settings["permissions"]["ask"],
            serde_json::json!(WRITE_TOOLS)
        );
        job.permission_mode = Some(RoomPermissionMode::FullAccess);
        assert!(build_command_in(&job, &eng, Some(&projects), test_mcp()).is_err());
    }

    #[test]
    fn auto_writer_keeps_permission_restrictions_and_asks_before_shell_or_web() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("workspace");
        let project = folder.join(".claude");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            dir.path().join("settings.json"),
            r#"{"permissions":{"deny":["Read(./secret)"],"allow":["Bash(*)"]}}"#,
        )
        .unwrap();
        std::fs::write(
            project.join("settings.json"),
            r#"{"permissions":{"deny":["Bash(git push *)"]}}"#,
        )
        .unwrap();
        std::fs::write(
            project.join("settings.local.json"),
            r#"{"permissions":{"ask":["Edit(./release.txt)"]}}"#,
        )
        .unwrap();
        let mut job = job_in(&folder, None);
        job.permission_mode = Some(RoomPermissionMode::Auto);
        job.claude_rules.push("Bash(*)".to_owned());
        let cmd = build_command_in(
            &job,
            &engine_in(dir.path()),
            Some(&dir.path().join("projects")),
            test_mcp(),
        )
        .unwrap();
        let args = args_of(&cmd);
        assert!(args.iter().any(|arg| arg == "--restricted"));
        assert!(args.iter().any(|arg| arg == "--session-id"));
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--permission-mode", "acceptEdits"])
        );
        assert!(!args.iter().any(|arg| arg == "Bash(*)"));
        let settings = args
            .windows(2)
            .find(|pair| pair[0] == "--settings")
            .unwrap();
        let settings: Value = serde_json::from_str(&settings[1]).unwrap();
        assert_eq!(
            settings["permissions"],
            json!({
                "ask": ["Bash", "PowerShell", "WebFetch", "WebSearch", "Edit(./release.txt)"],
                "deny": ["Read(./secret)", "Bash(git push *)"]
            })
        );
        assert_eq!(settings["disableAllHooks"], true);
        assert_eq!(settings["autoMemoryEnabled"], false);
    }

    #[test]
    fn existing_transcript_resumes_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let projects = dir.path().join("projects");
        let id = "33333333-3333-4333-8333-333333333333";
        write_transcript(&projects, id, "{\"type\":\"user\"}\n");
        let eng = engine_in(dir.path());
        let job = job_in(dir.path(), Some(id));
        assert!(session_started_in(Some(&projects), &job));
        let args = args_of(&build_command_in(&job, &eng, Some(&projects), test_mcp()).unwrap());
        assert!(args.windows(2).any(|w| w == ["--resume", id]), "{args:?}");
        assert!(!args.iter().any(|a| a == "--session-id"), "{args:?}");
        // The transcript of the other session does not repeat this session.
        let other = job_in(dir.path(), Some("44444444-4444-4444-8444-444444444444"));
        assert!(!session_started_in(Some(&projects), &other));
        assert!(claude_transcript_in(&projects, other.session.as_deref().unwrap()).is_none());
        assert!(claude_transcript_in(&dir.path().join("khong-co"), id).is_none());
    }

    #[test]
    fn session_size_prefers_transcript_then_falls_back_to_result_usage() {
        let dir = tempfile::tempdir().unwrap();
        let projects = dir.path().join("projects");
        let id = "55555555-5555-4555-8555-555555555555";
        let out = br#"{"type":"result","is_error":false,"result":"ok","usage":{"input_tokens":10,"cache_read_input_tokens":500,"output_tokens":5}}"#;
        let job = job_in(dir.path(), Some(id));
        // No transcript yet: new addition of the turn (excluding caching reads).
        assert_eq!(
            session_size_in(Some(&projects), &job, out),
            Some(SessionSize::Grew(15))
        );
        write_transcript(
            &projects,
            id,
            "{\"type\":\"assistant\",\"message\":{\"usage\":{\"input_tokens\":3,\"cache_read_input_tokens\":900,\"output_tokens\":7}}}\n",
        );
        assert_eq!(
            session_size_in(Some(&projects), &job, out),
            Some(SessionSize::Exact(910))
        );
        // There's no transcript or results: not measurable.
        assert_eq!(session_size_in(None, &job, b"rac"), None);
    }

    #[test]
    fn context_window_follows_the_primary_model() {
        let out = br#"{"type":"system","subtype":"init","model":"claude-opus"}
{"type":"result","modelUsage":{"claude-haiku":{"contextWindow":200000},"claude-opus":{"contextWindow":1000000}}}"#;
        assert_eq!(context_window(out), Some(1_000_000));
        let out = String::from_utf8_lossy(out);
        assert_eq!(
            context_window(out.lines().last().unwrap().as_bytes()),
            Some(200_000)
        );
        let primary_small = out.replace("\"model\":\"claude-opus\"", "\"model\":\"claude-haiku\"");
        assert_eq!(context_window(primary_small.as_bytes()), Some(200_000));
        let primary_extended =
            out.replace("\"model\":\"claude-opus\"", "\"model\":\"claude-opus[1m]\"");
        assert_eq!(context_window(primary_extended.as_bytes()), Some(1_000_000));
        assert_eq!(context_window(br#"{"type":"result","result":"ok"}"#), None);
    }

    #[test]
    fn final_reply_is_read_from_claude_result() {
        let claude = |s: &str| final_reply(s.as_bytes());
        assert_eq!(
            claude(r#"{"is_error":false,"result":"  All done.\n"}"#).as_deref(),
            Some("All done.")
        );
        assert_eq!(
            claude(r#"[{"type":"system"},{"type":"result","result":"final"}]"#).as_deref(),
            Some("final")
        );
        assert_eq!(claude(r#"{"is_error":false,"result":""}"#), None);
        assert_eq!(claude("not JSON"), None);
    }

    #[test]
    fn truncated_claude_output_is_an_error_without_reply() {
        // Crack between `result` lines: unreadable results, error from stderr or stranger lines.
        let cut =
            b"{\"type\":\"system\",\"subtype\":\"init\"}\n{\"type\":\"result\",\"is_error\":fal";
        assert_eq!(final_reply(cut), None);
        assert!(parse_denials(cut).is_empty());
        let (e, s) = parse_output(false, cut, b"claude: killed\n");
        assert_eq!((e.as_deref(), s), (Some("claude: killed"), None));
        let (e, _) = parse_output(false, cut, b"");
        assert!(e.is_some_and(|m| m.starts_with("{\"type\":\"result\"")));
        // The error is not `result` but `errors` array.
        let max_turns = br#"{"type":"result","is_error":true,"subtype":"error_max_turns","errors":["het luot"]}"#;
        assert_eq!(
            parse_output(true, max_turns, b"").0.as_deref(),
            Some("het luot")
        );
        // Emptiness and failure: no fault known; empty and successful: no fault.
        assert_eq!(
            parse_output(false, b"", b"").0.as_deref(),
            Some("Unknown error")
        );
        assert_eq!(parse_output(true, b"", b""), (None, None));
    }

    #[test]
    fn transcript_gives_context_of_last_call() {
        let t = r#"{"type":"user","message":{"content":"hi"}}
{"type":"assistant","message":{"usage":{"input_tokens":5,"cache_read_input_tokens":1000,"cache_creation_input_tokens":200,"output_tokens":50}}}
{"type":"assistant","message":{"usage":{"input_tokens":3,"cache_read_input_tokens":90000,"cache_creation_input_tokens":400,"output_tokens":100}}}
{"type":"user","message":{"content":"tool result"}}
invalid line
"#;
        assert_eq!(transcript_context_tokens(t), Some(90_503));
        assert_eq!(transcript_context_tokens("{\"type\":\"user\"}"), None);
        // JSON result of the turn: not counting the readback from the cache.
        let u = json!({"input_tokens": 10, "cache_read_input_tokens": 5000, "cache_creation_input_tokens": 300, "output_tokens": 40});
        assert_eq!(usage_tokens(&u, false), Some(350));
        assert_eq!(usage_tokens(&json!(null), false), None);
    }

    #[test]
    fn parses_claude_json() {
        assert_eq!(
            parse_output(true, br#"{"is_error":false,"result":"ok"}"#, b""),
            (None, None)
        );
        let (e, _) = parse_output(
            false,
            br#"{"is_error":true,"result":"Failed to authenticate"}"#,
            b"",
        );
        assert_eq!(e.as_deref(), Some("Failed to authenticate"));
    }

    #[test]
    fn claude_stream_json_is_read_from_the_result_event() {
        let out = concat!(
            r#"{"type":"system","subtype":"init","session_id":"s"}"#, "\n",
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t","name":"Bash","input":{}}],"usage":{"input_tokens":999}}}"#, "\n",
            "unexpected log line\n",
            r#"{"type":"result","is_error":false,"result":"  Xong. ","usage":{"input_tokens":10,"cache_read_input_tokens":500,"output_tokens":5},"permission_denials":[{"tool_name":"Bash","tool_use_id":"t","tool_input":{"command":"ls"}}]}"#, "\r\n",
            r#"{"type":"system","subtype":"post_turn_summary"}"#, "\n",
        )
        .as_bytes();
        assert_eq!(parse_output(true, out, b""), (None, None));
        assert_eq!(final_reply(out).as_deref(), Some("Xong."));
        assert_eq!(parse_denials(out).len(), 1);
        // Version without transcript: calculated according to `usage` of the resulting event.
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        );
        let room = hub
            .create_room("", "ndjson", Some(dir.path().to_str().unwrap()), "review")
            .unwrap();
        let id = hub
            .launch_agent(&room.code, Provider::Claude, "Coder", None, None)
            .unwrap();
        let job = hub.agent_job(id).unwrap().unwrap();
        assert_eq!(
            session_size_in(None, &job, out),
            Some(SessionSize::Grew(15))
        );

        let bad = concat!(
            r#"{"type":"system","subtype":"init"}"#,
            "\n",
            r#"{"type":"result","is_error":true,"result":"Failed to authenticate"}"#,
            "\n",
        );
        let (e, _) = parse_output(false, bad.as_bytes(), b"");
        assert_eq!(e.as_deref(), Some("Failed to authenticate"));
        // Predict the outcome: don't put the event line as an error message.
        let cut = b"{\"type\":\"system\",\"subtype\":\"init\"}\n";
        assert_eq!(
            parse_output(false, cut, b"").0.as_deref(),
            Some("Unknown error")
        );
        assert_eq!(
            parse_output(false, cut, b"boom\n").0.as_deref(),
            Some("boom")
        );
        assert_eq!(final_reply(cut), None);
        assert!(parse_denials(cut).is_empty());
    }

    #[test]
    fn parses_permission_denials() {
        let json = r#"{"is_error":false,"result":"xong","permission_denials":[
            {"tool_name":"Bash","tool_use_id":"x","tool_input":{"command":"npx tsc --noEmit","description":"type-check"}},
            {"khong":"phai denial"},
            "unexpected",
            {"tool_name":"Edit","tool_input":{"file_path":"C:/x/a.rs"}}
        ]}"#;
        let d = parse_denials(json.as_bytes());
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].tool_name, "Bash");
        assert_eq!(d[0].input["command"], "npx tsc --noEmit");
        assert_eq!(d[1].tool_name, "Edit");
        // Lack of fields, not arrays, not JSON: empty, no panic.
        assert!(parse_denials(br#"{"is_error":false,"result":"ok"}"#).is_empty());
        assert!(parse_denials(br#"{"permission_denials":"x"}"#).is_empty());
        assert!(parse_denials(br#"{"permission_denials":null}"#).is_empty());
        assert!(parse_denials(b"not json").is_empty());
        assert!(parse_denials(b"").is_empty());
        // Event array form: take the result event.
        let events = br#"[{"type":"system"},{"type":"result","permission_denials":[{"tool_name":"Bash","tool_input":{"command":"ls"}}]}]"#;
        assert_eq!(parse_denials(events).len(), 1);
    }

    #[test]
    fn claude_turn_asks_hub_for_permission_with_member_header() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("claude-mcp.json");
        crate::runner::write_mcp_config(&base, 7777, "tok").unwrap();
        let eng = AgentEngine {
            claude: Some(PathBuf::from("claude")),
            antigravity: None,
            codex: None,
            claude_mcp: base.clone(),
            timeout: Duration::from_secs(30),
        };
        let job = AgentJob {
            member_id: 7,
            room_id: 1,
            room_code: "abcd".into(),
            flow: "roles".into(),
            key: "mk_7".into(),
            label: "Claude Code 1".into(),
            role: "Coder".into(),
            labels: Vec::new(),
            is_master: false,
            provider: Provider::Claude,
            model: None,
            effort: None,
            session: None,
            folder: dir.path().to_path_buf(),
            mode: "review".into(),
            permission_mode: None,
            can_write: true,
            turn_rules: Vec::new(),
            claude_rules: Vec::new(),
        };
        // Private configuration: hold the token, add the member_key header; the overall configuration remains unchanged.
        let guard = TempMcpConfig::create(&base, turn_mcp_path(&base, 7), &job).unwrap();
        let path = guard.path().to_path_buf();
        let cfg: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let headers = &cfg["mcpServers"]["strix"]["headers"];
        assert_eq!(headers["Authorization"], "Bearer tok");
        assert_eq!(headers[crate::mcp::MEMBER_HEADER], "mk_7");
        let shared: Value = serde_json::from_slice(&std::fs::read(&base).unwrap()).unwrap();
        assert!(
            shared["mcpServers"]["strix"]["headers"]
                .get(crate::mcp::MEMBER_HEADER)
                .is_none()
        );

        let cmd = build_command_in(&job, &eng, Some(dir.path()), &path).unwrap();
        let args = args_of(&cmd);
        let i = args.iter().position(|a| a == "--mcp-config").unwrap();
        assert_eq!(PathBuf::from(&args[i + 1]), path);
        let i = args
            .iter()
            .position(|a| a == "--permission-prompt-tool")
            .unwrap();
        assert_eq!(args[i + 1], "mcp__strix__hub_permission");
        // Claude Code can't push the right queries out of the background until the Hub is done.
        let env: Vec<(String, String)> = cmd
            .as_std()
            .get_envs()
            .filter_map(|(k, v)| {
                Some((
                    k.to_string_lossy().into_owned(),
                    v?.to_string_lossy().into_owned(),
                ))
            })
            .collect();
        let wait = crate::permissions::PERMISSION_PROMPT_WAIT.as_millis();
        for name in ["MCP_TOOL_TIMEOUT", "CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS"] {
            let v: u128 = env
                .iter()
                .find(|(k, _)| k == name)
                .unwrap()
                .1
                .parse()
                .unwrap();
            assert!(v > wait, "{name}={v}");
        }
    }

    #[test]
    fn claude_allowed_tools_include_approved_rules() {
        let dir = tempfile::tempdir().unwrap();
        let eng = AgentEngine {
            claude: Some(PathBuf::from("claude")),
            antigravity: None,
            codex: None,
            claude_mcp: dir.path().join("mcp.json"),
            timeout: Duration::from_secs(30),
        };
        let mut job = AgentJob {
            member_id: 1,
            room_id: 1,
            room_code: "abcd".into(),
            flow: "roles".into(),
            key: "mk_123".into(),
            label: "Claude Code 1".into(),
            role: "Coder".into(),
            labels: Vec::new(),
            is_master: false,
            provider: Provider::Claude,
            model: None,
            effort: None,
            session: Some("11111111-1111-4111-8111-111111111111".into()),
            folder: dir.path().to_path_buf(),
            mode: "review".into(),
            permission_mode: None,
            can_write: true,
            turn_rules: Vec::new(),
            claude_rules: Vec::new(),
        };
        // There are no rules: just the Strix tool.
        let args = args_of(&build_command_in(&job, &eng, Some(dir.path()), test_mcp()).unwrap());
        let i = args.iter().position(|a| a == "--allowedTools").unwrap();
        assert_eq!(args[i + 1], "mcp__strix");
        assert_eq!(args.len(), i + 2);

        // Each rule has its own argument; ignore the empty and coincident.
        job.claude_rules = vec![
            "Bash(npx tsc:*)".into(),
            "  ".into(),
            "Bash(npx tsc:*)".into(),
            "Bash(git commit:*)".into(),
            "mcp__strix".into(),
        ];
        let args = args_of(&build_command_in(&job, &eng, Some(dir.path()), test_mcp()).unwrap());
        let i = args.iter().position(|a| a == "--allowedTools").unwrap();
        assert_eq!(
            args[i + 1..],
            ["mcp__strix", "Bash(npx tsc:*)", "Bash(git commit:*)"]
        );
        job.claude_rules.push("Edit(src/ui.txt)".into());
        for mode in [RoomPermissionMode::Manual, RoomPermissionMode::AcceptEdits] {
            job.permission_mode = Some(mode);
            let args =
                args_of(&build_command_in(&job, &eng, Some(dir.path()), test_mcp()).unwrap());
            assert_eq!(
                args.iter().any(|arg| arg == "Edit(src/ui.txt)"),
                mode == RoomPermissionMode::AcceptEdits,
            );
        }
    }
}
