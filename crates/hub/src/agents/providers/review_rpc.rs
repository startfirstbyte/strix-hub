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
    agents::{
        AgentEngine, AgentJob, SaveTaskActivityGuard,
        diagnostics::{OutputActivity, TurnReport},
        proctree,
    },
    hub::Hub,
};

#[cfg(test)]
use super::codex;

pub(super) struct Rpc {
    input: Box<dyn AsyncWrite + Unpin + Send>,
    output: Lines<BufReader<Box<dyn AsyncRead + Unpin + Send>>>,
    next_id: u64,
}

impl Rpc {
    fn new(child: &mut Child, activity: &OutputActivity) -> Result<Self> {
        Ok(Self::from_streams(
            child
                .stdin
                .take()
                .context("Provider stdin is unavailable")?,
            activity.observe(
                child
                    .stdout
                    .take()
                    .context("Provider stdout is unavailable")?,
            ),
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
    adapter: super::ReviewAdapter,
    hub: &Hub,
    engine: &AgentEngine,
    job: &AgentJob,
    cancel: CancellationToken,
    report: &mut TurnReport,
) -> Result<Option<String>> {
    let mut command = adapter.command(job, engine)?;
    let (mut child, mut tree) = proctree::spawn(&mut command)?;
    let process = report.spawned(&child);
    let _activity = hub.begin_activity(job.member_id);
    let _save = SaveTaskActivityGuard {
        hub,
        room_id: job.room_id,
        member_id: job.member_id,
    };
    hub.set_agent_status(job.member_id, "working", child.id())?;
    let mut rpc = Rpc::new(&mut child, &process.output)?;
    let turn = adapter.run(
        hub,
        job,
        &mut rpc,
        #[cfg(windows)]
        cancel.clone(),
    );
    let result = supervise_turn(
        hub,
        job.member_id,
        &mut child,
        turn,
        cancel,
        engine.timeout,
        report,
    )
    .await;
    match (result, tree.memory_limit_note()) {
        (Err(error), Some(memory)) => Err(error.context(memory)),
        (result, _) => result,
    }
}

async fn supervise_turn(
    hub: &Hub,
    member_id: i64,
    child: &mut Child,
    turn: impl Future<Output = Result<Option<String>>>,
    cancel: CancellationToken,
    timeout: std::time::Duration,
    report: &mut TurnReport,
) -> Result<Option<String>> {
    let mut clock = hub.prompt_waits.track_turn(member_id);
    let process = report
        .process
        .as_mut()
        .context("Provider process is unavailable")?;
    let pid = process.pid;
    let activity = process.output.clone();
    let mut stderr = activity.observe(
        child
            .stderr
            .take()
            .context("Provider stderr is unavailable")?,
    );
    let stall = async {
        activity.warn_if_silent(pid).await;
        std::future::pending::<()>().await;
    };
    let drain = async {
        if let Err(error) = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await {
            tracing::warn!(member = member_id, %error, "Could not drain provider stderr");
        }
        std::future::pending::<()>().await;
    };
    let approval_pending = clock.wait_for_approval();
    let exited_during_approval = async {
        let status = child
            .wait()
            .await
            .context("Could not wait for provider exit")?;
        process.exited(status);
        // The protocol loop can still receive buffered output after a normal exit.
        approval_pending.await;
        bail!("Provider exited ({status}) while waiting for approval")
    };
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            report.cancelled();
            Err(anyhow::anyhow!("Cancelled"))
        },
        result = exited_during_approval => result,
        _ = clock.expire_after(timeout) => {
            report.timed_out();
            tracing::warn!(pid, timeout_secs = timeout.as_secs(), "Provider process wait timed out");
            Err(anyhow::anyhow!("Provider turn timed out"))
        },
        _ = drain => unreachable!(),
        result = turn => result,
        _ = stall => unreachable!(),
    };
    // The RPC turn may complete before the provider process exits. Preserve the existing
    // cleanup behavior and record an exit code only when it is already available.
    if let Some(process) = report.process.as_mut()
        && process.status.is_none()
        && let Ok(Some(status)) = child.try_wait()
    {
        process.exited(status);
    }
    hub.drop_prompt_waits(member_id);
    if let Err(error) = hub.expire_provider_approvals(Some(member_id)) {
        tracing::warn!("Agent #{member_id}: could not expire provider approvals: {error}");
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{agents::Provider, hub::NewRoomProvider, permissions::RoomPermissionMode};
    use std::time::Duration;

    #[tokio::test]
    async fn supervise_turn_returns_error_when_process_metadata_is_missing() {
        let hub = Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        );
        #[cfg(windows)]
        let mut command = {
            let mut command = crate::agents::command(Path::new("cmd.exe"));
            command.args(["/D", "/C", "exit 0"]);
            command
        };
        #[cfg(not(windows))]
        let mut command = {
            let mut command = crate::agents::command(Path::new("sh"));
            command.args(["-c", "exit 0"]);
            command
        };
        command.stderr(std::process::Stdio::piped());
        let (mut child, _tree) = proctree::spawn(&mut command).unwrap();
        let mut report = TurnReport::default();
        let err = supervise_turn(
            &hub,
            1,
            &mut child,
            async { Ok(None) },
            CancellationToken::new(),
            Duration::from_secs(1),
            &mut report,
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("Provider process is unavailable"));
    }

    #[tokio::test]
    async fn provider_exit_expires_a_pending_approval() {
        let project = tempfile::tempdir().unwrap();
        let hub = Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        );
        let room = hub
            .create_room("", "Review", project.path().to_str(), "review")
            .unwrap();
        let member = hub
            .launch_agent(&room.code, Provider::Codex, "Coder", None, None)
            .unwrap();
        hub.set_room_permission_mode(&room.code, RoomPermissionMode::Manual)
            .unwrap();
        hub.begin_task_turn(member, &hub.turn_start(member).unwrap())
            .unwrap();

        #[cfg(windows)]
        let mut command = crate::agents::command(Path::new("cmd.exe"));
        #[cfg(windows)]
        command.args(["/D", "/C", "set /p strix_review_exit="]);
        #[cfg(not(windows))]
        let mut command = {
            let mut command = crate::agents::command(Path::new("sh"));
            command.args(["-c", "read -r strix_review_exit"]);
            command
        };
        command
            .stdin(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let (mut child, _tree) = proctree::spawn(&mut command).unwrap();
        let mut report = TurnReport::default();
        report.spawned(&child);
        let mut stdin = child.stdin.take().unwrap();
        let turn = async {
            hub.ask_provider_approval(member, "Bash", "echo ready", None)
                .await?;
            Ok(None)
        };
        let provider_exit = async {
            loop {
                if let Some(card) = hub.permission_requests(&room.code).unwrap().first() {
                    assert!(card.in_turn);
                    assert_eq!(card.status, "pending");
                    stdin.write_all(b"exit\n").await.unwrap();
                    return card.id;
                }
                tokio::task::yield_now().await;
            }
        };
        let (result, card_id) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(
                supervise_turn(
                    &hub,
                    member,
                    &mut child,
                    turn,
                    CancellationToken::new(),
                    Duration::from_secs(60),
                    &mut report,
                ),
                provider_exit,
            )
        })
        .await
        .unwrap();
        let error = result.unwrap_err().to_string();
        assert!(error.contains("while waiting for approval"), "{error}");
        assert_eq!(
            hub.permission_requests(&room.code).unwrap()[0].status,
            "expired"
        );
        assert!(hub.decide_permission(card_id, "once", None, None).is_err());
    }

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
        std::fs::write(project.path().join("context.txt"), "Project context").unwrap();
        for (method, mode, change, refusal, file_exists, tool) in [
            (
                "session/new",
                RoomPermissionMode::AcceptEdits,
                json!({"action":"write","path":"note.txt","content":"ok"}),
                None,
                true,
                "Write",
            ),
            (
                "session/load",
                RoomPermissionMode::Manual,
                json!({"action":"delete","path":"note.txt"}),
                Some("BLOCKED: Edit declined"),
                true,
                "Delete",
            ),
            (
                "session/load",
                RoomPermissionMode::AcceptEdits,
                json!({"action":"command","script":"Set-Content marker.txt test"}),
                Some("BLOCKED: Command declined"),
                true,
                "Shell",
            ),
            (
                "session/load",
                RoomPermissionMode::AcceptEdits,
                json!({"action":"delete","path":"note.txt"}),
                None,
                false,
                "Delete",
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
            let _activity = hub.begin_activity(member);
            let job = hub.agent_job(member).unwrap().unwrap();
            let (client, fixture) = tokio::io::duplex(32 * 1024);
            let (read, write) = tokio::io::split(client);
            let mut client = Rpc::from_streams(write, read);
            let (read, write) = tokio::io::split(fixture);
            let mut fixture = Rpc::from_streams(write, read);
            let reads = if method == "session/new" { 23 } else { 1 };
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
                    let read = json!({"action":"read","path":"context.txt"});
                    for action in std::iter::repeat_n(read, reads)
                        .chain([change])
                        .chain(answer)
                    {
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
                    super::super::antigravity_review::review_turn(
                        &hub,
                        &job,
                        &mut client,
                        CancellationToken::new()
                    ),
                    provider,
                    user
                )
            })
            .await
            .unwrap();
            assert_eq!(result.unwrap().as_deref(), Some(refusal.unwrap_or("done")));
            assert_eq!(project.path().join("note.txt").exists(), file_exists);
            assert!(!project.path().join("marker.txt").exists());
            let activity = hub.snapshot_activity(member).unwrap();
            assert_eq!(activity.total_tools as usize, reads + 1);
            let recent = &activity.recent[activity.recent.len() - 2..];
            assert_eq!(recent[0].tool, "Read");
            assert_eq!(recent[0].detail, "context.txt");
            assert_eq!(recent[1].tool, tool);
        }
    }

    #[tokio::test]
    async fn restart_during_isolated_session_setup_preserves_the_reset() {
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
        for empty_session in [true, false] {
            let cancel = CancellationToken::new();
            if empty_session {
                hub.agent_runs
                    .lock()
                    .unwrap()
                    .insert(member, cancel.clone());
            } else {
                // Exercise the stored session check independently of cancellation.
                hub.set_agent_session(member, "native-session").unwrap();
            }
            let mut job = hub.agent_job(member).unwrap().unwrap();
            job.permission_mode = Some(RoomPermissionMode::Manual);
            let (client, fixture) = tokio::io::duplex(4096);
            let (read, write) = tokio::io::split(client);
            let mut client = Rpc::from_streams(write, read);
            let provider = async {
                let (read, write) = tokio::io::split(fixture);
                let mut fixture = Rpc::from_streams(write, read);
                for (method, value) in [
                    ("initialize", json!({"protocolVersion":1})),
                    ("session/new", json!({"sessionId":"stale"})),
                    ("session/set_mode", json!({})),
                ] {
                    let request = fixture.recv().await.unwrap();
                    assert_eq!(request["method"], method);
                    if method == "session/set_mode" {
                        hub.restart_agent(member).unwrap();
                    }
                    fixture.reply(&request["id"], value).await.unwrap();
                }
            };
            let (result, ()) = tokio::join!(
                super::super::antigravity_review::review_turn(&hub, &job, &mut client, cancel),
                provider,
            );
            assert!(result.is_err());
            assert!(hub.agent_job(member).unwrap().unwrap().session.is_none());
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
        hub.set_agent_session(member, "native-session").unwrap();
        let key = hub.agent_job(member).unwrap().unwrap().key;
        hub.post_user(&room.code, "Describe the project").unwrap();
        let native_briefing = hub.read(&key).unwrap();
        assert!(native_briefing.contains("Describe the project"));
        assert!(!hub.read(&key).unwrap().contains("Describe the project"));
        hub.conn()
            .execute(
                "UPDATE rooms SET permission_mode='accept_edits' WHERE id=?1",
                [room.id],
            )
            .unwrap();
        hub.post_user(&room.code, "Implement the plan").unwrap();

        for (disconnect, rollover) in [(true, false), (false, false), (false, true)] {
            if rollover {
                hub.set_room_permission_mode(&room.code, RoomPermissionMode::Auto)
                    .unwrap();
                hub.note_session_size(
                    member,
                    crate::agents::SessionSize::Exact(crate::agents::session_rollover_limit()),
                )
                .unwrap();
            }
            let turn = hub.turn_start(member).unwrap();
            hub.begin_task_turn(member, &turn).unwrap();
            let mut job = hub.agent_job(member).unwrap().unwrap();
            if rollover {
                assert!(!hub.roll_large_session(&mut job, 1).unwrap());
                assert_eq!(job.session.as_deref(), Some("isolated:worker"));
            }
            let session = if rollover { "replacement" } else { "worker" };
            let (client, fixture) = tokio::io::duplex(32 * 1024);
            let (read, write) = tokio::io::split(client);
            let mut client = Rpc::from_streams(write, read);
            let provider = async {
                let (read, write) = tokio::io::split(fixture);
                let mut fixture = Rpc::from_streams(write, read);
                for (method, value) in [
                    ("initialize", json!({"protocolVersion":1})),
                    (
                        if disconnect || rollover {
                            "session/new"
                        } else {
                            "session/load"
                        },
                        json!({"sessionId":session}),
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
                assert!(text.contains("Implement the plan"));
                hub.post_user(&room.code, "Include the layout").unwrap();
                fixture.write(json!({"method":"session/update","params":{
                    "sessionId":session,"update":{"sessionUpdate":"agent_message_chunk",
                    "content":{"type":"text","text":"{\"action\":\"answer\",\"text\":\"done\"}"}}
                }})).await.unwrap();
                fixture
                    .reply(&request["id"], json!({"stopReason":"end_turn"}))
                    .await
                    .unwrap();
            };
            let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
                tokio::join!(
                    super::super::antigravity_review::review_turn(
                        &hub,
                        &job,
                        &mut client,
                        CancellationToken::new()
                    ),
                    provider,
                )
            })
            .await
            .unwrap();
            assert_eq!(result.is_err(), disconnect, "{result:?}");
            assert!(hub.has_wake(member).unwrap());
            let (stored, tokens): (String, i64) = hub
                .conn()
                .query_row(
                    "SELECT cli_session_id, session_tokens FROM members WHERE id = ?1",
                    [member],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(stored, format!("isolated:{session}"));
            if disconnect {
                assert_eq!(tokens, 0);
            } else {
                assert!((1..crate::agents::session_rollover_limit()).contains(&tokens));
            }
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

        let master = hub
            .members(&room.code)
            .unwrap()
            .into_iter()
            .find(|m| m.master)
            .unwrap();
        let key = hub.agent_job(master.id).unwrap().unwrap().key;
        let specs: Vec<crate::tasks::TaskSpec> = serde_json::from_value(json!([
            {"ref":"edit","label":"Code","title":"Edit note"},
            {"label":"Code","title":"Verify note","after":["edit"]}
        ]))
        .unwrap();
        hub.create_tasks(&key, &specs).unwrap();
        hub.dispatch_for_test(&room.code);

        for (mode, approval, expected, sandbox, oversized_edit, disconnect) in [
            (
                RoomPermissionMode::Manual,
                "untrusted",
                "decline",
                "readOnly",
                false,
                None,
            ),
            (
                RoomPermissionMode::Auto,
                "on-request",
                "accept",
                "workspaceWrite",
                false,
                None,
            ),
            (
                RoomPermissionMode::AcceptEdits,
                "on-request",
                "accept",
                "workspaceWrite",
                false,
                None,
            ),
            (
                RoomPermissionMode::AcceptEdits,
                "on-request",
                "accept",
                "workspaceWrite",
                false,
                Some("failed"),
            ),
            (
                RoomPermissionMode::AcceptEdits,
                "on-request",
                "accept",
                "workspaceWrite",
                false,
                Some("unconfirmed"),
            ),
            (
                RoomPermissionMode::Manual,
                "untrusted",
                "decline",
                "readOnly",
                true,
                None,
            ),
        ] {
            hub.set_room_permission_mode(&room.code, mode).unwrap();
            let turn = hub.turn_start(member).unwrap();
            hub.begin_task_turn(member, &turn).unwrap();
            let mut job = hub.agent_job(member).unwrap().unwrap();
            job.permission_mode = turn.permission_mode;
            let tokens = || {
                hub.conn()
                    .query_row(
                        "SELECT session_tokens FROM members WHERE id = ?1",
                        [member],
                        |row| row.get::<_, i64>(0),
                    )
                    .unwrap()
            };
            let before = tokens();
            let card_count = hub.permission_requests(&room.code).unwrap().len();
            let (client, fixture) = tokio::io::duplex(32 * 1024);
            let (read, write) = tokio::io::split(client);
            let mut client = Rpc::from_streams(write, read);
            let (read, write) = tokio::io::split(fixture);
            let mut fixture = Rpc::from_streams(write, read);
            let manual = mode == RoomPermissionMode::Manual;
            let auto = mode == RoomPermissionMode::Auto;

            let provider = async {
                let init = fixture.recv().await.unwrap();
                assert_eq!(init["method"], "initialize");
                fixture.reply(&init["id"], json!({})).await.unwrap();
                assert_eq!(fixture.recv().await.unwrap()["method"], "initialized");
                if auto {
                    let requirements = fixture.recv().await.unwrap();
                    assert_eq!(requirements["method"], "configRequirements/read");
                    fixture
                        .reply(&requirements["id"], json!({"requirements":null}))
                        .await
                        .unwrap();
                    let config = fixture.recv().await.unwrap();
                    assert_eq!(config["method"], "config/read");
                    assert_eq!(config["params"]["includeLayers"], true);
                    fixture
                        .reply(
                            &config["id"],
                            json!({
                                "config":{"mcp_servers":{"strix":{}}},
                                "layers":[{"name":{"type":"user","file":project.path().join("config.toml")}}]
                            }),
                        )
                        .await
                        .unwrap();
                }
                let thread = fixture.recv().await.unwrap();
                assert_eq!(
                    thread["method"],
                    if job.session.is_some() {
                        "thread/resume"
                    } else {
                        "thread/start"
                    }
                );
                if job.session.is_some() {
                    assert_eq!(thread["params"]["threadId"], "thread-1");
                }
                assert_eq!(thread["params"]["approvalPolicy"], approval);
                fixture
                    .reply(
                        &thread["id"],
                        json!({
                            "thread":{"id":"thread-1"},"approvalPolicy":approval,
                            "approvalsReviewer":if auto { "auto_review" } else { "user" },
                            "sandbox":{"type":sandbox,"networkAccess":false},
                        }),
                    )
                    .await
                    .unwrap();
                let open_turn = fixture.recv().await.unwrap();
                assert_eq!(open_turn["params"]["sandboxPolicy"]["type"], sandbox);
                assert_eq!(open_turn["params"]["sandboxPolicy"]["networkAccess"], false);
                fixture
                    .reply(&open_turn["id"], json!({"turn":{"id":"turn-1"}}))
                    .await
                    .unwrap();
                let request = if manual {
                    let diff = if oversized_edit {
                        format!("-original\n+{}", "é".repeat(10_001))
                    } else {
                        "-original\n+edited".into()
                    };
                    fixture.write(json!({"method":"item/started","params":{"threadId":"thread-1","item":{
                        "type":"fileChange","id":"edit","changes":[{"path":file,"kind":{"type":"update","move_path":null},"diff":diff}]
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
                if disconnect == Some("failed") {
                    drop(fixture);
                    return;
                }
                assert_eq!(
                    fixture.recv().await.unwrap()["result"]["decision"],
                    expected
                );
                if oversized_edit || disconnect.is_some() {
                    drop(fixture);
                    return;
                }
                if manual {
                    fixture
                        .write(json!({"method":"item/completed","params":{
                            "threadId":"thread-1","turnId":"turn-1",
                            "item":{"type":"agentMessage","text":"The edit was denied."}
                        }}))
                        .await
                        .unwrap();
                } else {
                    fixture
                        .write(json!({"method":"serverRequest/resolved","params":{
                            "threadId":"thread-1","requestId":"approval"
                        }}))
                        .await
                        .unwrap();
                    fixture
                        .write(json!({"method":"item/completed","params":{
                            "threadId":"thread-1","turnId":"turn-1",
                            "item":{"id":"command","type":"commandExecution","status":"failed"}
                        }}))
                        .await
                        .unwrap();
                }
                fixture
                    .write(json!({"method":"turn/completed","params":{
                        "threadId":"thread-1","turn":{"status":"completed"}
                    }}))
                    .await
                    .unwrap();
            };
            let user = async {
                if oversized_edit {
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
                        if manual {
                            assert!(card.command.starts_with("Update "));
                            assert!(card.command.contains("-original\n+edited"));
                        } else {
                            assert_eq!(card.command, "npm test");
                            assert_eq!(card.reason.as_deref(), Some("Working directory: ."));
                        }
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
                        if manual {
                            let messages = hub.messages(&room.code, 0).unwrap();
                            let event = &messages.last().unwrap().body;
                            assert!(
                                event.contains("Update ") && !event.contains("-original"),
                                "{event}"
                            );
                        }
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
            let growth = if result.is_ok() {
                crate::agents::AGY_TURN_TOKENS
            } else {
                0
            };
            assert_eq!(tokens(), before + growth);
            if let Some(expected_delivery) = disconnect {
                assert!(result.is_err());
                hub.reset_interrupted_turns().unwrap();
                let cards = hub.permission_requests(&room.code).unwrap();
                let card = cards.last().unwrap();
                assert_eq!(card.status, "approved_once");
                assert_eq!(card.delivery.as_deref(), Some(expected_delivery));
                assert!(hub.decide_permission(card.id, "once", None, None).is_err());
            } else if oversized_edit {
                let error = result.unwrap_err();
                assert!(
                    error.to_string().contains("20000-byte review limit"),
                    "{error}"
                );
                assert_eq!(
                    hub.permission_requests(&room.code).unwrap().len(),
                    card_count
                );
            } else {
                let reply = result.unwrap();
                if manual {
                    let text = reply.as_deref().unwrap();
                    assert!(text.contains("The edit was denied."));
                    hub.settle_task_turn(
                        member,
                        std::time::Instant::now(),
                        false,
                        &turn,
                        Some((text, None)),
                        None,
                    )
                    .unwrap();
                    let plans = hub.room_tasks(&room.code).unwrap();
                    assert_eq!(plans[0].tasks[0].state, "blocked");
                    assert_eq!(plans[0].tasks[1].state, "waiting_dep");
                } else {
                    assert!(reply.is_none());
                }
                let cards = hub.permission_requests(&room.code).unwrap();
                let card = cards.last().unwrap();
                assert!(hub.decide_permission(card.id, "once", None, None).is_err());
                assert_eq!(card.delivery.as_deref(), (!manual).then_some("delivered"));
            }
            assert_eq!(
                std::fs::read_to_string(&file).unwrap(),
                if manual && !oversized_edit {
                    "original"
                } else {
                    "edited"
                }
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
}
