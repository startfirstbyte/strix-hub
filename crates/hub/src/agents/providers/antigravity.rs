//! Build an Antigravity CLI turn (`agy -p`) and parse its `stream-json` output.
//! The shared agent runner handles process execution, timeouts, and session persistence.
use std::path::PathBuf;
use std::process::Stdio;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::agents::{
    AGY_TURN_TOKENS, AgentEngine, AgentJob, SessionSize, command, first_error_line, last_event,
    prompt,
};
use crate::permissions::RoomPermissionMode;

/// Find the Antigravity CLI `agy`: `STRIX_AGY_CMD`, PATH, and then place the settings.
/// (`%LOCALAPPDATA%\agy`, `%LOCALAPPDATA%\Antigravity`, `%LOCALAPPDATA%\Programs\Antigravity IDE\bin`
/// on Windows; `~/.gemini/antigravity/bin`, `~/.local/bin` on every operating system).
pub(crate) fn find_cli() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("STRIX_AGY_CMD") {
        return Some(PathBuf::from(p));
    }
    let names: &[&str] = if cfg!(windows) {
        &["agy.exe", "agy.cmd"]
    } else {
        &["agy"]
    };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(d) = dirs::data_local_dir() {
        dirs.push(d.join("agy"));
        dirs.push(d.join("agy").join("bin"));
        dirs.push(d.join("Antigravity"));
        dirs.push(d.join("Antigravity").join("bin"));
        dirs.push(d.join("Programs").join("Antigravity IDE").join("bin"));
    }
    if let Some(h) = dirs::home_dir() {
        dirs.push(h.join(".gemini").join("antigravity").join("bin"));
        dirs.push(h.join(".local").join("bin"));
    }
    dirs.iter()
        .flat_map(|d| names.iter().map(move |n| d.join(n)))
        .find(|p| p.is_file())
}

/// Deny rules for every configured MCP server except Strix's, whose tools could write
/// outside the project without a Strix card. An unreadable file stops the turn.
fn external_mcp_denies(configs: &[PathBuf]) -> Result<Vec<String>> {
    let mut deny = Vec::new();
    for path in configs {
        let body = match std::fs::read_to_string(path) {
            Ok(body) if body.trim().is_empty() => continue,
            Ok(body) => body,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error).with_context(|| format!("Could not read {}", path.display()));
            }
        };
        let config: Value = serde_json::from_str(&body)
            .with_context(|| format!("Could not parse {}", path.display()))?;
        if let Some(servers) = config["mcpServers"].as_object() {
            deny.extend(
                servers
                    .keys()
                    .filter(|name| *name != "strix")
                    .map(|name| format!("mcp({name}/*)")),
            );
        }
    }
    Ok(deny)
}

/// The user's saved command rules. A matching allow rule also runs the command outside
/// agy's sandbox, so Auto turns deny each one. An unreadable file stops the turn.
fn saved_command_allows(settings: &std::path::Path) -> Result<Vec<String>> {
    let body = match std::fs::read_to_string(settings) {
        Ok(body) if body.trim().is_empty() => return Ok(Vec::new()),
        Ok(body) => body,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(error).with_context(|| format!("Could not read {}", settings.display()));
        }
    };
    let config: Value = serde_json::from_str(&body)
        .with_context(|| format!("Could not parse {}", settings.display()))?;
    Ok(config["permissions"]["allow"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|rule| rule.starts_with("command(") || rule.starts_with("unsandboxed("))
        .map(String::from)
        .collect())
}

/// Order a turn of the agy.
pub(crate) fn build_command(job: &AgentJob, eng: &AgentEngine) -> Result<tokio::process::Command> {
    let Some(prog) = &eng.antigravity else {
        bail!("Could not find agy. Install the Antigravity CLI and sign in");
    };
    let mut cmd = command(prog);
    // agy receives a prompt through -p; in text mode it does not read stdin.
    cmd.args(["-p", &prompt(job)])
        .args(["--output-format", "stream-json"])
        .args(["--print-timeout", &format!("{}s", eng.timeout.as_secs())])
        .stdin(Stdio::null());
    match job.permission_mode {
        None => {
            cmd.args(["--mode", "accept-edits"]);
            if job.mode == "auto" {
                cmd.arg("--dangerously-skip-permissions");
            }
        }
        Some(RoomPermissionMode::Auto) => {
            // Native Auto can approve an action outside the sandbox independently, so use
            // `proceed-in-sandbox`: headless agy denies whatever needs to leave the sandbox.
            // Only the Windows sandbox has been verified; elsewhere commands stay denied.
            let sandboxed_commands = job.can_write && cfg!(windows);
            let mut deny: Vec<String> = ["read_url(*)", "execute_url(*)", "download_url(*)"]
                .map(String::from)
                .to_vec();
            if !job.can_write {
                deny.push("write_file(*)".into());
            }
            if !sandboxed_commands {
                deny.push("command(*)".into());
            } else if let Some(home) = dirs::home_dir() {
                deny.extend(saved_command_allows(
                    &home
                        .join(".gemini")
                        .join("antigravity-cli")
                        .join("settings.json"),
                )?);
            }
            let mut mcp_configs = vec![job.folder.join(".agents").join("mcp_config.json")];
            if let Some(home) = dirs::home_dir() {
                mcp_configs.push(home.join(".gemini").join("config").join("mcp_config.json"));
            }
            deny.extend(external_mcp_denies(&mcp_configs)?);
            let settings = json!({
                "toolPermission": if sandboxed_commands { "proceed-in-sandbox" } else { "request-review" },
                "allowNonWorkspaceAccess": false,
                "permissions": {"deny": deny},
            });
            cmd.args(["--mode", "accept-edits", "--sandbox"])
                .args(["--settings", &settings.to_string()]);
        }
        Some(RoomPermissionMode::FullAccess) => {
            anyhow::ensure!(job.can_write, "Full access requires a writer");
            anyhow::ensure!(
                job.session
                    .as_deref()
                    .is_none_or(|session| !session.starts_with("isolated:")),
                "Restart the isolated Antigravity session before enabling Full access"
            );
            cmd.args([
                "--mode",
                "accept-edits",
                "--settings",
                r#"{"toolPermission":"always-proceed"}"#,
            ]);
        }
        Some(_) => anyhow::bail!("This Antigravity permission mode requires an isolated worker"),
    }
    if let Some(m) = &job.model {
        cmd.args(["--model", m]);
    }
    if let Some(e) = &job.effort {
        cmd.args(["--effort", e]);
    }
    if let Some(c) = job
        .session
        .as_ref()
        .filter(|id| !id.starts_with("isolated:"))
    {
        cmd.args(["--conversation", c]);
    }
    cmd.current_dir(&job.folder);
    Ok(cmd)
}

/// Sessions after one turn: non-reported agy, plus a fixed level per turn.
pub(crate) fn session_size() -> Option<SessionSize> {
    Some(SessionSize::Grew(AGY_TURN_TOKENS))
}

/// The result of an agy turn: `result` in the final event of `stream-json`, or envelope
/// of the old `json`.
fn agy_result(stdout: &[u8]) -> Option<Value> {
    last_event(stdout, |v| {
        v["event"] == "result" && v["result"].is_object()
    })
    .map(|mut v| v["result"].take())
    .or_else(|| agy_envelope(&String::from_utf8_lossy(stdout)))
}

/// Object result of `agy --output-format json` in stdout: object has
/// `conversation_id` or `status`, written on one or more lines, may have
/// Log before or after. Take the last object like this.
fn agy_envelope(text: &str) -> Option<Value> {
    let is_envelope = |v: &Value| {
        v.is_object()
            && v.get("event").is_none()
            && (v.get("conversation_id").is_some() || v.get("status").is_some())
    };
    // Each place a line starts with `{` , starting from the end up; only read
    // the first JSON value from there so the log behind does not spoil the reading.
    let mut starts: Vec<usize> = Vec::new();
    let mut pos = 0;
    for line in text.split_inclusive('\n') {
        let indent = line.len() - line.trim_start().len();
        if line.trim_start().starts_with('{') {
            starts.push(pos + indent);
        }
        pos += line.len();
    }
    starts.iter().rev().find_map(|&i| {
        serde_json::Deserializer::from_str(&text[i..])
            .into_iter::<Value>()
            .next()
            .and_then(Result::ok)
            .filter(is_envelope)
    })
}

/// Results one turn: error (if any) and new Antigravity session id (if any).
pub(crate) fn parse_output(
    ok: bool,
    stdout: &[u8],
    stderr: &[u8],
) -> (Option<String>, Option<String>) {
    // The result of agy: an object has conversation_id, status, error.
    if let Some(v) = agy_result(stdout) {
        let session = v["conversation_id"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(String::from);
        let status = v["status"].as_str().unwrap_or("");
        let has_error = v.get("error").is_some_and(|e| !e.is_null());
        if ok && !has_error && (status.is_empty() || status.eq_ignore_ascii_case("success")) {
            return (None, session);
        }
        let msg = v["error"]["message"]
            .as_str()
            .or_else(|| v["error"].as_str())
            .or_else(|| v["message"].as_str())
            .filter(|m| !m.trim().is_empty())
            .map(String::from)
            .unwrap_or_else(|| {
                if !status.is_empty() && !status.eq_ignore_ascii_case("success") {
                    format!("agy returned {status}")
                } else {
                    first_error_line(stdout, stderr)
                }
            });
        return (Some(command_error(msg)), session);
    }
    // The event sequence before `result`: keep the conversation id for the next turn to resume.
    let session = last_event(stdout, |v| v["event"] == "init")
        .and_then(|v| v["conversation_id"].as_str().map(String::from));
    (
        (!ok).then(|| command_error(first_error_line(stdout, stderr))),
        session,
    )
}

fn command_error(message: String) -> String {
    let lower = message.to_ascii_lowercase();
    if !lower.contains("denied permission to run command") {
        return message;
    }
    // The CLI can echo a credential-bearing shell command alongside this error.
    let operation = if lower.contains("gh issue create") {
        "GitHub issue creation"
    } else {
        "command execution"
    };
    tracing::info!(operation, "Antigravity reported a command denial");
    format!(
        "Antigravity blocked {operation}. The provider error alone cannot establish a user decision. Check the Strix permission card if present. Stop after a denial and verify the outcome before any authorized retry."
    )
}

/// The final answer of a successful turn: `response` in the result of agy.
pub(crate) fn final_reply(stdout: &[u8]) -> Option<String> {
    let result = agy_result(stdout)?;
    let reply = result["response"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    // Headless agy ends a turn with no reply when it auto-denies an action.
    reply.or_else(|| {
        let denied = result["denied_actions"].as_array()?;
        (!denied.is_empty()).then(|| {
            "BLOCKED: Antigravity stopped because an action needed permission that this turn cannot grant, such as running outside its sandbox. Check for partial changes, then send a new message to continue.".to_owned()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::Provider;
    use std::{path::PathBuf, time::Duration};

    #[test]
    fn auto_denies_every_mcp_server_but_strix() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("mcp_config.json");
        let configs = [config.clone(), dir.path().join("missing.json")];
        std::fs::write(&config, r#"{"mcpServers":{"strix":{},"github":{}}}"#).unwrap();
        assert_eq!(external_mcp_denies(&configs).unwrap(), ["mcp(github/*)"]);
        std::fs::write(&config, "{ broken").unwrap();
        assert!(external_mcp_denies(&configs).is_err());
    }

    #[test]
    fn final_reply_is_read_from_agy_response() {
        let agy = b"log\n{\n \"conversation_id\": \"c\",\n \"status\": \"SUCCESS\",\n \"response\": \"Da ve\"\n}\n";
        assert_eq!(final_reply(agy).as_deref(), Some("Da ve"));
        assert_eq!(final_reply(b"{\"status\":\"SUCCESS\"}"), None);
        assert_eq!(final_reply(b""), None);
        let denied =
            br#"{"status":"SUCCESS","response":"","denied_actions":[{"action":"command"}]}"#;
        assert!(final_reply(denied).unwrap().starts_with("BLOCKED"));
    }

    #[test]
    fn saved_command_rules_are_listed_for_denial() {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("settings.json");
        assert!(saved_command_allows(&settings).unwrap().is_empty());
        std::fs::write(
            &settings,
            r#"{"permissions":{"allow":["mcp(strix/*)","command(gh)","unsandboxed(git push)"]}}"#,
        )
        .unwrap();
        assert_eq!(
            saved_command_allows(&settings).unwrap(),
            ["command(gh)", "unsandboxed(git push)"]
        );
        std::fs::write(&settings, "{ broken").unwrap();
        assert!(saved_command_allows(&settings).is_err());
    }

    #[test]
    fn truncated_agy_stream_keeps_conversation_id() {
        // The gap between the `result` line: unread results, the session id from `init` still holds.
        let cut = b"{\"event\":\"init\",\"conversation_id\":\"c-3\"}\n{\"event\":\"result\",\"result\":{\"conv";
        assert_eq!(final_reply(cut), None);
        let (e, s) = parse_output(false, cut, b"agy: killed\n");
        assert_eq!(
            (e.as_deref(), s.as_deref()),
            (Some("agy: killed"), Some("c-3"))
        );
        // Successful but unsuccessful: no apology, still retaining the ID.
        assert_eq!(parse_output(true, cut, b""), (None, Some("c-3".into())));
        // Empty: fault unknown, no shift.
        assert_eq!(
            parse_output(false, b"", b""),
            (Some("Unknown error".into()), None)
        );
    }

    #[test]
    fn agy_session_grows_by_a_fixed_amount_per_turn() {
        assert_eq!(session_size(), Some(SessionSize::Grew(AGY_TURN_TOKENS)));
    }

    #[test]
    fn agy_stream_json_is_read_from_the_result_event() {
        let out = concat!(
            r#"{"event":"init","conversation_id":"c-1","init":{}}"#, "\n",
            r#"{"event":"step_update","step_update":{"step_index":0,"state":"DONE","step_type":"user_input"}}"#, "\n",
            r#"{"event":"result","result":{"conversation_id":"c-1","status":"SUCCESS","response":"ok\n"}}"#, "\n",
        )
        .as_bytes();
        assert_eq!(parse_output(true, out, b""), (None, Some("c-1".into())));
        assert_eq!(final_reply(out).as_deref(), Some("ok"));

        let bad = concat!(
            r#"{"event":"init","conversation_id":"c-1","init":{}}"#,
            "\n",
            r#"{"event":"result","result":{"conversation_id":"c-1","status":"ERROR","error":{"message":"authentication required"}}}"#,
            "\n",
        );
        assert_eq!(
            parse_output(false, bad.as_bytes(), b""),
            (Some("authentication required".into()), Some("c-1".into()))
        );
        // Prejudging results: `init` event is not considered a result, session id remains.
        let cut = b"{\"event\":\"init\",\"conversation_id\":\"c-2\"}\n";
        assert_eq!(
            parse_output(false, cut, b""),
            (Some("Unknown error".into()), Some("c-2".into()))
        );
        assert_eq!(final_reply(cut), None);
    }

    #[test]
    fn command_denial_hides_credentials_and_preserves_session() {
        let error = "user denied permission to run command: GH_TOKEN=secret gh issue create";
        let result = json!({"conversation_id":"c-1", "status":"ERROR", "error":error});
        let (message, session) = parse_output(false, result.to_string().as_bytes(), b"");
        assert_eq!(session.as_deref(), Some("c-1"));
        let message = message.unwrap();
        assert!(message.contains("GitHub issue creation"));
        assert!(!message.contains("secret"));
        assert!(!message.contains("user denied"));
        assert_eq!(parse_output(false, b"", error.as_bytes()).0, Some(message));
    }

    #[test]
    fn parses_agy_envelope() {
        let ok = br#"{"conversation_id":"c-9","status":"SUCCESS","response":"done"}"#;
        assert_eq!(parse_output(true, ok, b""), (None, Some("c-9".into())));
        let bad = br#"{"conversation_id":"c-9","status":"ERROR","error":{"message":"authentication required"}}"#;
        assert_eq!(
            parse_output(false, bad, b""),
            (Some("authentication required".into()), Some("c-9".into()))
        );
        let bad_str = br#"{"status":"ERROR","error":"quota exceeded"}"#;
        assert_eq!(
            parse_output(false, bad_str, b"").0.as_deref(),
            Some("quota exceeded")
        );
        let bad_status = br#"{"conversation_id":"c-10","status":"FAILED"}"#;
        assert_eq!(
            parse_output(false, bad_status, b""),
            (Some("agy returned FAILED".into()), Some("c-10".into()))
        );
        assert_eq!(
            parse_output(false, b"", b"  \nagy failed to start\n"),
            (Some("agy failed to start".into()), None)
        );
        // JSON is multi-line, with logs before and after.
        let pretty = b"loading tools...\n{\n  \"conversation_id\": \"c-11\",\n  \"status\": \"SUCCESS\"\n}\nsaved log to agy.log\n";
        assert_eq!(parse_output(true, pretty, b""), (None, Some("c-11".into())));
        // The other object in the end line is not considered a result.
        let other =
            b"{\"conversation_id\":\"c-12\",\"status\":\"SUCCESS\"}\n{\"event\":\"telemetry\"}\n";
        assert_eq!(parse_output(true, other, b""), (None, Some("c-12".into())));
    }

    #[test]
    fn build_command_antigravity_modes_and_missing_cli() {
        let dir = tempfile::tempdir().unwrap();
        let mut job = AgentJob {
            member_id: 1,
            room_id: 1,
            room_code: "abcd".into(),
            flow: "roles".into(),
            key: "mk_123".into(),
            label: "Antigravity 1".into(),
            role: "Designer".into(),
            labels: Vec::new(),
            is_master: false,
            provider: Provider::Antigravity,
            model: Some("gemini-3.5-pro".into()),
            effort: Some("xhigh".into()),
            session: Some("conv-1".into()),
            folder: dir.path().to_path_buf(),
            mode: "review".into(),
            permission_mode: None,
            can_write: true,
            turn_rules: Vec::new(),
            claude_rules: Vec::new(),
        };
        let missing = AgentEngine {
            claude: None,
            antigravity: None,
            codex: None,
            claude_mcp: dir.path().join("mcp.json"),
            timeout: Duration::from_secs(30),
        };
        let err = build_command(&job, &missing).unwrap_err().to_string();
        assert!(err.contains("agy"), "{err}");

        let eng = AgentEngine {
            claude: None,
            antigravity: Some(PathBuf::from("agy")),
            codex: None,
            claude_mcp: dir.path().join("mcp.json"),
            timeout: Duration::from_secs(30),
        };
        let cmd = build_command(&job, &eng).unwrap();
        let args: Vec<String> = cmd
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(
            args.windows(2)
                .any(|w| w == ["--output-format", "stream-json"])
        );
        assert!(args.windows(2).any(|w| w == ["--mode", "accept-edits"]));
        assert!(args.windows(2).any(|w| w == ["--print-timeout", "30s"]));
        assert!(args.windows(2).any(|w| w == ["--model", "gemini-3.5-pro"]));
        assert!(args.windows(2).any(|w| w == ["--effort", "xhigh"]));
        assert!(args.windows(2).any(|w| w == ["--conversation", "conv-1"]));
        assert!(!args.iter().any(|a| a == "--dangerously-skip-permissions"));

        job.mode = "auto".into();
        let cmd_auto = build_command(&job, &eng).unwrap();
        let args_auto: Vec<String> = cmd_auto
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(
            args_auto
                .windows(2)
                .any(|w| w == ["--mode", "accept-edits"])
        );
        assert!(!args_auto.windows(2).any(|w| w == ["--mode", "auto"]));
        assert!(
            args_auto
                .iter()
                .any(|a| a == "--dangerously-skip-permissions")
        );

        job.permission_mode = Some(RoomPermissionMode::Auto);
        for (writer, session) in [(true, None), (false, Some("conv-1".to_owned()))] {
            job.can_write = writer;
            job.session = session;
            let command = build_command(&job, &eng).unwrap();
            let args: Vec<_> = command.as_std().get_args().collect();
            assert!(
                args.windows(2)
                    .any(|pair| pair == ["--mode", "accept-edits"])
            );
            assert!(args.contains(&std::ffi::OsStr::new("--sandbox")));
            assert!(!args.contains(&std::ffi::OsStr::new("--dangerously-skip-permissions")));
            assert_eq!(
                args.windows(2)
                    .any(|pair| pair == ["--conversation", "conv-1"]),
                job.session.is_some(),
            );
            let settings = args
                .windows(2)
                .find(|pair| pair[0] == "--settings")
                .unwrap();
            let settings: Value = serde_json::from_str(settings[1].to_str().unwrap()).unwrap();
            let deny = settings["permissions"]["deny"].as_array().unwrap();
            let sandboxed = writer && cfg!(windows);
            assert_eq!(deny.contains(&json!("command(*)")), !sandboxed);
            assert_eq!(
                settings["toolPermission"],
                if sandboxed {
                    "proceed-in-sandbox"
                } else {
                    "request-review"
                }
            );
            assert!(deny.contains(&json!("execute_url(*)")));
            assert_eq!(deny.contains(&json!("write_file(*)")), !writer);
            assert_eq!(settings["allowNonWorkspaceAccess"], false);
        }
        job.can_write = true;

        job.permission_mode = Some(RoomPermissionMode::FullAccess);
        for session in [None, Some("conv-1".to_owned())] {
            job.session = session;
            let command = build_command(&job, &eng).unwrap();
            let args: Vec<_> = command.as_std().get_args().collect();
            assert!(
                args.windows(2)
                    .any(|pair| pair == ["--settings", r#"{"toolPermission":"always-proceed"}"#])
            );
            assert_eq!(
                args.windows(2)
                    .any(|pair| pair == ["--conversation", "conv-1"]),
                job.session.is_some()
            );
        }
        job.session = Some("isolated:conv-1".into());
        assert!(build_command(&job, &eng).is_err());
        job.session = None;
        job.can_write = false;
        assert!(build_command(&job, &eng).is_err());

        job.permission_mode = Some(RoomPermissionMode::Manual);
        let error = build_command(&job, &eng).unwrap_err();
        assert!(error.to_string().contains("requires an isolated worker"));
    }
}
