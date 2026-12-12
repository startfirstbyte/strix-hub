//! Stdio transport for provider turns that require an interactive approval host.

use std::path::{Component, Path};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, Lines},
    process::Child,
};
use tokio_util::sync::CancellationToken;

use crate::{
    agents::{AgentEngine, AgentJob, SaveTaskActivityGuard, proctree},
    hub::Hub,
};

use super::codex;

pub(super) struct Rpc {
    input: Box<dyn AsyncWrite + Unpin + Send>,
    output: Lines<BufReader<Box<dyn AsyncRead + Unpin + Send>>>,
    next_id: u64,
}

impl Rpc {
    fn new(child: &mut Child) -> Result<Self> {
        Ok(Self::from_streams(
            child
                .stdin
                .take()
                .context("Provider stdin is unavailable")?,
            child
                .stdout
                .take()
                .context("Provider stdout is unavailable")?,
        ))
    }

    fn from_streams(
        input: impl AsyncWrite + Unpin + Send + 'static,
        output: impl AsyncRead + Unpin + Send + 'static,
    ) -> Self {
        let output: Box<dyn AsyncRead + Unpin + Send> = Box::new(output);
        Self {
            input: Box::new(input),
            output: BufReader::new(output).lines(),
            next_id: 1,
        }
    }

    async fn write(&mut self, message: Value) -> Result<()> {
        let mut line = serde_json::to_vec(&message)?;
        line.push(b'\n');
        self.input.write_all(&line).await?;
        self.input.flush().await?;
        Ok(())
    }

    pub(super) async fn recv(&mut self) -> Result<Value> {
        let line = self
            .output
            .next_line()
            .await?
            .context("Provider closed its approval connection")?;
        serde_json::from_str(&line).context("Provider sent an invalid approval protocol message")
    }

    pub(super) async fn send(&mut self, method: &str, params: Value) -> Result<u64> {
        let id = self.next_id;
        self.next_id += 1;
        self.write(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        Ok(id)
    }

    pub(super) async fn notify(&mut self, method: &str) -> Result<()> {
        self.write(json!({"jsonrpc":"2.0","method":method})).await
    }

    pub(super) async fn reply(&mut self, id: &Value, result: Value) -> Result<()> {
        self.write(json!({"jsonrpc":"2.0","id":id,"result":result}))
            .await
    }

    pub(super) async fn reject(&mut self, id: &Value) -> Result<()> {
        self.write(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Strix does not authorize this request"}})).await
    }

    pub(super) async fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.send(method, params).await?;
        loop {
            let message = self.recv().await?;
            if message["method"].is_string() && !message["id"].is_null() {
                self.reject(&message["id"]).await?;
            } else if message["id"].as_u64() == Some(id) {
                return Self::result(message, method);
            }
        }
    }

    pub(super) fn result(mut response: Value, method: &str) -> Result<Value> {
        if let Some(error) = response["error"]["message"].as_str() {
            bail!("{method}: {error}");
        }
        response
            .as_object_mut()
            .and_then(|response| response.remove("result"))
            .with_context(|| format!("{method} returned no result"))
    }
}

pub(super) fn mcp_server(engine: &AgentEngine) -> Result<(String, String)> {
    let config: Value = serde_json::from_slice(&std::fs::read(&engine.claude_mcp)?)?;
    let server = &config["mcpServers"]["strix"];
    let url = server["url"].as_str().context("Missing Strix MCP URL")?;
    let auth = server["headers"]["Authorization"]
        .as_str()
        .context("Missing Strix MCP authorization")?;
    Ok((url.to_owned(), auth.to_owned()))
}

/// Resolve the existing ancestor as well as the relative components of a proposed path.
pub(super) fn inside_project(folder: &Path, path: &str) -> bool {
    let path = Path::new(path);
    if path.as_os_str().is_empty() || path.components().any(|part| part == Component::ParentDir) {
        return false;
    }
    let Ok(root) = folder.canonicalize() else {
        return false;
    };
    let target = folder.join(path);
    target
        .ancestors()
        .find_map(|ancestor| match ancestor.symlink_metadata() {
            Ok(_) => Some(
                ancestor
                    .canonicalize()
                    .is_ok_and(|resolved| resolved.starts_with(&root)),
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => Some(false),
        })
        .unwrap_or(false)
}

pub(in crate::agents) async fn run(
    hub: &Hub,
    engine: &AgentEngine,
    job: &AgentJob,
    cancel: CancellationToken,
) -> Result<Option<String>> {
    let mut command = match job.provider {
        crate::agents::Provider::Codex => codex::review_command(job, engine)?,
        #[cfg(windows)]
        crate::agents::Provider::Antigravity => super::antigravity_review::review_command(engine)?,
        _ => bail!("No isolated approval adapter for this provider"),
    };
    let (mut child, mut tree) = proctree::spawn(&mut command)?;
    let mut clock = hub.prompt_waits.track_turn(job.member_id);
    let _activity = hub.begin_activity(job.member_id);
    let _save = SaveTaskActivityGuard {
        hub,
        member_id: job.member_id,
    };
    hub.set_agent_status(job.member_id, "working", child.id())?;
    let mut rpc = Rpc::new(&mut child)?;
    let mut stderr = child
        .stderr
        .take()
        .context("Provider stderr is unavailable")?;
    let drain = async {
        let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
        std::future::pending::<()>().await;
    };
    let turn = async {
        #[cfg(windows)]
        if job.provider == crate::agents::Provider::Antigravity {
            return super::antigravity_review::review_turn(hub, job, &mut rpc).await;
        }
        codex::review_turn(hub, job, &mut rpc).await
    };
    let result = tokio::select! {
        result = turn => result,
        _ = drain => unreachable!(),
        _ = cancel.cancelled() => Err(anyhow::anyhow!("Cancelled")),
        _ = clock.expire_after(engine.timeout) => Err(anyhow::anyhow!("Provider turn timed out")),
    };
    match (result, tree.memory_limit_note()) {
        (Err(error), Some(memory)) => Err(error.context(memory)),
        (result, _) => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{agents::Provider, hub::NewRoomProvider, permissions::RoomPermissionMode};
    use std::time::Duration;

    #[tokio::test]
    async fn isolated_requests_are_bound_to_the_active_session() {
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
        for (method, mode, change, refusal, file_exists) in [
            (
                "session/new",
                RoomPermissionMode::AcceptEdits,
                json!({"action":"write","path":"note.txt","content":"ok"}),
                None,
                true,
            ),
            (
                "session/load",
                RoomPermissionMode::Manual,
                json!({"action":"delete","path":"note.txt"}),
                Some("BLOCKED: Edit declined"),
                true,
            ),
            (
                "session/load",
                RoomPermissionMode::AcceptEdits,
                json!({"action":"command","script":"Set-Content marker.txt test"}),
                Some("BLOCKED: Command declined"),
                true,
            ),
            (
                "session/load",
                RoomPermissionMode::AcceptEdits,
                json!({"action":"delete","path":"note.txt"}),
                None,
                false,
            ),
        ] {
            hub.conn()
                .execute(
                    "UPDATE rooms SET permission_mode=?1 WHERE id=?2",
                    rusqlite::params![mode.as_str(), room.id],
                )
                .unwrap();
            let turn = hub.turn_start(member).unwrap();
            hub.begin_task_turn(member, &turn).unwrap();
            let job = hub.agent_job(member).unwrap().unwrap();
            let (client, fixture) = tokio::io::duplex(32 * 1024);
            let (read, write) = tokio::io::split(client);
            let mut client = Rpc::from_streams(write, read);
            let (read, write) = tokio::io::split(fixture);
            let mut fixture = Rpc::from_streams(write, read);
            let provider =
                async {
                    let init = fixture.recv().await.unwrap();
                    fixture
                        .reply(&init["id"], json!({"protocolVersion":1}))
                        .await
                        .unwrap();
                    let start = fixture.recv().await.unwrap();
                    assert_eq!(start["method"], method);
                    if method == "session/load" {
                        assert_eq!(start["params"]["sessionId"], "worker");
                    }
                    fixture
                        .reply(&start["id"], json!({"sessionId":"worker"}))
                        .await
                        .unwrap();
                    let mode = fixture.recv().await.unwrap();
                    assert_eq!(mode["method"], "session/set_mode");
                    fixture.reply(&mode["id"], json!({})).await.unwrap();
                    let answer = refusal
                        .is_none()
                        .then(|| json!({"action":"answer","text":"done"}));
                    for action in std::iter::once(change).chain(answer) {
                        let request = fixture.recv().await.unwrap();
                        assert_eq!(request["method"], "session/prompt");
                        for session in ["unrelated", "worker"] {
                            fixture.write(json!({"method":"session/update","params":{
                            "sessionId":session,"update":{"sessionUpdate":"agent_message_chunk",
                            "content":{"type":"text","text":action.to_string()}}
                        }})).await.unwrap();
                        }
                        fixture
                            .reply(&request["id"], json!({"stopReason":"end_turn"}))
                            .await
                            .unwrap();
                    }
                };
            let user = async {
                if refusal.is_none() {
                    return;
                }
                loop {
                    if let Some(card) = hub
                        .permission_requests(&room.code)
                        .unwrap()
                        .into_iter()
                        .find(|card| card.status == "pending")
                    {
                        assert!(card.in_turn);
                        hub.decide_permission(card.id, "deny", None, None).unwrap();
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            let (result, (), ()) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(
                    super::super::antigravity_review::review_turn(&hub, &job, &mut client),
                    provider,
                    user
                )
            })
            .await
            .unwrap();
            assert_eq!(result.unwrap().as_deref(), Some(refusal.unwrap_or("done")));
            assert_eq!(project.path().join("note.txt").exists(), file_exists);
            assert!(!project.path().join("marker.txt").exists());
        }
    }

    #[tokio::test]
    async fn a_disconnected_isolated_worker_leaves_its_first_briefing_pending() {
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
        hub.conn()
            .execute(
                "UPDATE rooms SET permission_mode='accept_edits' WHERE id=?1",
                [room.id],
            )
            .unwrap();
        hub.post_user(&room.code, "Describe the project").unwrap();

        for disconnect in [true, false] {
            let turn = hub.turn_start(member).unwrap();
            hub.begin_task_turn(member, &turn).unwrap();
            let job = hub.agent_job(member).unwrap().unwrap();
            let (client, fixture) = tokio::io::duplex(32 * 1024);
            let (read, write) = tokio::io::split(client);
            let mut client = Rpc::from_streams(write, read);
            let provider = async {
                let (read, write) = tokio::io::split(fixture);
                let mut fixture = Rpc::from_streams(write, read);
                for (method, value) in [
                    ("initialize", json!({"protocolVersion":1})),
                    (
                        if disconnect {
                            "session/new"
                        } else {
                            "session/load"
                        },
                        json!({"sessionId":"worker"}),
                    ),
                    ("session/set_mode", json!({})),
                ] {
                    let request = fixture.recv().await.unwrap();
                    assert_eq!(request["method"], method);
                    fixture.reply(&request["id"], value).await.unwrap();
                }
                if disconnect {
                    return;
                }
                let request = fixture.recv().await.unwrap();
                assert_eq!(request["method"], "session/prompt");
                let text = request["params"]["prompt"][0]["text"].as_str().unwrap();
                assert!(text.contains("Describe the project"));
                hub.post_user(&room.code, "Include the layout").unwrap();
                fixture.write(json!({"method":"session/update","params":{
                    "sessionId":"worker","update":{"sessionUpdate":"agent_message_chunk",
                    "content":{"type":"text","text":"{\"action\":\"answer\",\"text\":\"done\"}"}}
                }})).await.unwrap();
                fixture
                    .reply(&request["id"], json!({"stopReason":"end_turn"}))
                    .await
                    .unwrap();
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(
                    super::super::antigravity_review::review_turn(&hub, &job, &mut client),
                    provider,
                )
            })
            .await
            .unwrap();
            assert_eq!(result.is_err(), disconnect, "{result:?}");
            assert!(hub.has_wake(member).unwrap());
        }
        let remaining = hub
            .preview_isolated_briefing(&hub.agent_job(member).unwrap().unwrap().key)
            .unwrap();
        // The second prompt acknowledged only messages from the original turn snapshot.
        assert!(!remaining.text.contains("Describe the project"));
        assert!(
            hub.read(&hub.agent_job(member).unwrap().unwrap().key)
                .unwrap()
                .contains("Include the layout")
        );
    }

    #[tokio::test]
    async fn codex_approvals_in_a_mixed_room_survive_a_mode_change_and_resume() {
        let project = tempfile::tempdir().unwrap();
        let file = project.path().join("note.txt");
        std::fs::write(&file, "original").unwrap();
        let hub = Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        );
        let room = hub
            .create_labels_room(
                project.path().to_str().unwrap(),
                &[NewRoomProvider {
                    provider: "claude".into(),
                    master: true,
                    label_ids: vec![],
                    model: None,
                    effort: None,
                }],
            )
            .unwrap();
        hub.set_room_permission_mode(&room.code, RoomPermissionMode::Manual)
            .unwrap();
        let code = hub
            .list_labels()
            .unwrap()
            .into_iter()
            .find(|label| label.writes_code)
            .unwrap()
            .id;
        let member = hub
            .launch_labels_agent(&room.code, Provider::Codex, &[code], None, None)
            .unwrap();

        for (mode, approval, expected, sandbox) in [
            (
                RoomPermissionMode::Manual,
                "untrusted",
                "decline",
                "readOnly",
            ),
            (
                RoomPermissionMode::AcceptEdits,
                "on-request",
                "accept",
                "workspaceWrite",
            ),
        ] {
            hub.set_room_permission_mode(&room.code, mode).unwrap();
            let turn = hub.turn_start(member).unwrap();
            hub.begin_task_turn(member, &turn).unwrap();
            let mut job = hub.agent_job(member).unwrap().unwrap();
            job.permission_mode = turn.permission_mode;
            let (client, fixture) = tokio::io::duplex(32 * 1024);
            let (read, write) = tokio::io::split(client);
            let mut client = Rpc::from_streams(write, read);
            let (read, write) = tokio::io::split(fixture);
            let mut fixture = Rpc::from_streams(write, read);
            let manual = mode == RoomPermissionMode::Manual;

            let provider = async {
                let init = fixture.recv().await.unwrap();
                assert_eq!(init["method"], "initialize");
                fixture.reply(&init["id"], json!({})).await.unwrap();
                assert_eq!(fixture.recv().await.unwrap()["method"], "initialized");
                let thread = fixture.recv().await.unwrap();
                assert_eq!(
                    thread["method"],
                    if manual {
                        "thread/start"
                    } else {
                        "thread/resume"
                    }
                );
                if !manual {
                    assert_eq!(thread["params"]["threadId"], "thread-1");
                }
                assert_eq!(thread["params"]["approvalPolicy"], approval);
                fixture.reply(&thread["id"], json!({
                    "thread":{"id":"thread-1"},"approvalPolicy":approval,"approvalsReviewer":"user",
                    "sandbox":{"type":sandbox},
                })).await.unwrap();
                let open_turn = fixture.recv().await.unwrap();
                assert_eq!(open_turn["params"]["sandboxPolicy"]["type"], sandbox);
                fixture
                    .reply(&open_turn["id"], json!({"turn":{"id":"turn-1"}}))
                    .await
                    .unwrap();
                let request = if manual {
                    fixture.write(json!({"method":"item/started","params":{"threadId":"thread-1","item":{
                        "type":"fileChange","id":"edit","changes":[{"path":file,"diff":"-original\n+edited"}]
                    }}})).await.unwrap();
                    json!({"id":"approval","method":"item/fileChange/requestApproval","params":{
                        "threadId":"thread-1","turnId":"turn-1","itemId":"edit"
                    }})
                } else {
                    std::fs::write(&file, "edited").unwrap();
                    json!({"id":"approval","method":"item/commandExecution/requestApproval","params":{
                        "threadId":"thread-1","turnId":"turn-1","itemId":"command",
                        "command":"npm test","cwd":project.path()
                    }})
                };
                fixture.write(request).await.unwrap();
                assert_eq!(
                    fixture.recv().await.unwrap()["result"]["decision"],
                    expected
                );
                fixture
                    .write(json!({"method":"turn/completed","params":{
                        "threadId":"thread-1","turn":{"status":"completed"}
                    }}))
                    .await
                    .unwrap();
            };
            let user = async {
                loop {
                    if let Some(card) = hub
                        .permission_requests(&room.code)
                        .unwrap()
                        .into_iter()
                        .find(|card| card.status == "pending")
                    {
                        assert!(card.in_turn && card.provider_approval);
                        assert!(
                            hub.decide_permission(card.id, "always", None, None)
                                .is_err()
                        );
                        hub.decide_permission(
                            card.id,
                            if manual { "deny" } else { "once" },
                            None,
                            None,
                        )
                        .unwrap();
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            let (result, (), ()) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(codex::review_turn(&hub, &job, &mut client), provider, user)
            })
            .await
            .unwrap();
            result.unwrap();
            assert_eq!(
                std::fs::read_to_string(&file).unwrap(),
                if manual { "original" } else { "edited" }
            );
        }
    }
}

#[cfg(test)]
mod live {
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
            &format!("http://127.0.0.1:{port}"),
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
        if std::env::var("STRIX_TEST_AGY_API").as_deref() == Ok("1") {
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
                    RoomPermissionMode::Plan,
                    "Plan to edit the file to contain implemented.",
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
}
