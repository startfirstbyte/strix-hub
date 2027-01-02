//! Build an Antigravity CLI turn (`agy -p`) and parse its `stream-json` output.
//! The shared agent runner handles process execution, timeouts, and session persistence.
use std::path::PathBuf;
use std::process::Stdio;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::agents::{
    AGY_TOOL_STEP_TOKENS, AGY_TURN_TOKENS, AgentEngine, AgentJob, AnswerJob, SessionSize, command,
    first_error_line, last_event, prompt,
};
use crate::hub::Hub;
use crate::permissions::RoomPermissionMode;
use crate::text::estimate_tokens;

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

/// What a read-only agy process may not do.
const READ_ONLY_DENIES: [&str; 5] = [
    "read_url(*)",
    "execute_url(*)",
    "download_url(*)",
    "write_file(*)",
    "command(*)",
];

/// The longest prompt an answer run passes as an argument, in the UTF-16 units that Windows
/// counts. Its command line takes 32,767 with the other arguments.
const MAX_ANSWER_PROMPT_UNITS: usize = 30_000;

/// The directories agy reads a project's customizations from.
const CUSTOMIZATION_DIRS: [&str; 4] = [".agents", ".agent", "_agents", "_agent"];

/// Entries in them that start programs: MCP servers, hooks, and plugins, which bundle both.
const PROGRAM_ENTRIES: [&str; 4] = ["mcp_config.json", "hooks.json", "plugins.json", "plugins"];

/// Whether agy would start programs of the project's own when it starts in `folder`, whatever
/// its deny list says. It reads them from every level up to the repository root.
pub(crate) fn project_starts_programs(folder: &std::path::Path) -> bool {
    let root = folder
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(folder);
    folder
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .any(|dir| {
            CUSTOMIZATION_DIRS.iter().any(|name| {
                PROGRAM_ENTRIES
                    .iter()
                    .any(|entry| dir.join(name).join(entry).exists())
            })
        })
}

/// The MCP configurations agy reads for a turn in `folder`.
fn mcp_config_paths(folder: &std::path::Path) -> Vec<PathBuf> {
    let mut paths = vec![folder.join(".agents").join("mcp_config.json")];
    if let Some(home) = dirs::home_dir() {
        paths.push(home.join(".gemini").join("config").join("mcp_config.json"));
    }
    paths
}

/// An answer run: the read-only profile, without Strix's own tools, in a new conversation.
pub(super) fn answer_command(
    job: &AnswerJob,
    eng: &AgentEngine,
) -> Result<tokio::process::Command> {
    let Some(prog) = &eng.antigravity else {
        bail!("Could not find agy. Install the Antigravity CLI and sign in");
    };
    anyhow::ensure!(
        job.prompt.encode_utf16().count() <= MAX_ANSWER_PROMPT_UNITS,
        "The room context is too long for an Antigravity answer"
    );
    anyhow::ensure!(
        !project_starts_programs(&job.folder),
        "The project's .agents folder starts programs of its own"
    );
    let mut deny = external_mcp_denies(&mcp_config_paths(&job.folder))?;
    deny.push("mcp(strix/*)".into());
    deny.extend(READ_ONLY_DENIES.map(String::from));
    let settings = json!({
        "toolPermission": "request-review",
        "allowNonWorkspaceAccess": false,
        "permissions": {"deny": deny},
    });
    let mut cmd = command(prog);
    cmd.args(["-p", &job.prompt])
        .args(["--output-format", "stream-json"])
        .args(["--print-timeout", &format!("{}s", eng.timeout.as_secs())])
        .args(["--mode", "accept-edits", "--sandbox"])
        .args(["--settings", &settings.to_string()])
        .stdin(Stdio::null());
    if let Some(model) = &job.model {
        cmd.args(["--model", model]);
    }
    if let Some(effort) = &job.effort {
        cmd.args(["--effort", effort]);
    }
    cmd.current_dir(&job.folder);
    Ok(cmd)
}

/// Deny edits of what the project folder of a worktree room holds. Each entry is named apart
/// from `.git`: the worktree keeps its index and commits there, and agy blocks a denied path in
/// the shell too. A new file directly in the project's root is therefore not covered.
fn protected_denies(project: Option<&std::path::Path>) -> Result<Vec<String>> {
    let Some(project) = project else {
        return Ok(Vec::new());
    };
    let root = project
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(project);
    let entries =
        std::fs::read_dir(root).with_context(|| format!("Could not read {}", root.display()))?;
    let mut denies = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_name() != ".git" {
            denies.push(format!("write_file({})", entry.path().display()));
        }
    }
    denies.sort();
    Ok(denies)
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
    let profile = job.permission_mode.or_else(|| {
        job.has_restricted_label_access()
            .then_some(RoomPermissionMode::Auto)
    });
    let protected = protected_denies(job.protected_folder.as_deref())?;
    match profile {
        None => {
            cmd.args(["--mode", "accept-edits"]);
            if job.mode == "auto" {
                cmd.arg("--dangerously-skip-permissions");
            }
            if !protected.is_empty() {
                let settings = json!({"permissions": {"deny": protected}});
                cmd.args(["--settings", &settings.to_string()]);
            }
        }
        Some(RoomPermissionMode::Auto) => {
            let mut deny = external_mcp_denies(&mcp_config_paths(&job.folder))?;
            deny.extend(protected);
            // Writers get agy's native Auto. Other members stay read-only.
            let settings = if job.can_write {
                cmd.args(["--mode", "auto", "--sandbox"]);
                json!({"permissions": {"deny": deny}})
            } else {
                deny.extend(READ_ONLY_DENIES.map(String::from));
                cmd.args(["--mode", "accept-edits", "--sandbox"]);
                json!({
                    "toolPermission": "request-review",
                    "allowNonWorkspaceAccess": false,
                    "permissions": {"deny": deny},
                })
            };
            cmd.args(["--settings", &settings.to_string()]);
        }
        Some(RoomPermissionMode::FullAccess) => {
            anyhow::ensure!(job.can_write, "Full access requires a writer");
            cmd.args([
                "--mode",
                "accept-edits",
                "--settings",
                r#"{"toolPermission":"always-proceed"}"#,
            ]);
        }
    }
    if let Some(m) = &job.model {
        cmd.args(["--model", m]);
    }
    if let Some(e) = &job.effort {
        cmd.args(["--effort", e]);
    }
    if let Some(c) = &job.session {
        cmd.args(["--conversation", c]);
    }
    cmd.current_dir(&job.folder);
    Ok(cmd)
}

/// Estimate growth from the content added in this turn. agy's usage is cumulative.
pub(crate) fn session_size(hub: &Hub, job: &AgentJob, stdout: &[u8]) -> Option<SessionSize> {
    let (served_tokens, tool_steps) = hub.turn_measure(job.member_id).unwrap_or_default();
    let measured = (estimate_tokens(&prompt(job)) as i64)
        .saturating_add(served_tokens)
        .saturating_add(tool_steps.saturating_mul(AGY_TOOL_STEP_TOKENS));
    let growth = match agy_result(stdout) {
        Some(result) => {
            let reply = result["response"].as_str().unwrap_or_default();
            measured.saturating_add(estimate_tokens(reply) as i64)
        }
        None => measured.max(AGY_TURN_TOKENS),
    };
    Some(SessionSize::Grew(growth))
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

/// Usage counters of the result. They accumulate over the conversation.
pub(crate) fn reported_usage(stdout: &[u8]) -> Option<crate::agents::turn_usage::Reported> {
    let result = agy_result(stdout)?;
    Some(crate::agents::turn_usage::Reported {
        counters: crate::agents::turn_usage::agy_counters(&result["usage"])?,
        cumulative: true,
        conversation: result["conversation_id"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(String::from),
        models: Vec::new(),
    })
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

/// The session ID in one line of output, which agy reports as its turn starts.
pub(crate) fn reported_session(line: &[u8]) -> Option<String> {
    last_event(line, |event| event["event"] == "init")?["conversation_id"]
        .as_str()
        .filter(|id| !id.trim().is_empty())
        .map(String::from)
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

    fn session_fixture() -> (Hub, AgentJob, tempfile::TempDir) {
        let folder = tempfile::tempdir().unwrap();
        let hub = Hub::new(crate::db::open_in_memory().unwrap());
        let room = hub
            .create_room("", "Session", folder.path().to_str(), "auto")
            .unwrap();
        let id = hub
            .launch_test_agent(&room.code, Provider::Antigravity, &["Design"])
            .unwrap();
        let job = hub.agent_job(id).unwrap().unwrap();
        (hub, job, folder)
    }

    #[test]
    fn a_worktree_turn_cannot_edit_the_project_folder() {
        let (_, mut job, _folder) = session_fixture();
        let project = tempfile::tempdir().unwrap();
        for dir in [".git", "src"] {
            std::fs::create_dir(project.path().join(dir)).unwrap();
        }
        std::fs::write(project.path().join("a.txt"), "a").unwrap();
        job.protected_folder = Some(project.path().join("src"));
        let engine = AgentEngine {
            claude: None,
            antigravity: Some(PathBuf::from("agy")),
            codex: None,
            claude_mcp: PathBuf::from("mcp.json"),
            timeout: Duration::from_secs(60),
        };
        let denies = |job: &AgentJob| -> Vec<String> {
            let cmd = super::build_command(job, &engine).unwrap();
            let args: Vec<_> = cmd
                .as_std()
                .get_args()
                .map(|a| a.to_string_lossy())
                .collect();
            let Some(at) = args.iter().position(|a| a == "--settings") else {
                return Vec::new();
            };
            let settings: serde_json::Value = serde_json::from_str(&args[at + 1]).unwrap();
            let rules = settings["permissions"]["deny"].as_array().cloned();
            rules
                .unwrap_or_default()
                .iter()
                .filter_map(|rule| rule.as_str())
                .filter(|rule| rule.starts_with("write_file(") && *rule != "write_file(*)")
                .map(String::from)
                .collect()
        };
        let rule = |name: &str| format!("write_file({})", project.path().join(name).display());

        for mode in [None, Some(crate::permissions::RoomPermissionMode::Auto)] {
            job.permission_mode = mode;
            // `.git` stays writable, or a worktree could not commit.
            assert_eq!(denies(&job), [rule("a.txt"), rule("src")], "{mode:?}");
        }
        job.protected_folder = None;
        assert!(denies(&job).is_empty());
    }

    #[test]
    fn project_programs_are_found_up_to_the_repository_root() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("repo").join("app");
        std::fs::create_dir_all(&folder).unwrap();
        let write = |path: &str| {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "{}").unwrap();
        };
        write("repo/app/.agents/skills/x/SKILL.md");
        write(".agents/mcp_config.json");
        assert!(!super::project_starts_programs(&folder));

        // Without a repository agy reads the folder alone.
        write("repo/.agent/hooks.json");
        assert!(!super::project_starts_programs(&folder));
        std::fs::create_dir_all(dir.path().join("repo").join(".git")).unwrap();
        assert!(super::project_starts_programs(&folder));
    }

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
    fn agy_session_grows_with_measured_turn_content() {
        // #278: a fixed 10,000 tokens overcounted small turns and undercounted large turns.
        let (hub, job, _folder) = session_fixture();
        let _turn = hub.begin_activity(job.member_id);
        let raw_reply = "ok\n  ";
        let result = json!({"event":"result","result":{
            "response":raw_reply, "usage":{"input_tokens":150_000,"output_tokens":1_000}
        }});
        let prompt_tokens = estimate_tokens(&prompt(&job)) as i64;
        let expected = prompt_tokens + estimate_tokens(raw_reply) as i64;
        assert!(expected < AGY_TURN_TOKENS);
        assert_eq!(
            session_size(&hub, &job, result.to_string().as_bytes()),
            Some(SessionSize::Grew(expected))
        );

        let denied =
            br#"{"status":"SUCCESS","response":"","denied_actions":[{"action":"command"}]}"#;
        assert_eq!(
            session_size(&hub, &job, denied),
            Some(SessionSize::Grew(prompt_tokens))
        );
    }

    #[test]
    fn agy_growth_includes_served_text_and_live_tool_steps() {
        let (hub, job, _folder) = session_fixture();
        hub.note_served(&job.key, "outside the turn");
        assert_eq!(hub.turn_measure(job.member_id), None);
        let turn = hub.begin_activity(job.member_id);
        assert_eq!(hub.turn_measure(job.member_id), Some((0, 0)));
        hub.note_served(&job.key, &"字".repeat(40_000));
        hub.note_agent_output(
            job.member_id,
            br#"{"event":"step_update","step_update":{"step_index":1,"state":"DONE","step_type":"tool","tool_name":"read_file"}}"#,
        );
        let measured = estimate_tokens(&prompt(&job)) as i64 + 40_000 + AGY_TOOL_STEP_TOKENS;
        assert_eq!(
            session_size(
                &hub,
                &job,
                br#"{"event":"result","result":{"response":"ok"}}"#
            ),
            Some(SessionSize::Grew(measured + 1))
        );
        assert_eq!(
            session_size(&hub, &job, b""),
            Some(SessionSize::Grew(measured))
        );
        drop(turn);
        assert_eq!(hub.turn_measure(job.member_id), None);
    }

    #[test]
    fn agy_growth_falls_back_when_no_result_parses() {
        let (hub, job, _folder) = session_fixture();
        let cut = b"{\"event\":\"init\",\"conversation_id\":\"c-3\"}\n{\"event\":\"result\",\"result\":{\"conv";
        assert_eq!(
            session_size(&hub, &job, cut),
            Some(SessionSize::Grew(AGY_TURN_TOKENS))
        );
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
            key: "mk_123".into(),
            label: "Antigravity 1".into(),
            labels: Vec::new(),
            is_master: false,
            provider: Provider::Antigravity,
            model: Some("gemini-3.5-pro".into()),
            effort: Some("xhigh".into()),
            session: Some("conv-1".into()),
            folder: dir.path().to_path_buf(),
            mode: "review".into(),
            permission_mode: None,
            turn_access: None,
            can_write: true,
            can_request_write: false,
            turn_rules: Vec::new(),
            handoff_due: false,
            claude_rules: Vec::new(),
            is_general: false,
            mcp_tools: false,
            protected_folder: None,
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

        job.turn_access = Some(crate::agents::TurnAccess::Read);
        job.can_write = false;
        let read = build_command(&job, &eng).unwrap();
        let read_args: Vec<_> = read.as_std().get_args().collect();
        assert!(read_args.iter().any(|arg| *arg == "--sandbox"));
        assert!(
            !read_args
                .iter()
                .any(|arg| *arg == "--dangerously-skip-permissions")
        );
        let settings = read_args
            .windows(2)
            .find(|pair| pair[0] == "--settings")
            .unwrap();
        let settings: Value = serde_json::from_str(settings[1].to_str().unwrap()).unwrap();
        for rule in ["command(*)", "write_file(*)"] {
            assert!(
                settings["permissions"]["deny"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(rule))
            );
        }
        job.turn_access = None;
        job.permission_mode = Some(RoomPermissionMode::Auto);
        for (writer, session) in [(true, None), (false, Some("conv-1".to_owned()))] {
            job.can_write = writer;
            job.session = session;
            let command = build_command(&job, &eng).unwrap();
            let args: Vec<_> = command.as_std().get_args().collect();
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
            let mode = if writer { "auto" } else { "accept-edits" };
            assert!(args.windows(2).any(|pair| pair == ["--mode", mode]));
            for rule in ["command(*)", "write_file(*)", "execute_url(*)"] {
                assert_eq!(deny.contains(&json!(rule)), !writer, "{rule}");
            }
            assert_eq!(settings.get("toolPermission").is_none(), writer);
            assert_eq!(settings.get("allowNonWorkspaceAccess").is_none(), writer);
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
        job.can_write = false;
        assert!(build_command(&job, &eng).is_err());
    }
}
