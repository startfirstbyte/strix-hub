use super::*;
use crate::{
    agents::{Provider, TempMcpConfig, turn_mcp_path},
    hub::Hub,
};
use serde_json::json;
use std::time::Duration;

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
        key: "mk_3".into(),
        label: "Claude Code 1".into(),
        labels: Vec::new(),
        is_master: false,
        provider: Provider::Claude,
        model: None,
        effort: None,
        session: session.map(String::from),
        folder: dir.to_path_buf(),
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
fn an_answer_run_can_only_read_and_saves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    let job = crate::agents::answer::tests::job(dir.path(), Provider::Claude);

    let args = args_of(&answer_command_in(&job, &engine_in(dir.path()), Some(&projects)).unwrap());

    let after = |flag: &str| {
        let at = args.iter().position(|a| a == flag).expect(flag);
        args[at + 1].clone()
    };
    assert_eq!(after("--tools"), "Read,Grep,Glob");
    assert_eq!(after("--permission-mode"), "default");
    for flag in [
        "--restricted",
        "--strict-mcp-config",
        "--no-session-persistence",
    ] {
        assert!(args.iter().any(|a| a == flag), "{flag}: {args:?}");
    }
    for flag in [
        "--mcp-config",
        "--permission-prompt-tool",
        "--allowedTools",
        "--resume",
        "--session-id",
    ] {
        assert!(!args.iter().any(|a| a == flag), "{flag}: {args:?}");
    }
}

#[test]
fn labels_read_turn_exposes_only_read_tools_in_each_base_mode() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    let mut job = job_in(dir.path(), None);
    job.turn_access = Some(crate::agents::TurnAccess::Read);
    job.can_write = false;
    job.mode = "auto".into();
    job.claude_rules = vec!["Bash(git diff *)".into(), "Write(.strix/**)".into()];
    for mode in [None, Some(RoomPermissionMode::Auto)] {
        job.permission_mode = mode;
        let args = args_of(
            &build_command_in(&job, &engine_in(dir.path()), Some(&projects), test_mcp()).unwrap(),
        );
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--tools", "Read,Grep,Glob"])
        );
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--permission-mode", "default"])
        );
        assert!(args.iter().any(|arg| arg == "--restricted"));
        assert!(job.claude_rules.iter().all(|rule| !args.contains(rule)));
    }
}

#[test]
fn new_session_starts_with_session_id() {
    let dir = tempfile::tempdir().unwrap();
    let projects = dir.path().join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    let eng = engine_in(dir.path());
    // There is no session: new UUID is born for `--session-id`, not `--resume`.
    let args = args_of(
        &build_command_in(&job_in(dir.path(), None), &eng, Some(&projects), test_mcp()).unwrap(),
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
    let args =
        args_of(&build_command_in(&job_in(dir.path(), Some(id)), &eng, None, test_mcp()).unwrap());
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
        (RoomPermissionMode::FullAccess, "auto"),
    ] {
        job.permission_mode = Some(mode);
        let args = args_of(&build_command_in(&job, &eng, Some(&projects), test_mcp()).unwrap());
        assert!(args.windows(2).any(|pair| pair == ["--resume", id]));
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--permission-mode", cli_mode])
        );
        if mode == RoomPermissionMode::FullAccess {
            assert!(!args.iter().any(|arg| arg == "--restricted"));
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
    assert!(args.windows(2).any(|pair| pair
        == [
            "--tools",
            "Read,Grep,Glob,Edit,Write,MultiEdit,NotebookEdit,Bash,PowerShell,WebFetch,WebSearch,Agent"
        ]));
    let settings = args
        .windows(2)
        .find(|pair| pair[0] == "--settings")
        .unwrap();
    let settings: Value = serde_json::from_str(&settings[1]).unwrap();
    // Exact equality keeps `Agent` out of the "ask" list.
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
    let cut = b"{\"type\":\"system\",\"subtype\":\"init\"}\n{\"type\":\"result\",\"is_error\":fal";
    assert_eq!(final_reply(cut), None);
    assert!(parse_denials(cut).is_empty());
    let (e, s) = parse_output(false, cut, b"claude: killed\n");
    assert_eq!((e.as_deref(), s), (Some("claude: killed"), None));
    let (e, _) = parse_output(false, cut, b"");
    assert!(e.is_some_and(|m| m.starts_with("{\"type\":\"result\"")));
    // The error is not `result` but `errors` array.
    let max_turns =
        br#"{"type":"result","is_error":true,"subtype":"error_max_turns","errors":["het luot"]}"#;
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
    let hub = Hub::new(crate::db::open_in_memory().unwrap());
    let room = hub
        .create_room("", "ndjson", Some(dir.path().to_str().unwrap()), "review")
        .unwrap();
    let id = hub
        .launch_test_agent(&room.code, Provider::Claude, &["Code"])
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
        key: "mk_7".into(),
        label: "Claude Code 1".into(),
        labels: Vec::new(),
        is_master: false,
        provider: Provider::Claude,
        model: None,
        effort: None,
        session: None,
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
    let wait = crate::permissions::MCP_CALL_BUDGET.as_millis();
    for name in [
        "MCP_TOOL_TIMEOUT",
        "CLAUDE_CODE_MCP_TOOL_IDLE_TIMEOUT",
        "CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS",
    ] {
        let v: u128 = env
            .iter()
            .find(|(k, _)| k == name)
            .unwrap()
            .1
            .parse()
            .unwrap();
        assert_eq!(v, wait, "{name}");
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
        key: "mk_123".into(),
        label: "Claude Code 1".into(),
        labels: Vec::new(),
        is_master: false,
        provider: Provider::Claude,
        model: None,
        effort: None,
        session: Some("11111111-1111-4111-8111-111111111111".into()),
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
    job.permission_mode = None;
    for can_write in [false, true] {
        job.can_write = can_write;
        let args = args_of(&build_command_in(&job, &eng, Some(dir.path()), test_mcp()).unwrap());
        assert_eq!(args.iter().any(|arg| arg == "Edit(src/ui.txt)"), can_write,);
    }
}

#[test]
fn full_access_requires_a_writer_even_before_cli_lookup() {
    let dir = tempfile::tempdir().unwrap();
    let mut job = job_in(dir.path(), None);
    job.permission_mode = Some(RoomPermissionMode::FullAccess);
    job.can_write = false;
    let mut eng = engine_in(dir.path());
    eng.claude = None;
    let err = build_command_in(&job, &eng, None, test_mcp()).unwrap_err();
    assert_eq!(err.to_string(), "Full access requires a writer");
}
