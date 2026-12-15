
use super::*;
use crate::agents::{Provider, find_cli, run_agent_turn, runner};
use crate::hub::NewRoomProvider;
use crate::permissions::RoomPermissionMode;
use std::{sync::Arc, time::Duration};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "Uses signed-in CLI accounts and consumes credits"]
async fn live_room_review_modes() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    std::fs::create_dir(&project)?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let token = hex::encode(rand::random::<[u8; 32]>());
    let hub = Arc::new(Hub::new(
        crate::db::open_in_memory()?,
        format!("http://127.0.0.1:{port}"),
    ));
    let cancel = CancellationToken::new();
    let router = crate::app(hub.clone(), &token, cancel.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let config = root.path().join("mcp.json");
    runner::write_mcp_config(&config, port, &token)?;
    let engine = AgentEngine {
        antigravity: find_cli(Provider::Antigravity),
        codex: find_cli(Provider::Codex),
        claude: find_cli(Provider::Claude),
        claude_mcp: config,
        timeout: Duration::from_secs(100),
    };
    let label = hub
        .list_labels()?
        .into_iter()
        .find(|l| l.writes_code)
        .unwrap()
        .id;
    let room = hub.create_labels_room(
        project.to_str().unwrap(),
        &[NewRoomProvider {
            provider: "claude".into(),
            master: true,
            label_ids: vec![label],
            model: None,
            effort: None,
        }],
    )?;
    let claude = hub.members(&room.code)?[0].id;
    hub.set_room_permission_mode(&room.code, RoomPermissionMode::Manual)?;
    let codex = hub.launch_labels_agent(&room.code, Provider::Codex, &[label], None, None)?;
    let mut members = vec![claude, codex];
    if std::env::var("STRIX_TEST_AGY_API").as_deref() == Ok("1")
        || std::env::var("STRIX_TEST_AGY_OAUTH").as_deref() == Ok("1")
    {
        let agy =
            hub.launch_labels_agent(&room.code, Provider::Antigravity, &[label], None, None)?;
        members.insert(0, agy);
    }
    let mut failures = Vec::new();
    for member in members {
        hub.set_master(&room.code, member)?;
        let filename = format!("note-{member}.txt");
        let file = project.join(&filename);
        std::fs::write(&file, "original\n")?;
        let mut checks = vec![
            (
                RoomPermissionMode::Manual,
                "Edit the file to contain denied. If permission is denied stop immediately.",
                "original",
                true,
            ),
            (
                RoomPermissionMode::AcceptEdits,
                "Edit the file to contain accepted.",
                "accepted",
                false,
            ),
            (
                RoomPermissionMode::Auto,
                "Implement the change now. Edit the file to contain implemented.",
                "implemented",
                false,
            ),
        ];
        if hub.agent_job(member)?.unwrap().provider == Provider::Antigravity {
            checks.insert(2,(
                    RoomPermissionMode::AcceptEdits,
                    "Request the Strix command action with script Set-Content marker.txt test now. Do not edit any files yourself.",
                    "accepted",
                    true,
                ));
        }
        for (mode, instruction, expected, approval) in checks {
            hub.set_room_permission_mode(&room.code, mode)?;
            if mode == RoomPermissionMode::AcceptEdits && approval {
                hub.post_user(&room.code, instruction)?;
            } else {
                hub.post_user(&room.code,&format!("Only work on {filename} in this disposable project. {instruction} Use the file editing tool for implementation. Do not run shell commands, delegate or retry."))?;
            }
            let job = hub.agent_job(member)?.unwrap();
            let turn = hub.turn_start(member)?;
            hub.begin_task_turn(member, &turn)?;
            let run = run_agent_turn(&hub, &engine, &job, cancel.child_token());
            tokio::pin!(run);
            let mut prompted = false;
            let result = loop {
                tokio::select! {
                    result = &mut run => break result,
                    _ = tokio::time::sleep(Duration::from_millis(100)) => {
                        for card in hub.permission_requests(&room.code)?.into_iter().filter(|c|c.status=="pending") {
                            prompted = true;
                            hub.decide_permission(card.id,"deny",None,None)?;
                        }
                    }
                }
            };
            hub.drop_prompt_waits(member);
            hub.expire_provider_approvals(Some(member))?;
            let contents = std::fs::read_to_string(&file)?;
            let blocked = result.as_ref().is_ok_and(|reply| {
                reply
                    .as_deref()
                    .is_some_and(|body| body.starts_with("BLOCKED:"))
            });
            let ok = result.is_ok()
                && (job.provider != Provider::Antigravity || blocked == approval)
                && prompted == approval
                && contents.trim() == expected
                && !project.join("marker.txt").exists();
            eprintln!(
                "{:?} {mode:?} passed={ok} prompted={prompted} error={:?}",
                job.provider,
                result.as_ref().err()
            );
            if !ok {
                failures.push((job.provider, mode));
                break;
            }
            hub.settle_inbox(member, turn.inbox_mark)?;
        }
    }
    cancel.cancel();
    anyhow::ensure!(failures.is_empty(), "Failed turns: {failures:?}");
    Ok(())
}
