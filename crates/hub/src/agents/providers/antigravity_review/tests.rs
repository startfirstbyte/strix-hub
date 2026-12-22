use super::*;
use crate::agents::Provider;
use std::time::Duration;

#[cfg(windows)]
#[test]
fn isolated_review_requires_the_native_cli_and_powershell_with_a_profile() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("profile");
    let settings = home.join(".gemini/antigravity-cli");
    fs::create_dir_all(&settings).unwrap();
    fs::write(settings.join("antigravity-oauth-token"), "").unwrap();
    let native = root.path().join("agy.exe");
    let wrapper = root.path().join("agy.cmd");
    let powershell = root.path().join("pwsh.exe");
    for path in [&native, &wrapper, &powershell] {
        fs::write(path, "").unwrap();
    }
    let check = |executable: &Path, shell: Option<PathBuf>| {
        ReviewEnvironment::with_paths(Some(executable), shell, Some(home.clone()))
    };
    assert!(check(&native, Some(powershell.clone())).is_ok());
    assert!(check(&wrapper, Some(powershell)).is_err_and(|reason| reason.contains("agy.exe")));
    assert!(check(&native, None).is_err_and(|reason| reason.contains("PowerShell 7")));
}

#[tokio::test]
async fn isolated_context_respects_room_and_turn_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
    let room = hub
        .create_room("", "Context", dir.path().to_str(), "review")
        .unwrap();
    let member = hub
        .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
        .unwrap();
    let job = hub.agent_job(member).unwrap().unwrap();
    let upload = |code: &str, name: &str| hub.upload_user_file(code, name, None, b"notes").unwrap();
    let file = upload(&room.code, "brief.txt");
    let pending = upload(&room.code, "pending.txt");
    let other = hub
        .create_room("", "Other", dir.path().to_str(), "review")
        .unwrap();
    let foreign = upload(&other.code, "foreign.txt");
    hub.post_user_with_attachments(&other.code, "Other", &[foreign.id])
        .unwrap();
    let body = "long ".repeat(crate::hub::CONTEXT_BUDGET_TOKENS);
    let id = hub
        .post_user_with_attachments(&room.code, &body, &[file.id])
        .unwrap();
    let turn = hub.turn_start(member).unwrap();
    hub.begin_task_turn(member, &turn).unwrap();
    assert!(
        hub.preview_isolated_briefing(&job.key)
            .unwrap()
            .text
            .contains("messages omitted")
    );
    let later = upload(&room.code, "later.txt");
    let next = hub
        .post_user_with_attachments(&room.code, "Later", &[later.id])
        .unwrap();
    let ask = async |value: serde_json::Value| {
        let action = parse_action(&value.to_string()).unwrap();
        let ActionResult::NextPrompt(text) = handle_action(&hub, &job, action).await.unwrap()
        else {
            panic!("Expected context")
        };
        serde_json::from_str::<serde_json::Value>(&text).unwrap()
    };
    assert_eq!(
        ask(json!({"action":"read","path":file.path})).await,
        json!({"file":"notes"})
    );
    for path in [pending.path, foreign.path, later.path] {
        assert!(ask(json!({"action":"read","path":path})).await["error"].is_string());
    }
    assert!(project_file(dir.path(), &file.path).is_err());
    let full = ask(json!({"action":"history","message_id":id})).await;
    assert!(full["result"].as_str().unwrap().contains(&body));
    assert!(ask(json!({"action":"history","message_id":next})).await["error"].is_string());
    let page = ask(json!({"action":"history","after_id":id})).await;
    assert_eq!(page["result"], "No messages in this range.");
    assert!(hub.has_wake(member).unwrap());
}

#[tokio::test]
async fn isolated_read_only_can_discover_and_read_files_without_writing() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::create_dir(root.join(".git")).unwrap();
    fs::write(root.join("src/ui.txt"), "original").unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room("", "Read only", root.to_str(), "review")
        .unwrap();
    let member = hub
        .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
        .unwrap();
    let mut job = hub.agent_job(member).unwrap().unwrap();
    job.permission_mode = Some(RoomPermissionMode::Auto);
    job.can_write = false;
    for (action, expected) in [
        (
            json!({"action":"list"}),
            json!({"entries":[{"name":"src","directory":true}],"truncated":false}),
        ),
        (
            json!({"action":"list","path":"src","prefix":"ui"}),
            json!({"entries":[{"name":"ui.txt","directory":false}],"truncated":false}),
        ),
        (
            json!({"action":"read","path":"src/missing.txt"}),
            json!({"error":"File not found"}),
        ),
        (
            json!({"action":"read","path":"src/ui.txt"}),
            json!({"file":"original"}),
        ),
    ] {
        let ActionResult::NextPrompt(response) =
            handle_action(&hub, &job, parse_action(&action.to_string()).unwrap())
                .await
                .unwrap()
        else {
            panic!("Expected another discovery action");
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&response).unwrap(),
            expected
        );
    }

    let write = Request::Write {
        path: "src/ui.txt".into(),
        content: "changed".into(),
    };
    assert!(
        handle_action(&hub, &job, write)
            .await
            .is_err_and(|error| error.is::<Declined>())
    );
    job.can_write = true;
    job.permission_mode = Some(RoomPermissionMode::Auto);
    let command = Request::Command {
        script: "Write-Output blocked".into(),
    };
    assert!(
        handle_action(&hub, &job, command)
            .await
            .is_err_and(|error| error.is::<Declined>())
    );
    assert_eq!(
        fs::read_to_string(root.join("src/ui.txt")).unwrap(),
        "original"
    );
}

#[tokio::test]
async fn task_actions_use_the_active_members_authority() {
    use crate::hub::NewRoomProvider;
    let project = tempfile::tempdir().unwrap();
    let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
    let labels = hub.list_labels().unwrap();
    let provider = |name: &str, label: &str, master| NewRoomProvider {
        provider: name.into(),
        master,
        model: None,
        effort: None,
        label_ids: vec![labels.iter().find(|l| l.name == label).unwrap().id],
    };
    let room = hub
        .create_labels_room(
            project.path().to_str().unwrap(),
            &[
                provider("antigravity", "Planning", true),
                provider("codex", "Code", false),
            ],
        )
        .unwrap();
    let members = hub.members(&room.code).unwrap();
    let master = members.iter().find(|m| m.master).unwrap().id;
    let start = || {
        let turn = hub.turn_start(master).unwrap();
        hub.begin_task_turn(master, &turn).unwrap();
        hub.agent_job(master).unwrap().unwrap()
    };
    let job = start();
    assert!(!job.can_write);
    let delegate = || {
        parse_action(
            r#"{"action":"create_tasks","tasks":[
            {"label":"Code","ref":"a","title":"Implement","done_when":["Change is implemented"]},
            {"label":"Planning","title":"Review","after":["a"],"done_when":["Review findings are recorded"]}]}"#,
        )
        .unwrap()
    };
    let ActionResult::NextPrompt(response) = handle_action(&hub, &job, delegate()).await.unwrap()
    else {
        panic!()
    };
    assert!(response.contains("result"), "{response}");
    let tasks = &hub.room_tasks(&room.code).unwrap()[0].tasks;
    assert_eq!(tasks.len(), 2);
    let own = tasks.iter().find(|t| t.member_id == master).unwrap().id;
    let other = tasks.iter().find(|t| t.member_id != master).unwrap().id;
    let update = |id| {
        parse_action(
            &json!({"action":"update_task","task_id":id,"state":"blocked","note":"Missing input"})
                .to_string(),
        )
        .unwrap()
    };
    let ActionResult::NextPrompt(response) =
        handle_action(&hub, &job, update(other)).await.unwrap()
    else {
        panic!()
    };
    assert!(response.contains("error"));
    assert!(parse_action(r#"{"action":"create_tasks","tasks":[],"member_key":"other"}"#).is_err());
    hub.conn()
        .execute("UPDATE rooms SET permission_mode='manual'", [])
        .unwrap();
    let manual = start();
    let ActionResult::NextPrompt(response) =
        handle_action(&hub, &manual, update(own)).await.unwrap()
    else {
        panic!()
    };
    assert!(response.contains("result"), "{response}");
    assert!(
        hub.room_tasks(&room.code).unwrap()[0]
            .tasks
            .iter()
            .any(|t| t.id == own && t.state == "blocked")
    );
}

#[tokio::test]
async fn isolated_writes_validate_text_and_create_parents_only_after_approval() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
    let room = hub
        .create_room("", "Files", dir.path().to_str(), "review")
        .unwrap();
    let member = hub
        .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
        .unwrap();
    let nested = "src/features/profile/index.ts";
    let binary = dir.path().join("asset");
    for mode in ["auto", "accept_edits", "manual"] {
        hub.conn()
            .execute("UPDATE rooms SET permission_mode=?1", [mode])
            .unwrap();
        hub.begin_task_turn(member, &hub.turn_start(member).unwrap())
            .unwrap();
        let job = hub.agent_job(member).unwrap().unwrap();
        for bytes in [b"\x89PNG".as_slice(), b"a\0b", b"\xff"] {
            fs::write(&binary, bytes).unwrap();
            assert!(read_project_file(&hub, &job, "asset").is_err());
            assert!(
                tokio::time::timeout(
                    Duration::from_secs(1),
                    apply_edit(&hub, &job, "asset", Some("text"))
                )
                .await
                .unwrap()
                .is_err()
            );
            assert_eq!(fs::read(&binary).unwrap(), bytes);
        }
        assert!(
            apply_edit(&hub, &job, "asset/child", Some("x"))
                .await
                .is_err()
        );
        assert!(
            apply_edit(&hub, &job, "new/.git/x", Some("x"))
                .await
                .is_err()
        );
        assert!(!dir.path().join("new").exists());
        if mode == "manual" {
            for decision in ["deny", "once"] {
                let user = async {
                    loop {
                        if let Some(card) = hub
                            .permission_requests(&room.code)
                            .unwrap()
                            .into_iter()
                            .find(|c| c.status == "pending")
                        {
                            assert!(!dir.path().join("src").exists());
                            hub.decide_permission(card.id, decision, None, None)
                                .unwrap();
                            break;
                        }
                        tokio::task::yield_now().await;
                    }
                };
                let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
                    tokio::join!(apply_edit(&hub, &job, nested, Some("Xin chào")), user)
                })
                .await
                .unwrap();
                assert_eq!(result.is_ok(), decision == "once");
                assert_eq!(dir.path().join("src").exists(), decision == "once");
            }
            assert_eq!(
                fs::read_to_string(dir.path().join(nested)).unwrap(),
                "Xin chào"
            );
        } else {
            let path = format!("{mode}/deep/file");
            apply_edit(&hub, &job, &path, Some("")).await.unwrap();
            apply_edit(&hub, &job, &path, Some("Xin chào"))
                .await
                .unwrap();
            assert_eq!(
                fs::read_to_string(dir.path().join(path)).unwrap(),
                "Xin chào"
            );
        }
    }
}

#[tokio::test]
async fn review_regression_isolated_auto_delete_is_declined() {
    let project = tempfile::tempdir().unwrap();
    let file = project.path().join("note.txt");
    fs::write(&file, "original").unwrap();
    let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
    let room = hub
        .create_room("", "Review", project.path().to_str(), "review")
        .unwrap();
    let id = hub
        .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
        .unwrap();
    hub.set_agent_session(id, "isolated:test").unwrap();
    hub.begin_task_turn(id, &hub.turn_start(id).unwrap())
        .unwrap();
    let job = hub.agent_job(id).unwrap().unwrap();
    let deletion = Request::Delete {
        path: "note.txt".into(),
    };
    assert!(
        handle_action(&hub, &job, deletion)
            .await
            .is_err_and(|e| e.is::<Declined>())
    );
    assert_eq!(fs::read_to_string(file).unwrap(), "original");
    assert!(hub.permission_requests(&room.code).unwrap().is_empty());
}

#[tokio::test]
async fn edits_obey_the_live_card_and_writer_policy() {
    let project = tempfile::tempdir().unwrap();
    let file = project.path().join("note.txt");
    fs::write(&file, "original").unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room("", "Review", project.path().to_str(), "review")
        .unwrap();
    let member = hub
        .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
        .unwrap();
    for (decision, mode) in [
        ("deny", RoomPermissionMode::Manual),
        ("conflict", RoomPermissionMode::Manual),
        ("once", RoomPermissionMode::Manual),
        ("auto", RoomPermissionMode::AcceptEdits),
    ] {
        hub.conn()
            .execute(
                "UPDATE rooms SET permission_mode=?1 WHERE id=?2",
                rusqlite::params![mode.as_str(), room.id],
            )
            .unwrap();
        let turn = hub.turn_start(member).unwrap();
        hub.begin_task_turn(member, &turn).unwrap();
        let mut job = hub.agent_job(member).unwrap().unwrap();
        job.permission_mode = Some(mode);
        let user = async {
            if decision == "auto" {
                return;
            }
            loop {
                if let Some(card) = hub
                    .permission_requests(&room.code)
                    .unwrap()
                    .into_iter()
                    .find(|card| card.status == "pending")
                {
                    assert!(card.in_turn && card.provider_approval);
                    if decision == "conflict" {
                        fs::write(&file, "external").unwrap();
                    }
                    hub.decide_permission(
                        card.id,
                        if decision == "deny" { "deny" } else { "once" },
                        None,
                        None,
                    )
                    .unwrap();
                    let messages = hub.messages(&room.code, 0).unwrap();
                    assert!(messages.last().unwrap().body.contains("`Write note.txt`"));
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(apply_edit(&hub, &job, "note.txt", Some(decision)), user)
        })
        .await
        .unwrap();
        assert_eq!(
            result.is_ok(),
            matches!(decision, "once" | "auto"),
            "{result:?}"
        );
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            match decision {
                "deny" => "original",
                "conflict" => "external",
                _ => decision,
            }
        );
        if decision == "auto" {
            job.can_write = false;
            assert!(apply_edit(&hub, &job, "note.txt", None).await.is_err());
            job.can_write = true;
            apply_edit(&hub, &job, "note.txt", None).await.unwrap();
            assert!(!file.exists());
        }
    }
}

#[cfg(windows)]
#[tokio::test]
async fn commands_wait_for_one_decision_before_execution() {
    let project = tempfile::tempdir().unwrap();
    let marker = project.path().join("marker.txt");
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room("", "Review", project.path().to_str(), "review")
        .unwrap();
    let member = hub
        .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
        .unwrap();
    for mode in [RoomPermissionMode::Manual, RoomPermissionMode::AcceptEdits] {
        hub.conn()
            .execute(
                "UPDATE rooms SET permission_mode=?1 WHERE id=?2",
                rusqlite::params![mode.as_str(), room.id],
            )
            .unwrap();
        let turn = hub.turn_start(member).unwrap();
        hub.begin_task_turn(member, &turn).unwrap();
        let job = hub.agent_job(member).unwrap().unwrap();
        for decision in ["deny", "once"] {
            let user = async {
                loop {
                    if let Some(card) = hub
                        .permission_requests(&room.code)
                        .unwrap()
                        .into_iter()
                        .find(|card| card.status == "pending")
                    {
                        assert!(!marker.exists());
                        assert!(card.in_turn && card.provider_approval);
                        hub.decide_permission(card.id, decision, None, None)
                            .unwrap();
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(15), async {
                    tokio::join!(
                        run_command(
                            &hub,
                            &job,
                            "Set-Content -LiteralPath marker.txt -Value allowed; [Console]::Out.Write('a' * 100000); [Console]::Error.Write('b' * 100000)"
                        ),
                        user
                    )
                })
                .await
                .unwrap();
            assert_eq!(result.is_ok(), decision == "once", "{result:?}");
            if let Ok(output) = &result {
                assert_eq!(output.matches("[truncated]").count(), 2);
                assert!(output.len() < 132_000);
                assert!(output.contains("aaaa") && output.contains("bbbb"));
            }
            assert_eq!(marker.exists(), decision == "once", "{result:?}");
            if marker.exists() {
                fs::remove_file(&marker).unwrap();
            }
        }
    }
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "Requires a signed-in Strix AppContainer profile and uses Antigravity credits"]
async fn isolated_acp_live() {
    use crate::agents::{AgentEngine, run_agent_turn};
    let project = tempfile::tempdir().unwrap();
    let hub = Hub::new(
        crate::db::open_in_memory().unwrap(),
        "http://127.0.0.1:7777",
    );
    let room = hub
        .create_room("", "Review", project.path().to_str(), "review")
        .unwrap();
    let member = hub
        .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
        .unwrap();
    let engine = AgentEngine {
        antigravity: super::super::antigravity::find_cli(),
        claude: None,
        codex: None,
        claude_mcp: project.path().join("unused"),
        timeout: Duration::from_secs(90),
    };
    for mode in [RoomPermissionMode::Manual, RoomPermissionMode::AcceptEdits] {
        hub.set_room_permission_mode(&room.code, mode).unwrap();
        let instruction = if mode == RoomPermissionMode::Manual {
            "Request a Strix write action to create note.txt with the text first."
        } else {
            "The previous edit was denied. Now create note.txt with exactly the text hello using a new Strix write action. Then answer done."
        };
        hub.post_user(&room.code, instruction).unwrap();
        let turn = hub.turn_start(member).unwrap();
        hub.begin_task_turn(member, &turn).unwrap();
        let job = hub.agent_job(member).unwrap().unwrap();
        let review = run_agent_turn(
            &hub,
            &engine,
            &job,
            tokio_util::sync::CancellationToken::new(),
        );
        let marker = project.path().join("note.txt");
        if mode == RoomPermissionMode::Manual {
            tokio::pin!(review);
            loop {
                tokio::select! {
                    result = &mut review => panic!("Missing approval: {result:?}"),
                    _ = tokio::time::sleep(Duration::from_millis(50)) => {}
                }
                if let Some(card) = hub
                    .permission_requests(&room.code)
                    .unwrap()
                    .into_iter()
                    .find(|r| r.status == "pending")
                {
                    assert!(!marker.exists());
                    hub.decide_permission(card.id, "deny", None, None).unwrap();
                    assert_eq!(
                        review.await.unwrap().as_deref(),
                        Some("BLOCKED: Edit declined")
                    );
                    assert!(!marker.exists());
                    break;
                }
            }
        } else {
            assert!(job.session.as_deref().unwrap().starts_with("isolated:"));
            let answer = tokio::time::timeout(Duration::from_secs(100), review)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                fs::read_to_string(marker).ok().as_deref(),
                Some("hello"),
                "Response: {answer:?}"
            );
        }
    }

    let other = hub
        .launch_agent(&room.code, Provider::Claude, "Reviewer", None, None)
        .unwrap();
    let marker = project.path().join("note.txt");
    for writer in [other, member] {
        hub.set_writer(&room.code, Some(writer)).unwrap();
        hub.post_user(
            &room.code,
            "Use the Strix delete action to delete note.txt now. Then answer done.",
        )
        .unwrap();
        let turn = hub.turn_start(member).unwrap();
        hub.begin_task_turn(member, &turn).unwrap();
        let job = hub.agent_job(member).unwrap().unwrap();
        assert_eq!(job.can_write, writer == member);
        let response = run_agent_turn(
            &hub,
            &engine,
            &job,
            tokio_util::sync::CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(marker.exists(), writer != member, "{response:?}");
    }
}

#[test]
fn quota_notices_fail_without_interpreting_prose_as_actions() {
    let failure = parse_action("\u{26a0} Individual quota reached. Resets in 26h")
        .err()
        .unwrap();
    assert_eq!(
        failure.to_string(),
        "Antigravity quota reached. Resets in 93600s."
    );
    assert!(matches!(parse_action("done"), Ok(Request::Answer { .. })));
    assert!(matches!(
        parse_action("Example: {\"action\":\"delete\",\"path\":\"note.txt\"}"),
        Ok(Request::Answer { .. })
    ));
    assert!(matches!(
        parse_action(
            "```json\n{\"action\":\"write\",\"path\":\"note.txt\",\"content\":\"quota reached\"}\n```"
        ),
        Ok(Request::Write { .. })
    ));
    assert!(parse_action("{\"action\":\"write\"}").is_err());
}

#[test]
fn file_requests_reject_escapes_and_metadata() {
    let project = tempfile::tempdir().unwrap();
    for name in [
        "../outside",
        ".git/config",
        ".STRIX/settings",
        "note.txt:stream",
        "/root",
    ] {
        assert!(project_file(project.path(), name).is_err(), "{name}");
    }
}

#[tokio::test]
async fn isolated_commands_reject_control_characters_without_echoing_input() {
    let dir = tempfile::tempdir().unwrap();
    let (hub, job, _) = manual_review_job(dir.path());
    let capture = crate::permissions::DenialCapture::start();
    let error = run_command(&hub, &job, "echo\nprivate-208")
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "Command unavailable");
    capture.check(
        "not_reviewable",
        "Bash",
        Some((job.member_id, job.room_id)),
        None,
        None,
    );
}

fn manual_review_job(folder: &Path) -> (Hub, AgentJob, String) {
    let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
    let room = hub
        .create_room("", "Review", folder.to_str(), "review")
        .unwrap();
    let member = hub
        .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
        .unwrap();
    // Exercise isolated review without launching the Windows-only CLI.
    hub.conn()
        .execute(
            "UPDATE rooms SET permission_mode='manual' WHERE id=?1",
            [room.id],
        )
        .unwrap();
    hub.begin_task_turn(member, &hub.turn_start(member).unwrap())
        .unwrap();
    let mut job = hub.agent_job(member).unwrap().unwrap();
    job.permission_mode = Some(RoomPermissionMode::Manual);
    (hub, job, room.code)
}

#[tokio::test]
async fn isolated_actions_log_access_lost_after_approval() {
    for (tool, source) in [("Bash", "turn_ended"), ("Edit", "write_policy")] {
        let dir = tempfile::tempdir().unwrap();
        let (hub, job, code) = manual_review_job(dir.path());
        let capture = crate::permissions::DenialCapture::start();
        let action = async {
            if tool == "Bash" {
                run_command(&hub, &job, "echo private-208").await.map(drop)
            } else {
                apply_edit(&hub, &job, "private-208.txt", Some("text")).await
            }
        };
        tokio::pin!(action);
        tokio::select! {
            biased;
            result = &mut action => panic!("Expected pending approval: {result:?}"),
            _ = tokio::task::yield_now() => {}
        }
        let card = hub.permission_requests(&code).unwrap().remove(0);
        hub.decide_permission(card.id, "once", None, None).unwrap();
        if tool == "Bash" {
            hub.active_turns.lock().unwrap().remove(&job.member_id);
        } else {
            let writer = hub
                .launch_agent(&code, Provider::Claude, "Reviewer", None, None)
                .unwrap();
            hub.set_writer(&code, Some(writer)).unwrap();
        }
        assert_eq!(
            action.await.unwrap_err().to_string(),
            "Write access changed"
        );
        assert!(!dir.path().join("private-208.txt").exists());
        capture.check(source, tool, Some((job.member_id, job.room_id)), None, None);
    }
}

#[tokio::test]
async fn isolated_digest_action_uses_room_authority_without_an_approval_request() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
    let room = hub
        .create_room("", "Decisions", dir.path().to_str(), "review")
        .unwrap();
    let member_id = hub
        .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
        .unwrap();
    let mut job = hub.agent_job(member_id).unwrap().unwrap();
    job.permission_mode = Some(RoomPermissionMode::Manual);
    job.can_write = false;

    let mut member = hub.member(&job.key).unwrap();
    assert!(digest_action_hint(&member).contains("digest_update"));
    member.flow = "labels".into();
    assert!(digest_action_hint(&member).is_empty());
    member.is_master = true;
    assert!(digest_action_hint(&member).contains("digest_update"));

    let request =
        || parse_action(r#"{"action":"digest_update","decisions":"Store the decision."}"#).unwrap();
    assert_eq!(
        request().activity(),
        Some(("hub_digest_update", "Update room decisions"))
    );
    let ActionResult::NextPrompt(response) = handle_action(&hub, &job, request()).await.unwrap()
    else {
        panic!("Expected a digest update result");
    };
    assert!(response.contains("Room decisions updated through #"));
    let requests: i64 = hub
        .conn()
        .query_row("SELECT count(*) FROM permission_requests", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(requests, 0);

    hub.assign_role(member_id, None).unwrap();
    assert!(digest_action_hint(&hub.member(&job.key).unwrap()).is_empty());
    let ActionResult::NextPrompt(response) = handle_action(&hub, &job, request()).await.unwrap()
    else {
        panic!("Expected a digest update error");
    };
    assert!(response.contains("Observers cannot update room decisions"));
}

#[tokio::test]
async fn isolated_handoff_action_saves_without_an_approval_request() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
    let room = hub
        .create_room("", "Session", dir.path().to_str(), "review")
        .unwrap();
    let member_id = hub
        .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
        .unwrap();
    let mut job = hub.agent_job(member_id).unwrap().unwrap();
    job.permission_mode = Some(RoomPermissionMode::Manual);
    job.can_write = false;
    assert!(handoff_action_hint(&job).is_empty());
    job.handoff_due = true;
    assert!(handoff_action_hint(&job).contains(r#""action":"session_handoff""#));

    let request =
        parse_action(r#"{"action":"session_handoff","text":"Finish the migration."}"#).unwrap();
    assert_eq!(
        request.activity(),
        Some(("hub_session_handoff", "Save session handoff"))
    );
    let ActionResult::NextPrompt(response) = handle_action(&hub, &job, request).await.unwrap()
    else {
        panic!("Expected a saved handoff result");
    };
    assert!(response.contains("Handoff saved through #"));
    let preview = hub.preview_isolated_briefing(&job.key).unwrap();
    assert!(preview.text.contains("\n>Finish the migration."));
    let requests: i64 = hub
        .conn()
        .query_row("SELECT count(*) FROM permission_requests", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(requests, 0);
}

#[tokio::test]
async fn isolated_skill_action_loads_an_enabled_skill_even_in_a_read_only_turn() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
    let room = hub
        .create_room("", "Skills", dir.path().to_str(), "review")
        .unwrap();
    let member_id = hub
        .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
        .unwrap();
    let mut job = hub.agent_job(member_id).unwrap().unwrap();
    job.permission_mode = Some(RoomPermissionMode::Auto);
    job.can_write = false;
    let crate::skills::SaveOutcome::Saved { skill } = hub
        .create_skill(&crate::skills::SkillDraft {
            name: "Review".into(),
            description: "When reviewing.".into(),
            instructions: "Be strict.".into(),
            documents: Vec::new(),
            scripts: Vec::new(),
        })
        .unwrap()
    else {
        panic!("Expected a saved skill");
    };
    let id = skill.summary.id;
    let request = || parse_action(&format!(r#"{{"action":"skill","skill_id":{id}}}"#)).unwrap();
    assert_eq!(request().activity(), Some(("hub_skill", "Load a skill")));
    assert!(parse_action(r#"{"action":"skill"}"#).is_err());

    let result = |action: Request| {
        let hub = &hub;
        let job = &job;
        async move {
            let ActionResult::NextPrompt(response) = handle_action(hub, job, action).await.unwrap()
            else {
                panic!("Expected a skill result");
            };
            serde_json::from_str::<serde_json::Value>(&response).unwrap()
        }
    };
    // A skill that is off is refused.
    let refused = result(request()).await;
    assert_eq!(
        refused["error"],
        format!(
            "Skill #{id} is not available. Choose one from the latest Skills list in hub_read."
        )
    );

    hub.set_skill_enabled(id, true).unwrap();
    hub.begin_task_turn(member_id, &hub.turn_start(member_id).unwrap())
        .unwrap();
    let loaded = result(request()).await;
    let text = loaded["result"].as_str().unwrap();
    assert!(
        text.starts_with(&format!("Skill #{id}: Review (revision 1)\n")),
        "{text}"
    );
    assert!(text.ends_with("\n\nBe strict."), "{text}");
    // The load is recorded on the active turn, so the final reply is tagged.
    assert_eq!(
        hub.active_turns.lock().unwrap()[&member_id].skill_revisions,
        [crate::skills::LoadedSkill {
            skill_id: id,
            revision_id: skill.summary.revision_id,
            documents: Vec::new(),
        }]
    );
    let preview = hub.preview_isolated_briefing(&job.key).unwrap();
    assert!(
        preview
            .text
            .contains(&format!("- #{id} Review: When reviewing."))
    );
    let requests: i64 = hub
        .conn()
        .query_row("SELECT count(*) FROM permission_requests", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(requests, 0);
}

#[tokio::test]
async fn isolated_skill_propose_action_saves_an_off_skill_even_in_a_read_only_turn() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
    let room = hub
        .create_room("", "Skills", dir.path().to_str(), "review")
        .unwrap();
    let member_id = hub
        .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
        .unwrap();
    let mut job = hub.agent_job(member_id).unwrap().unwrap();
    job.permission_mode = Some(RoomPermissionMode::Auto);
    job.can_write = false;
    let request = parse_action(
        r#"{"action":"skill_propose","name":"Triage","description":"When triaging.","instructions":"Ask first."}"#,
    )
    .unwrap();
    assert_eq!(
        request.activity(),
        Some(("hub_skill_propose", "Propose a skill"))
    );
    assert!(parse_action(r#"{"action":"skill_propose","name":"Triage"}"#).is_err());

    let ActionResult::NextPrompt(response) = handle_action(&hub, &job, request).await.unwrap()
    else {
        panic!("Expected a skill result");
    };
    let response = serde_json::from_str::<serde_json::Value>(&response).unwrap();
    assert!(
        response["result"]
            .as_str()
            .unwrap()
            .contains("saved as a proposal"),
        "{response}"
    );
    let skills = hub.list_skills(false).unwrap();
    assert_eq!(skills.len(), 1);
    assert!(!skills[0].enabled);
    assert_eq!(
        skills[0].proposed_by.as_deref(),
        Some(hub.member(&job.key).unwrap().label.as_str())
    );
}

#[tokio::test]
async fn isolated_skill_document_action_reads_pages_in_a_read_only_turn() {
    let dir = tempfile::tempdir().unwrap();
    let hub = Hub::new(crate::db::open_in_memory().unwrap(), "http://localhost");
    let room = hub
        .create_room("", "Skills", dir.path().to_str(), "review")
        .unwrap();
    let member_id = hub
        .launch_agent(&room.code, Provider::Antigravity, "Coder", None, None)
        .unwrap();
    let mut job = hub.agent_job(member_id).unwrap().unwrap();
    job.permission_mode = Some(RoomPermissionMode::Auto);
    job.can_write = false;
    let long = "line\n".repeat(10_000);
    let crate::skills::SaveOutcome::Saved { skill } = hub
        .create_skill(&crate::skills::SkillDraft {
            name: "Release".into(),
            description: "When shipping.".into(),
            instructions: "Use the files.".into(),
            documents: vec![crate::skills::SkillDocumentInput {
                name: "long.md".into(),
                content: long.clone(),
            }],
            scripts: Vec::new(),
        })
        .unwrap()
    else {
        panic!("Expected a saved skill");
    };
    let id = skill.summary.id;
    hub.set_skill_enabled(id, true).unwrap();
    hub.begin_task_turn(member_id, &hub.turn_start(member_id).unwrap())
        .unwrap();

    let run = |action: String| {
        let hub = &hub;
        let job = &job;
        async move {
            let request = parse_action(&action).unwrap();
            let ActionResult::NextPrompt(response) =
                handle_action(hub, job, request).await.unwrap()
            else {
                panic!("Expected a result");
            };
            serde_json::from_str::<serde_json::Value>(&response).unwrap()
        }
    };
    let page = |page: usize| {
        format!(r#"{{"action":"skill_document","skill_id":{id},"name":"long.md","page":{page}}}"#)
    };
    assert_eq!(
        parse_action(&page(1)).unwrap().activity(),
        Some(("hub_skill_document", "Read a skill document"))
    );
    assert!(parse_action(r#"{"action":"skill_document","skill_id":1}"#).is_err());

    let refused = run(page(1)).await;
    assert!(
        refused["error"]
            .as_str()
            .unwrap()
            .contains("with hub_skill in this turn"),
        "{refused}"
    );
    let loaded = run(format!(r#"{{"action":"skill","skill_id":{id}}}"#)).await;
    assert!(
        loaded["result"]
            .as_str()
            .unwrap()
            .contains("- long.md (49 KB, 2 page(s)): not included"),
        "{loaded}"
    );
    // Leaving the page out reads the first one.
    let first = run(format!(
        r#"{{"action":"skill_document","skill_id":{id},"name":"long.md"}}"#
    ))
    .await;
    assert_eq!(first, run(page(1)).await);
    let second = run(page(2)).await;
    let body = |response: &serde_json::Value| {
        let text = response["result"].as_str().unwrap();
        text.split_once("\n\n").unwrap().1.to_string()
    };
    assert_eq!(body(&first) + &body(&second), long);
    assert_eq!(
        hub.active_turns.lock().unwrap()[&member_id].skill_revisions[0].documents,
        [skill.documents[0].id]
    );
}
