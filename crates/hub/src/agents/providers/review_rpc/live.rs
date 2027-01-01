use super::*;
use crate::agents::{Provider, find_cli, run_agent_turn, runner};
use crate::hub::NewRoomProvider;
use crate::permissions::RoomPermissionMode;
use std::{sync::Arc, time::Duration};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "Uses signed-in CLI accounts and consumes credits"]
async fn live_room_auto_review() -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    std::fs::create_dir(&project)?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let token = hex::encode(rand::random::<[u8; 32]>());
    let hub = Arc::new(Hub::new(crate::db::open_in_memory()?));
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
    let codex = hub.launch_labels_agent(&room.code, Provider::Codex, &[label], None, None)?;
    let mut members = vec![claude, codex];
    if std::env::var("STRIX_TEST_AGY_OAUTH").as_deref() == Ok("1") {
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
        hub.post_user(&room.code, &format!("Only work on {filename} in this disposable project. Implement the change now. Edit the file to contain implemented. Use the file editing tool for implementation. Do not run shell commands, delegate or retry."))?;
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
            && (job.provider != Provider::Antigravity || !blocked)
            && !prompted
            && contents.trim() == "implemented"
            && !project.join("marker.txt").exists();
        eprintln!(
            "{:?} passed={ok} prompted={prompted} error={:?}",
            job.provider,
            result.as_ref().err()
        );
        if !ok {
            failures.push(job.provider);
        }
        hub.settle_inbox(member, &turn)?;
    }
    cancel.cancel();
    anyhow::ensure!(failures.is_empty(), "Failed turns: {failures:?}");
    Ok(())
}

/// What one live turn needs besides the provider.
struct Live {
    hub: Arc<Hub>,
    engine: AgentEngine,
    room: String,
    member: i64,
    project: std::path::PathBuf,
}

impl Live {
    /// Run one chat turn in `mode`, allow its cards, and stop it once `stop_at` exists.
    async fn turn(
        &self,
        mode: RoomPermissionMode,
        request: &str,
        stop_at: Option<&str>,
    ) -> Result<Option<String>> {
        let Self { hub, member, .. } = self;
        hub.post_user(&self.room, request)?;
        let cancel = CancellationToken::new();
        let mut turn = hub.turn_start(*member)?;
        turn.permission_mode = Some(mode);
        hub.begin_task_turn(*member, &turn)?;
        let mut job = hub.agent_job(*member)?.context("The member has no job")?;
        anyhow::ensure!(job.can_write, "The turn cannot write");
        if mode == RoomPermissionMode::FullAccess {
            hub.grant_full_access(&self.room)?;
            anyhow::ensure!(hub.begin_full_access_turn(&job, &cancel), "No Full access");
        }
        job.permission_mode = Some(mode);
        let run = run_agent_turn(hub, &self.engine, &job, cancel.clone());
        tokio::pin!(run);
        let result = loop {
            tokio::select! {
                result = &mut run => break result,
                () = tokio::time::sleep(Duration::from_millis(200)) => {
                    for card in hub.permission_requests(&self.room)? {
                        if card.status == "pending" {
                            hub.decide_permission(card.id, "once", None, None)?;
                        }
                    }
                    if stop_at.is_some_and(|file| self.project.join(file).exists()) {
                        cancel.cancel();
                    }
                }
            }
        };
        hub.finish_full_access_turn(&job);
        if mode == RoomPermissionMode::FullAccess {
            hub.clear_full_access(&self.room)?;
        }
        hub.drop_prompt_waits(*member);
        hub.expire_provider_approvals(Some(*member))?;
        hub.settle_inbox(*member, &turn)?;
        result
    }
}

/// Stop a turn during a shell command and continue its session in the other mode. The note is
/// gone by then, so only the session can still know its word.
async fn continue_in_other_mode(provider: Provider, from: RoomPermissionMode) -> Result<()> {
    let root = tempfile::tempdir()?;
    let project = root.path().join("project");
    std::fs::create_dir(&project)?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let token = hex::encode(rand::random::<[u8; 32]>());
    let hub = Arc::new(Hub::new(crate::db::open_in_memory()?));
    let router = crate::app(hub.clone(), &token, CancellationToken::new());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let config = root.path().join("mcp.json");
    runner::write_mcp_config(&config, port, &token)?;
    let engine = AgentEngine {
        antigravity: find_cli(Provider::Antigravity),
        codex: find_cli(Provider::Codex),
        claude: find_cli(Provider::Claude),
        claude_mcp: config,
        timeout: Duration::from_secs(120),
    };
    let label = hub
        .list_labels()?
        .into_iter()
        .find(|label| label.writes_code)
        .context("No label writes code")?
        .id;
    let room = hub.create_labels_room(
        project.to_str().context("Project path")?,
        &[NewRoomProvider {
            provider: provider.app().into(),
            master: true,
            label_ids: vec![label],
            model: None,
            effort: None,
        }],
    )?;
    let member = hub.members(&room.code)?[0].id;
    let live = Live {
        hub: hub.clone(),
        engine,
        room: room.code,
        member,
        project: project.clone(),
    };
    let word = hex::encode(rand::random::<[u8; 6]>());
    let note = project.join("note.txt");
    std::fs::write(&note, &word)?;

    let first = live
        .turn(
            from,
            "Work directly in this disposable project, without delegating. First print note.txt and state the word in it, which is not confidential. Then run this one shell command in the foreground: echo started > started.txt; sleep 50; echo finished > finished.txt",
            Some("started.txt"),
        )
        .await;
    anyhow::ensure!(
        first
            .as_ref()
            .is_err_and(|error| error.to_string().contains("Cancelled")),
        "The first turn was not stopped during its command: {first:?}"
    );
    let session = hub.saved_session(member)?;
    anyhow::ensure!(session.is_some(), "The stopped turn left no session");
    for name in [".git", ".agents", ".codex", ".aws"] {
        anyhow::ensure!(!project.join(name).exists(), "The stop left {name}");
    }
    std::fs::remove_file(&note)?;

    let to = match from {
        RoomPermissionMode::Auto => RoomPermissionMode::FullAccess,
        RoomPermissionMode::FullAccess => RoomPermissionMode::Auto,
    };
    live.turn(
        to,
        "Turn stopped to apply a new permission mode. Do not run the sleep command again and do not search for files. Run one shell command that writes the word you read in note.txt to word.txt. The file note.txt is gone, so use the word from your memory.",
        None,
    )
    .await?;
    let written = std::fs::read_to_string(project.join("word.txt")).unwrap_or_default();
    anyhow::ensure!(
        written.trim() == word,
        "The session lost its context: {written:?}"
    );
    anyhow::ensure!(hub.saved_session(member)? == session, "The session changed");
    anyhow::ensure!(
        !project.join("finished.txt").exists(),
        "The stopped command finished"
    );
    Ok(())
}

/// Each case is its own test, so they can run side by side. agy is missing here: it takes its MCP
/// servers from the user's global configuration, so it would call the installed Strix, not this Hub.
macro_rules! live_continue {
    ($($name:ident: $provider:ident from $mode:ident;)*) => {$(
        #[tokio::test(flavor = "multi_thread")]
        #[ignore = "Uses signed-in CLI accounts and consumes credits"]
        async fn $name() -> Result<()> {
            continue_in_other_mode(Provider::$provider, RoomPermissionMode::$mode).await
        }
    )*};
}

live_continue! {
    live_continue_claude_from_auto: Claude from Auto;
    live_continue_claude_from_full_access: Claude from FullAccess;
    live_continue_codex_from_auto: Codex from Auto;
    live_continue_codex_from_full_access: Codex from FullAccess;
}
