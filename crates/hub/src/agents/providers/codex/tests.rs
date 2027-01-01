#[cfg(windows)]
#[test]
fn windows_prefers_codex_desktop_and_falls_back_to_npm() {
    let dir = tempfile::tempdir().unwrap();
    let desktop = dir.path().join("Programs/OpenAI/Codex/bin/codex.exe");
    let npm = dir.path().join("npm/codex.cmd");
    let releases = dir.path().join(".codex/packages/standalone/releases");
    let resolve = || {
        super::find_installed_cli(
            Some(dir.path().to_owned()),
            Some(releases.clone()),
            vec![npm.parent().unwrap().to_owned()],
        )
    };
    std::fs::create_dir_all(npm.parent().unwrap()).unwrap();
    std::fs::write(&npm, b"").unwrap();
    assert_eq!(resolve().as_ref(), Some(&npm));
    let arch = std::env::consts::ARCH;
    let standalone = releases.join(format!("0.177.3-{arch}-pc-windows-msvc/bin/codex.exe"));
    std::fs::create_dir_all(standalone.parent().unwrap()).unwrap();
    std::fs::write(&standalone, b"").unwrap();
    // npm version unknown: the standalone release wins.
    assert_eq!(resolve().as_ref(), Some(&standalone));
    let manifest = dir
        .path()
        .join("npm/node_modules/@openai/codex/package.json");
    std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
    // An older, equal or pre-release npm install does not shadow the standalone release.
    for version in ["0.175.0", "0.177.3", "0.180.0-alpha.1"] {
        std::fs::write(&manifest, format!(r#"{{"version":"{version}"}}"#)).unwrap();
        assert_eq!(resolve().as_ref(), Some(&standalone), "npm {version}");
    }
    // A newer npm install beats a leftover older standalone release.
    std::fs::write(&manifest, br#"{"version":"0.180.0"}"#).unwrap();
    assert_eq!(resolve().as_ref(), Some(&npm));
    std::fs::create_dir_all(desktop.parent().unwrap()).unwrap();
    std::fs::write(&desktop, b"").unwrap();
    assert_eq!(resolve(), Some(desktop));
}

#[test]
fn standalone_release_picks_the_highest_version_with_a_binary() {
    let dir = tempfile::tempdir().unwrap();
    let releases = dir.path().join("releases");
    let name = if cfg!(windows) { "codex.exe" } else { "codex" };
    let arch = std::env::consts::ARCH;
    let target = format!("{arch}-pc-windows-msvc");
    let other_arch = if arch == "aarch64" {
        "x86_64"
    } else {
        "aarch64"
    };
    for version in ["0.9.0", "0.177.1", "0.177.3", "0.175.0"] {
        let bin = releases.join(format!("{version}-{target}")).join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join(name), b"").unwrap();
    }
    // A folder without a binary and a non-version name are skipped.
    std::fs::create_dir_all(releases.join(format!("0.999.0-{target}/bin"))).unwrap();
    std::fs::create_dir_all(releases.join("junk-x/bin")).unwrap();
    std::fs::write(releases.join("junk-x/bin").join(name), b"").unwrap();
    // Pre-releases with a binary are not picked over the stable release.
    for pre in ["0.180.0-alpha.1", "0.180.0-rc1"] {
        let bin = releases.join(format!("{pre}-{target}")).join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join(name), b"").unwrap();
    }
    // A newer build for another architecture cannot run here, so it is skipped.
    let foreign = releases.join(format!("0.190.0-{other_arch}-pc-windows-msvc/bin"));
    std::fs::create_dir_all(&foreign).unwrap();
    std::fs::write(foreign.join(name), b"").unwrap();
    // Numeric comparison: 0.9.0 < 0.177.x; 0.999.0 has no binary, so 0.177.3 wins.
    assert_eq!(
        super::newest_release_cli(&releases),
        Some((
            vec![0, 177, 3],
            releases.join(format!("0.177.3-{target}/bin")).join(name)
        ))
    );
    assert_eq!(super::newest_release_cli(&dir.path().join("missing")), None);
}

#[test]
fn visible_models_preserves_cli_order_and_skips_hidden_or_invalid_entries() {
    let cache = br#"{"models":[
            {"slug":"b","visibility":"list"},{"slug":"hidden","visibility":"hide"},
            {"slug":"a","visibility":"list"},{"slug":"b","visibility":"list"},
            {"visibility":"list"},{"slug":"default","visibility":"list"}
        ]}"#;
    assert_eq!(super::visible_models(cache), ["b", "a"]);
    assert!(super::visible_models(b"{").is_empty());
}

use super::*;

#[test]
fn auto_requires_unmanaged_configuration_and_read_only_uses_only_strix_mcp() {
    let local = json!({"requirements":null});
    let config = json!({"config":{"mcp_servers":{
        "strix":{"enabled":true},
        "disabled":{"enabled":false}
    }}});
    assert_eq!(
        validate_restricted_profile(&local, &config, false).unwrap(),
        Vec::<String>::new()
    );
    assert!(
        validate_restricted_profile(
            &json!({"requirements":{"featureRequirements":{"hooks":true}}}),
            &config,
            true
        )
        .is_err()
    );
    assert!(validate_restricted_profile(&json!({}), &config, true).is_err());
    assert!(validate_restricted_profile(&local, &json!({"config": {}}), true).is_err());
    assert!(
        validate_restricted_profile(&local, &json!({"config": {"mcp_servers": {}}}), true).is_err()
    );
    let external = json!({"config":{"mcp_servers":{
        "strix":{"enabled":true},
        "workspace-tools":{"command":"helper"}
    }}});
    assert_eq!(
        validate_restricted_profile(&local, &external, true).unwrap(),
        Vec::<String>::new()
    );
    assert_eq!(
        validate_restricted_profile(&local, &external, false).unwrap(),
        ["workspace-tools"]
    );
}

/// Opens a read-only thread against a stand-in app server whose project has an MCP server,
/// which the server reports as `status` once the thread runs.
async fn open_read_only_thread(session: Option<&str>, status: &str) -> Result<Value> {
    let dir = tempfile::tempdir().unwrap();
    let (_hub, mut job, _) = fixture(dir.path());
    job.permission_mode = Some(RoomPermissionMode::Auto);
    job.turn_access = Some(crate::agents::TurnAccess::Read);
    job.can_write = false;
    job.session = session.map(String::from);
    let (client, server) = tokio::io::duplex(32 * 1024);
    let (read, write) = tokio::io::split(client);
    let mut client = Rpc::from_streams(write, read);
    let (read, write) = tokio::io::split(server);
    let mut server = Rpc::from_streams(write, read);
    let provider = async {
        let mut thread = Value::Null;
        loop {
            let Ok(request) = server.recv().await else {
                return thread;
            };
            let result = match request["method"].as_str().unwrap() {
                "initialize" => json!({}),
                "initialized" => continue,
                "configRequirements/read" => json!({"requirements":null}),
                "config/read" => json!({"config":{"mcp_servers":{"strix":{},"codegraph":{}}}}),
                "thread/start" | "thread/resume" => {
                    thread = request.clone();
                    json!({
                        "thread":{"id":"thread-1"},"approvalPolicy":"never",
                        "approvalsReviewer":"user",
                        "sandbox":{"type":"readOnly","networkAccess":false},
                    })
                }
                "mcpServerStatus/list" => {
                    assert_eq!(request["params"]["threadId"], "thread-1");
                    json!({"data":[
                        {"name":"strix","runtimeStatus":"connected"},
                        {"name":"codegraph","runtimeStatus":status},
                    ],"nextCursor":null})
                }
                other => panic!("Unexpected request {other}"),
            };
            server.reply(&request["id"], result).await.unwrap();
        }
    };
    let opened = async move {
        let opened = open_review_thread(&job, &mut client).await;
        drop(client);
        opened
    };
    let (opened, thread) = tokio::join!(opened, provider);
    opened.map(|_| thread)
}

#[tokio::test]
async fn a_read_only_thread_switches_off_the_projects_mcp_servers() {
    for (session, method) in [(None, "thread/start"), (Some("thread-1"), "thread/resume")] {
        let thread = open_read_only_thread(session, "disabled").await.unwrap();
        assert_eq!(thread["method"], method);
        assert_eq!(
            thread["params"]["config"],
            json!({"mcp_servers.codegraph.enabled":false})
        );
    }
}

#[tokio::test]
async fn a_read_only_thread_stops_when_an_mcp_server_stays_on() {
    let error = open_read_only_thread(None, "connected").await.unwrap_err();
    assert!(error.to_string().contains("did not switch off"));
}

#[test]
fn review_thread_rejects_a_policy_mismatch() {
    let read_only = json!({
        "approvalPolicy":"never",
        "approvalsReviewer":"user",
        "sandbox":{"type":"readOnly","networkAccess":false},
    });
    assert!(validate_review_policy(&read_only, "never", false, "user").is_ok());
    assert!(validate_review_policy(&read_only, "on-request", false, "user").is_err());
    assert!(validate_review_policy(&read_only, "never", true, "user").is_err());
    let mut delegated = read_only;
    delegated["approvalsReviewer"] = json!("auto_review");
    assert!(validate_review_policy(&delegated, "never", false, "user").is_err());

    let mut auto = json!({
        "approvalPolicy":"on-request",
        "approvalsReviewer":"auto_review",
        "sandbox":{"type":"workspaceWrite","networkAccess":false},
    });
    assert!(validate_review_policy(&auto, "on-request", true, "auto_review").is_ok());
    auto["sandbox"]["networkAccess"] = json!(true);
    assert!(validate_review_policy(&auto, "on-request", true, "auto_review").is_err());
    auto["sandbox"]["networkAccess"] = json!(false);
    auto["approvalsReviewer"] = json!("user");
    assert!(validate_review_policy(&auto, "on-request", true, "auto_review").is_err());
    auto["approvalsReviewer"] = Value::Null;
    assert!(validate_review_policy(&auto, "on-request", true, "auto_review").is_err());
}
use crate::{
    agents::Provider,
    hub::{Hub, NewRoomProvider},
    runner,
};
use tokio_util::sync::CancellationToken;

fn fixture(dir: &Path) -> (Hub, AgentJob, AgentEngine) {
    let hub = Hub::new(crate::db::open_in_memory().unwrap());
    let room = hub
        .create_room("", "Codex", Some(dir.to_str().unwrap()), "review")
        .unwrap();
    hub.conn()
        .execute(
            "UPDATE rooms SET permission_mode = NULL WHERE id = ?1",
            [room.id],
        )
        .unwrap();
    let code_label = hub
        .list_labels()
        .unwrap()
        .into_iter()
        .find(|l| l.name == "Code")
        .unwrap()
        .id;
    let id = hub
        .launch_labels_agent(
            &room.code,
            Provider::Codex,
            &[code_label],
            None,
            Some("high"),
        )
        .unwrap();
    let job = hub.agent_job(id).unwrap().unwrap();
    let mcp = dir.join("mcp.json");
    runner::write_mcp_config(&mcp, 7777, "test-token").unwrap();
    let eng = AgentEngine {
        claude: None,
        antigravity: None,
        codex: Some("codex".into()),
        claude_mcp: mcp,
        timeout: Duration::from_secs(20),
    };
    (hub, job, eng)
}

#[test]
fn approval_cards_identify_operations_and_working_directory() {
    let dir = tempfile::tempdir().unwrap();
    let (_hub, job, _) = fixture(dir.path());
    std::fs::create_dir(dir.path().join("client")).unwrap();
    let changes = std::collections::HashMap::from([(
        "edit".to_owned(),
        json!([
            {"path":"a","kind":{"type":"add"},"diff":"new"},
            {"path":"b","kind":{"type":"delete"},"diff":"old"},
            {"path":"c","kind":{"type":"update","move_path":null},"diff":"patch"},
            {"path":"d","kind":{"type":"update","move_path":"e"},"diff":""}
        ]),
    )]);
    let (_, summary, _) = codex_approval(
        "item/fileChange/requestApproval",
        &json!({"itemId":"edit"}),
        &changes,
        &job,
    )
    .unwrap();
    assert_eq!(
        summary,
        "Add a\nnew\n\nDelete b\nold\n\nUpdate c\npatch\n\nMove d → e\n"
    );
    let (_, command, reason) = codex_approval(
        "item/commandExecution/requestApproval",
        &json!({"cwd":"client","command":"npm test","reason":"Check UI"}),
        &changes,
        &job,
    )
    .unwrap();
    assert_eq!(command, "npm test");
    assert_eq!(
        reason.as_deref(),
        Some("Working directory: client\nCheck UI")
    );
}

#[test]
fn labels_read_turn_never_requests_escalation_in_any_base_mode() {
    let dir = tempfile::tempdir().unwrap();
    let (_hub, mut job, _) = fixture(dir.path());
    job.turn_access = Some(crate::agents::TurnAccess::Read);
    job.can_write = false;
    for mode in [None, Some(RoomPermissionMode::Auto)] {
        job.permission_mode = mode;
        assert!(restricted_profile(&job));
        let (_, params, approval, writable) = review_thread_params(&job);
        assert_eq!(params["sandbox"], "read-only");
        assert_eq!(approval, "never");
        assert!(!writable);
        assert!(
            codex_approval(
                "item/commandExecution/requestApproval",
                &json!({"command":"touch untouched.txt","cwd":dir.path()}),
                &Default::default(),
                &job
            )
            .is_none()
        );
    }
}

#[test]
fn review_grants_are_recomputed_on_start_and_resume() {
    let dir = tempfile::tempdir().unwrap();
    let (_hub, mut job, _) = fixture(dir.path());
    for mode in [None, Some(RoomPermissionMode::Auto)] {
        job.permission_mode = mode;
        for session in [None, Some("thread-123".to_string())] {
            job.session = session;
            for grant in [false, true, false] {
                job.can_write = grant;
                let (method, params, approval, writable) = review_thread_params(&job);
                assert_eq!(method == "thread/resume", job.session.is_some());
                assert_eq!(writable, grant);
                if mode == Some(RoomPermissionMode::Auto) && !grant {
                    assert_eq!(approval, "never");
                }
                assert_eq!(
                    params["sandbox"],
                    if writable {
                        "workspace-write"
                    } else {
                        "read-only"
                    }
                );
            }
        }
    }
}

#[test]
fn every_turn_calls_strix_tools_outside_exec() {
    let dir = tempfile::tempdir().unwrap();
    let (_hub, mut job, eng) = fixture(dir.path());
    for can_write in [false, true] {
        job.can_write = can_write;
        for mode in [None, Some(RoomPermissionMode::Auto)] {
            job.permission_mode = mode;
            for session in [None, Some("thread-123".to_owned())] {
                job.session = session;
                for cmd in [
                    build_command(&job, &eng).unwrap(),
                    review_command(&job, &eng).unwrap(),
                ] {
                    let args: Vec<_> = cmd.as_std().get_args().collect();
                    assert!(
                        args.windows(2).any(|pair| pair
                            == [
                                "-c",
                                r#"features.code_mode.direct_only_tool_namespaces=["mcp__strix"]"#
                            ]),
                        "{args:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn commands_resume_exact_thread_and_keep_token_out_of_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let (_hub, mut job, eng) = fixture(dir.path());
    assert_eq!(job.provider, Provider::Codex);
    assert!(job.session.is_none());
    for can_write in [false, true] {
        job.can_write = can_write;
        for session in [None, Some("thread-123".to_string())] {
            job.session = session;
            job.model = Some("custom-model".into());
            let cmd = build_command(&job, &eng).unwrap();
            let args: Vec<_> = cmd
                .as_std()
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect();
            assert_eq!(args[0], "exec");
            assert_eq!(args.last().unwrap(), "-");
            assert_eq!(args.contains(&"resume".into()), job.session.is_some());
            if job.session.is_some() {
                assert_eq!(&args[1..3], ["resume", "thread-123"]);
            }
            let sandbox = if can_write {
                "workspace-write"
            } else {
                "read-only"
            };
            assert!(args.contains(&format!("sandbox_mode=\"{sandbox}\"")));
            assert!(args.iter().any(|a| a.starts_with("mcp_servers.strix=")
                && a.contains("default_tools_approval_mode=\"approve\"")
                && a.ends_with(&format!(
                    ",tool_timeout_sec={}}}",
                    crate::permissions::MCP_CALL_BUDGET.as_secs()
                ))));
            assert!(args.contains(&"model_reasoning_effort=\"high\"".into()));
            assert!(args.windows(2).any(|w| w == ["--model", "custom-model"]));
            assert!(!args.join(" ").contains("test-token"));
            assert!(!args.iter().any(|a| a.contains("dangerously")));
            assert!(
                cmd.as_std().get_envs().any(|(k, v)| k == "STRIX_MCP_TOKEN"
                    && v == Some(std::ffi::OsStr::new("test-token")))
            );
            assert_eq!(cmd.as_std().get_current_dir(), Some(dir.path()));
        }
    }
    assert!(crate::agents::normalize_provider_opts(Provider::Codex, None, Some("max")).is_err());
    job.permission_mode = Some(RoomPermissionMode::FullAccess);
    for session in [None, Some("thread-123".to_owned())] {
        job.session = session;
        let cmd = build_command(&job, &eng).unwrap();
        let args: Vec<_> = cmd.as_std().get_args().collect();
        assert!(
            args.windows(2)
                .any(|w| w == ["--sandbox", "danger-full-access"])
        );
        assert_eq!(
            args.contains(&std::ffi::OsStr::new("resume")),
            job.session.is_some()
        );
    }
    job.can_write = false;
    assert!(build_command(&job, &eng).is_err());
}

#[test]
fn exec_turns_do_not_escalate_on_start_or_resume() {
    let dir = tempfile::tempdir().unwrap();
    let (_hub, mut job, eng) = fixture(dir.path());
    for (mode, can_write) in [(Some(RoomPermissionMode::Auto), false), (None, true)] {
        job.permission_mode = mode;
        job.can_write = can_write;
        for session in [None, Some("thread-123".to_owned())] {
            job.session = session;
            let cmd = build_command(&job, &eng).unwrap();
            let args: Vec<_> = cmd.as_std().get_args().collect();
            assert!(
                args.windows(2)
                    .any(|pair| pair == ["-c", "approval_policy=\"never\""])
            );
            assert!(
                !args
                    .iter()
                    .any(|arg| arg.to_string_lossy().contains("network_access=true"))
            );
            if mode.is_some() {
                assert!(
                    args.windows(2)
                        .any(|pair| pair == ["--sandbox", "read-only"])
                );
            }
        }
    }
}

#[tokio::test]
async fn fake_cli_turn_preserves_reply_session_and_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, job, mut eng) = fixture(dir.path());
    let hub = std::sync::Arc::new(hub);
    let output = concat!(
        "{\"type\":\"thread.started\",\"thread_id\":\"thread-123\"}\n",
        "{\"type\":\"item.completed\",\"item\":{\"id\":\"shell\",\"type\":\"command_execution\",\"command\":\"echo ok\"}}\n",
        "{\"type\":\"item.completed\",\"item\":{\"id\":\"reply\",\"type\":\"agent_message\",\"text\":\"Done\"}}\n",
        "{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":120,\"output_tokens\":5}}\n",
    );
    std::fs::write(dir.path().join("events.jsonl"), output).unwrap();
    #[cfg(windows)]
    let cli = {
        let cli = dir.path().join("fake-codex.cmd");
        std::fs::write(&cli, "@echo off\r\nif not \"%STRIX_MCP_TOKEN%\"==\"test-token\" exit /b 9\r\nif \"%2\"==\"resume\" (\r\n if not \"%3\"==\"thread-123\" exit /b 8\r\n echo resumed>\"%~dp0resumed\"\r\n)\r\ntype \"%~dp0events.jsonl\"\r\n").unwrap();
        cli
    };
    #[cfg(unix)]
    let cli = {
        use std::os::unix::fs::PermissionsExt;
        let cli = dir.path().join("fake-codex");
        std::fs::write(&cli, "#!/bin/sh\n[ \"$STRIX_MCP_TOKEN\" = test-token ] || exit 9\nif [ \"$2\" = resume ]; then\n[ \"$3\" = thread-123 ] || exit 8\ntouch resumed\nfi\ncat events.jsonl\n").unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        cli
    };
    eng.codex = Some(cli);
    for _ in 0..2 {
        let next = hub.agent_job(job.member_id).unwrap().unwrap();
        let reply = crate::agents::run_agent_turn(&hub, &eng, &next, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(reply.as_deref(), Some("Done"));
        assert_eq!(
            hub.agent_job(job.member_id)
                .unwrap()
                .unwrap()
                .session
                .as_deref(),
            Some("thread-123")
        );
    }
    assert!(dir.path().join("resumed").exists());
    hub.restart_agent(job.member_id).unwrap();
    assert!(
        hub.agent_job(job.member_id)
            .unwrap()
            .unwrap()
            .session
            .is_none()
    );
    std::fs::write(dir.path().join("events.jsonl"), "{\"type\":\"thread.started\",\"thread_id\":\"failed-thread\"}\n{\"type\":\"turn.failed\",\"error\":{\"message\":\"quota exceeded\"}}\n").unwrap();
    let next = hub.agent_job(job.member_id).unwrap().unwrap();
    let err = crate::agents::run_agent_turn(&hub, &eng, &next, CancellationToken::new())
        .await
        .unwrap_err();
    assert!(err.to_string().contains("quota exceeded"));
    assert_eq!(
        hub.agent_job(job.member_id)
            .unwrap()
            .unwrap()
            .session
            .as_deref(),
        Some("failed-thread")
    );
}

#[test]
fn a_cancelled_app_server_turn_does_not_undo_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, job, _) = fixture(dir.path());
    let completed = json!({"turn":{"status":"completed"}});
    let cancel = CancellationToken::new();
    ReviewTurn::default()
        .complete(&hub, &job, "thread-1", &completed, &cancel)
        .unwrap();
    assert_eq!(
        hub.saved_session(job.member_id).unwrap().as_deref(),
        Some("thread-1")
    );

    crate::lock_or_recover(&hub.agent_runs, "agent_runs").insert(job.member_id, cancel.clone());
    hub.restart_agent(job.member_id).unwrap();
    ReviewTurn::default()
        .complete(&hub, &job, "thread-1", &completed, &cancel)
        .unwrap();
    assert_eq!(hub.saved_session(job.member_id).unwrap(), None);
}

/// A killed sandbox cannot remove the empty folders it mounted over in the project.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_stopped_turn_removes_only_the_folders_its_sandbox_left() {
    use std::os::unix::fs::PermissionsExt;
    crate::keep_debug_callsites_enabled();
    let log = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .with_writer(log.reopen().unwrap())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let dir = tempfile::tempdir().unwrap();
    let (hub, mut job, mut eng) = fixture(dir.path());
    let hub = std::sync::Arc::new(hub);
    let project = dir.path().join("project");
    let cli = dir.path().join("fake-codex");
    let script = "#!/bin/sh\nmkdir -p .git .agents .codex .aws\ntouch .codex/config.toml ready\n[ -e finish ] && exit 1\nexec sleep 30\n";
    std::fs::write(&cli, script).unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    eng.codex = Some(cli);
    job.folder = project.clone();

    // (mode, whether the turn can write, whether it is stopped, folders that stay)
    let auto = Some(RoomPermissionMode::Auto);
    let all = vec![".agents", ".aws", ".codex", ".git"];
    for (mode, can_write, stopped, left) in [
        (None, true, true, vec![".aws", ".codex"]),
        (auto, true, true, vec![".aws", ".codex"]),
        (None, true, false, vec![".aws", ".codex"]),
        (None, false, true, all),
    ] {
        let case = format!("{mode:?}, can_write={can_write}, stopped={stopped}");
        // The user's own empty `.aws` was there before the turn.
        std::fs::create_dir_all(project.join(".aws")).unwrap();
        if !stopped {
            std::fs::write(project.join("finish"), "").unwrap();
        }
        job.permission_mode = mode;
        job.can_write = can_write;
        let cancel = CancellationToken::new();
        let stop_when_ready = async {
            while stopped && !project.join("ready").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            if stopped {
                cancel.cancel();
            }
        };
        let (result, ()) = tokio::join!(
            crate::agents::run_agent_turn(&hub, &eng, &job, cancel.clone()),
            stop_when_ready
        );
        assert!(result.is_err(), "{case}");
        let mut found: Vec<_> = std::fs::read_dir(&project)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.starts_with('.'))
            .collect();
        found.sort();
        assert_eq!(found, left, "{case}");
        std::fs::remove_dir_all(&project).unwrap();
    }

    let log = std::fs::read_to_string(log.path()).unwrap();
    let member = format!("member={}", job.member_id);
    let lines = |text: &str| -> Vec<&str> { log.lines().filter(|l| l.contains(text)).collect() };
    let removed = lines("Removed an empty folder of the Codex sandbox");
    let kept = lines("Kept a folder created during a Codex turn");
    assert_eq!((removed.len(), kept.len()), (6, 3), "{log}");
    for line in removed.iter().chain(&kept) {
        assert!(
            line.contains(&member) && line.contains("folder=Some("),
            "{line}"
        );
        assert!(!line.contains(project.to_str().unwrap()), "{line}");
    }
}

#[test]
fn codex_can_be_master_in_a_three_provider_room() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, _, _) = fixture(dir.path());
    let providers: Vec<_> = ["claude", "antigravity", "codex"]
        .iter()
        .map(|p| NewRoomProvider {
            provider: p.to_string(),
            master: *p == "codex",
            label_ids: vec![],
            model: None,
            effort: None,
        })
        .collect();
    let room = hub
        .create_labels_room(dir.path().to_str().unwrap(), &providers)
        .unwrap();
    let members = hub.members(&room.code).unwrap();
    assert_eq!(members.len(), 3);
    let codex = members.iter().find(|m| m.app == "codex").unwrap();
    let job = hub.agent_job(codex.id).unwrap().unwrap();
    assert!(job.is_master);
    assert!(!job.can_write);
    assert_eq!(job.label, "Codex");
    assert!(
        hub.request_permission(&job.key, "Bash", "git status", None)
            .unwrap_err()
            .to_string()
            .contains("Codex sandbox")
    );
    assert!(hub.permission_requests(&room.code).unwrap().is_empty());
    assert!(
        hub.launch_labels_agent(&room.code, Provider::Codex, &[], None, None)
            .is_err()
    );
    hub.post_user(&room.code, "@Codex check this").unwrap();
    assert!(hub.agents_with_work().unwrap().contains(&codex.id));
}
#[test]
fn session_size_is_the_last_model_call_in_the_rollout_file() {
    let dir = tempfile::tempdir().unwrap();
    let (_hub, mut job, _eng) = fixture(dir.path());
    let sessions = dir.path().join("sessions");
    let day = sessions.join("2026/12/11");
    std::fs::create_dir_all(&day).unwrap();
    let count = |total: i64, last: i64| {
        format!(
            "{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"total_token_usage\":{{\"input_tokens\":{total},\"output_tokens\":10}},\"last_token_usage\":{{\"input_tokens\":{last},\"output_tokens\":5}}}}}}}}\n"
        )
    };
    let former = day.join("rollout-2026-12-11T15-04-53-thread-1.jsonl");
    std::fs::write(&former, count(15856, 15856) + &count(33202, 17346)).unwrap();
    let mut cached = None;
    // `turn.completed` report the additional number: not in use.
    let started = b"{\"type\":\"thread.started\",\"thread_id\":\"thread-1\"}\n{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":33202,\"output_tokens\":10}}\n";
    assert_eq!(
        session_size_in(Some(&sessions), &job, started, &mut cached),
        Some(SessionSize::Exact(17351))
    );
    assert_eq!(cached.as_deref(), Some(former.as_path()));
    // Resume skip without `thread.started`: get the session ID of the shift.
    job.session = Some("thread-1".into());
    let later = sessions.join("2026/12/12/rollout-2026-12-12T15-04-53-thread-1.jsonl");
    std::fs::create_dir_all(later.parent().unwrap()).unwrap();
    std::fs::write(&later, count(50000, 18000)).unwrap();
    // There's a file with the same ID in the newer folder, but the file you found is still in use.
    assert_eq!(
        session_size_in(Some(&sessions), &job, b"", &mut cached),
        Some(SessionSize::Exact(17351))
    );
    std::fs::remove_file(former).unwrap();
    assert_eq!(
        session_size_in(Some(&sessions), &job, b"", &mut cached),
        Some(SessionSize::Exact(18005))
    );
    assert_eq!(cached.as_deref(), Some(later.as_path()));
    job.session = Some("missing".into());
    assert_eq!(
        session_size_in(
            Some(&sessions),
            &job,
            b"{\"type\":\"turn.completed\"}",
            &mut cached
        ),
        Some(SessionSize::Grew(AGY_TURN_TOKENS))
    );
    // Failure (e.g. exhaustion of quota) does not make the session bigger.
    assert_eq!(
        session_size_in(
            Some(&sessions),
            &job,
            b"{\"type\":\"turn.failed\"}",
            &mut cached
        ),
        None
    );
}

#[test]
fn parses_success_failure_and_truncated_streams() {
    let stream = b"{\"type\":\"thread.started\",\"thread_id\":\"thread-1\"}\n{\"type\":\"item.completed\",\"item\":{\"type\":\"agent_message\",\"text\":\"Done\"}}\n{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":120,\"output_tokens\":5}}\n";
    assert_eq!(
        parse_output(true, stream, b""),
        (None, Some("thread-1".into()))
    );
    assert_eq!(final_reply(stream).as_deref(), Some("Done"));
    assert!(parse_output(false, stream, b"exit failed").0.is_some());
    assert!(
        parse_output(true, b"{\"type\":\"turn.started\"}\n{", b"")
            .0
            .is_some()
    );
    assert_eq!(
        parse_output(
            true,
            b"{\"type\":\"turn.failed\",\"error\":{\"message\":\"quota\"}}",
            b""
        )
        .0
        .as_deref(),
        Some("quota")
    );
}

#[test]
fn only_the_windows_sandbox_is_taken_from_the_users_config() {
    for (config, sandbox) in [
        (
            "[windows]\nsandbox = \"elevated\" # set up\n",
            Some("elevated"),
        ),
        ("windows.sandbox = 'unelevated'\n", Some("unelevated")),
        (
            "sandbox = \"elevated\"\n[profiles.x]\nsandbox = \"elevated\"\n",
            None,
        ),
        ("[windows]\nsandbox = \"danger\\\" -c x=1\"\n", None),
        ("", None),
    ] {
        assert_eq!(windows_sandbox(config), sandbox, "{config}");
    }
}
