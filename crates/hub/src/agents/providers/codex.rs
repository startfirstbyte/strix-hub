//! Codex CLI adapter. Credentials stay in the CLI's own auth store.
use super::review_rpc::{Rpc, inside_project, mcp_server};
use crate::agents::{
    AGY_TURN_TOKENS, AgentEngine, AgentJob, AnswerJob, AuthStatus, SessionSize, command,
};
use crate::hub::Hub;
use crate::permissions::RoomPermissionMode;
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio_util::sync::CancellationToken;

const RESTRICTED_FEATURE_FLAGS: [&str; 6] = [
    "--disable",
    "hooks",
    "--disable",
    "plugins",
    "--disable",
    "apps",
];

/// Codex runs MCP tools inside its `exec` tool, which hands a running call back to the model every
/// 30 seconds. A small model can stop waiting there and end the turn, which drops the approval
/// card the call was waiting on. Strix tools are called directly instead, so a call lasts until it
/// answers or reaches `tool_timeout_sec`.
const STRIX_TOOLS_DIRECT: &str = r#"features.code_mode.direct_only_tool_namespaces=["mcp__strix"]"#;

pub(super) fn review_command(
    job: &AgentJob,
    engine: &AgentEngine,
) -> Result<tokio::process::Command> {
    let program = engine
        .codex
        .clone()
        .or_else(find_cli)
        .context("Could not find the Codex CLI")?;
    let (url, auth) = mcp_server(engine)?;
    let token = auth
        .strip_prefix("Bearer ")
        .context("Missing Strix MCP token")?;
    let mut cmd = command(&program);
    cmd.args(["-c", &format!(
        "mcp_servers.strix={{url={},bearer_token_env_var=\"STRIX_MCP_TOKEN\",required=true,default_tools_approval_mode=\"approve\",tool_timeout_sec={}}}",
        serde_json::to_string(&url)?,
        crate::permissions::MCP_CALL_BUDGET.as_secs(),
    )]).args(["-c", STRIX_TOOLS_DIRECT]).args(["app-server", "--listen", "stdio://"])
        .env("STRIX_MCP_TOKEN", token).current_dir(&job.folder);
    if restricted_profile(job) {
        cmd.args(RESTRICTED_FEATURE_FLAGS)
            .args(["-c", "sandbox_workspace_write.network_access=false"])
            // Search OpenAI's index without fetching arbitrary pages, which would leave
            // the machine with no card. This also overrides a configured `live`.
            .args(["-c", r#"web_search="cached""#]);
    }
    Ok(cmd)
}

fn restricted_profile(job: &AgentJob) -> bool {
    job.has_restricted_label_access() || job.permission_mode == Some(RoomPermissionMode::Auto)
}

/// Returns the external MCP servers this turn must switch off. Writers keep their configured
/// servers, as "Approve for me" does. Read-only members get Strix only, because an MCP server
/// runs outside the sandbox.
fn validate_restricted_profile(
    requirements: &Value,
    response: &Value,
    writer: bool,
) -> Result<Vec<String>> {
    ensure!(
        requirements.get("requirements").is_some_and(Value::is_null),
        "Codex has managed requirements"
    );
    let servers = response["config"]["mcp_servers"]
        .as_object()
        .context("Could not verify the Codex MCP servers")?;
    ensure!(
        servers.get("strix").is_some_and(Value::is_object),
        "Could not verify the Strix MCP server in the Codex configuration"
    );
    if writer {
        return Ok(Vec::new());
    }
    Ok(servers
        .iter()
        .filter(|(name, server)| *name != "strix" && server["enabled"] != false)
        .map(|(name, _)| name.clone())
        .collect())
}

/// Codex ignores an override it cannot match to a server, so read back what the thread runs.
async fn ensure_external_servers_off(rpc: &mut Rpc, thread: &str) -> Result<()> {
    let mut params = json!({"threadId": thread});
    loop {
        let page = rpc.request("mcpServerStatus/list", params.clone()).await?;
        let servers = page["data"]
            .as_array()
            .context("Codex did not report its MCP servers")?;
        ensure!(
            servers
                .iter()
                .all(|server| server["name"] == "strix" || server["runtimeStatus"] == "disabled"),
            "Codex did not switch off the external MCP servers for this read-only turn"
        );
        if page["nextCursor"].is_null() {
            return Ok(());
        }
        params["cursor"] = page["nextCursor"].clone();
    }
}

struct ReviewThread {
    id: String,
    approval: &'static str,
    writable: bool,
}

/// Auto writers use Codex's "Approve for me"; every other turn asks the user.
fn reviewer(job: &AgentJob) -> &'static str {
    if job.permission_mode == Some(RoomPermissionMode::Auto) && job.can_write {
        "auto_review"
    } else {
        "user"
    }
}

fn review_thread_params(job: &AgentJob) -> (&'static str, Value, &'static str, bool) {
    let approval = if restricted_profile(job) && !job.can_write {
        "never"
    } else {
        "on-request"
    };
    let writable = job.can_write;
    let mut params = json!({
        "cwd": job.folder,
        "approvalPolicy": approval,
        "approvalsReviewer": reviewer(job),
        "sandbox": if writable { "workspace-write" } else { "read-only" },
    });
    if let Some(model) = &job.model {
        params["model"] = json!(model);
    }
    let method = if let Some(session) = &job.session {
        params["threadId"] = json!(session);
        params["excludeTurns"] = json!(true);
        "thread/resume"
    } else {
        "thread/start"
    };
    (method, params, approval, writable)
}

async fn open_review_thread(job: &AgentJob, rpc: &mut Rpc) -> Result<ReviewThread> {
    rpc.request(
        "initialize",
        json!({"clientInfo":{"name":"strix","title":"Strix","version":env!("CARGO_PKG_VERSION")}}),
    )
    .await?;
    rpc.notify("initialized").await?;
    let requirements = rpc.request("configRequirements/read", json!({})).await?;
    let config = rpc
        .request(
            "config/read",
            json!({"cwd":job.folder,"includeLayers":true}),
        )
        .await?;
    // The room shows only the outermost message, so it has to carry the reason.
    let external = validate_restricted_profile(&requirements, &config, job.can_write)
        .map_err(|e| anyhow!("Could not verify the restricted Codex profile: {e}"))?;
    let (method, mut params, approval, writable) = review_thread_params(job);
    if !external.is_empty() {
        let off = external
            .iter()
            .map(|name| (format!("mcp_servers.{name}.enabled"), Value::Bool(false)));
        params["config"] = Value::Object(off.collect());
    }
    let started = rpc.request(method, params).await?;
    validate_review_policy(&started, approval, writable, reviewer(job))?;
    let id = started["thread"]["id"]
        .as_str()
        .context("Codex did not return a thread ID")?
        .to_owned();
    if !external.is_empty() {
        ensure_external_servers_off(rpc, &id).await?;
    }
    Ok(ReviewThread {
        id,
        approval,
        writable,
    })
}

fn validate_review_policy(
    started: &Value,
    approval: &str,
    writable: bool,
    reviewer: &str,
) -> Result<()> {
    let sandbox_type = if writable {
        "workspaceWrite"
    } else {
        "readOnly"
    };
    if started["approvalPolicy"] != approval
        || started["approvalsReviewer"]
            .as_str()
            .is_some_and(|actual| actual != reviewer)
        || started["sandbox"]["type"] != sandbox_type
    {
        bail!("Codex cannot enforce this room's approval policy. Choose another permission mode.");
    }
    ensure!(
        started["approvalsReviewer"] == reviewer && started["sandbox"]["networkAccess"] == false,
        "The restricted Codex profile requires its configured reviewer and a sandbox with networking disabled"
    );
    Ok(())
}

struct Delivery {
    request: Value,
    item: Value,
    card: i64,
    resolved: bool,
}

pub(super) async fn review_turn(
    hub: &std::sync::Arc<Hub>,
    job: &AgentJob,
    rpc: &mut Rpc,
    cancel: &CancellationToken,
) -> Result<Option<String>> {
    let ReviewThread {
        id,
        approval,
        writable,
    } = open_review_thread(job, rpc).await?;
    let thread = id.as_str();
    let mut turn = json!({
        "threadId":thread,
        "input":[{"type":"text","text":crate::agents::prompt(job),"textElements":[]}],
        "approvalPolicy":approval,
        "approvalsReviewer":reviewer(job),
        "sandboxPolicy": if writable {
            json!({"type":"workspaceWrite","writableRoots":[job.folder],"networkAccess":false})
        } else {
            json!({"type":"readOnly","networkAccess":false})
        },
    });
    if let Some(effort) = &job.effort {
        turn["effort"] = json!(effort);
    }
    let request = rpc.send("turn/start", turn).await?;
    let mut state = ReviewTurn::default();
    loop {
        let message = rpc.recv().await?;
        let method = message["method"].as_str().unwrap_or_default();
        let params = &message["params"];
        if let Some(id) = message.get("id") {
            if method.is_empty() {
                if id.as_u64() == Some(request) {
                    hub.save_turn_session(job.member_id, thread, cancel)?;
                    state.start_response(message)?;
                }
            } else {
                state
                    .server_request(hub, job, rpc, thread, &message)
                    .await?;
            }
            continue;
        }
        if params["threadId"] != thread {
            continue;
        }
        match method {
            "serverRequest/resolved" => state.resolve_request(params),
            "turn/started" => state.turn_id = params["turn"]["id"].as_str().map(str::to_owned),
            "item/started" | "item/completed" => state.item_event(hub, job, method, &message)?,
            "turn/completed" => return state.complete(hub, job, thread, params, cancel),
            _ => {}
        }
    }
}

#[derive(Default)]
struct ReviewTurn {
    turn_id: Option<String>,
    deliveries: Vec<Delivery>,
    declined: bool,
    changes: std::collections::HashMap<String, Value>,
    reply: Option<String>,
}

impl ReviewTurn {
    fn start_response(&mut self, message: Value) -> Result<()> {
        let response = Rpc::result(message, "turn/start")?;
        if let Some(id) = response["turn"]["id"].as_str() {
            self.turn_id = Some(id.to_owned());
        }
        Ok(())
    }

    async fn server_request(
        &mut self,
        hub: &std::sync::Arc<Hub>,
        job: &AgentJob,
        rpc: &mut Rpc,
        thread: &str,
        message: &Value,
    ) -> Result<()> {
        let id = &message["id"];
        let method = message["method"].as_str().unwrap_or_default();
        let params = &message["params"];
        let matching = params["threadId"] == thread
            && self
                .turn_id
                .as_deref()
                .is_some_and(|turn| params["turnId"] == turn);
        let summary = matching
            .then(|| codex_approval(method, params, &self.changes, job))
            .flatten();
        if matches!(
            method,
            "item/commandExecution/requestApproval" | "item/fileChange/requestApproval"
        ) {
            let decision = match summary {
                Some((tool, summary, reason)) => {
                    hub.provider_approval_id(job.member_id, tool, &summary, reason.as_deref())
                        .await
                }
                None => {
                    use crate::permissions::DenialSource;
                    let source = if !matching {
                        DenialSource::TurnEnded
                    } else if !job.can_write {
                        DenialSource::WritePolicy
                    } else {
                        DenialSource::NotReviewable
                    };
                    let tool = if method == "item/fileChange/requestApproval" {
                        "Edit"
                    } else {
                        "Bash"
                    };
                    hub.log_blocked_action(source, tool, job.member_id, job.room_id);
                    Ok(None)
                }
            };
            let card = decision.as_ref().ok().copied().flatten();
            self.declined |= matching && card.is_none();
            let sent = rpc
                .reply(
                    id,
                    json!({"decision": if card.is_some() { "accept" } else { "decline" }}),
                )
                .await;
            if let Some(card) = card {
                if sent.is_err() {
                    hub.finish_delivery(card, "failed")?;
                } else {
                    self.deliveries.push(Delivery {
                        request: id.clone(),
                        item: params["itemId"].clone(),
                        card,
                        resolved: false,
                    });
                }
            }
            sent?;
            decision?;
        } else {
            rpc.reject(id).await?;
        }
        Ok(())
    }

    fn resolve_request(&mut self, params: &Value) {
        for delivery in &mut self.deliveries {
            if delivery.request == params["requestId"] {
                delivery.resolved = true;
            }
        }
    }

    fn item_event(
        &mut self,
        hub: &Hub,
        job: &AgentJob,
        method: &str,
        message: &Value,
    ) -> Result<()> {
        let params = &message["params"];
        // Resolution alone can also mean the server cleared an interrupted request.
        if method == "item/completed"
            && self
                .turn_id
                .as_deref()
                .is_some_and(|id| params["turnId"] == id)
            && matches!(
                params["item"]["status"].as_str(),
                Some("completed" | "failed")
            )
        {
            for delivery in &self.deliveries {
                if delivery.resolved && delivery.item == params["item"]["id"] {
                    hub.finish_delivery(delivery.card, "delivered")?;
                }
            }
        }
        hub.note_agent_output(job.member_id, &serde_json::to_vec(message)?);
        let item = &params["item"];
        match method {
            "item/started" if item["type"] == "fileChange" => {
                if let Some(id) = item["id"].as_str() {
                    self.changes.insert(id.to_owned(), item["changes"].clone());
                }
            }
            "item/completed" if item["type"] == "agentMessage" => {
                self.reply = item["text"].as_str().map(str::to_owned)
            }
            "item/completed" if item["type"] == "fileChange" => {
                if let Some(id) = item["id"].as_str() {
                    self.changes.remove(id);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn complete(
        self,
        hub: &Hub,
        job: &AgentJob,
        thread: &str,
        params: &Value,
        cancel: &CancellationToken,
    ) -> Result<Option<String>> {
        if params["turn"]["status"] != "completed" {
            bail!(
                "{}",
                params["turn"]["error"]["message"]
                    .as_str()
                    .unwrap_or("Codex did not complete the turn")
            );
        }
        hub.save_turn_session(job.member_id, thread, cancel)?;
        let opened = json!({"type":"thread.started","thread_id":thread});
        let mut events = serde_json::to_vec(&opened)?;
        events.extend_from_slice(b"\n{\"type\":\"turn.completed\"}\n");
        if let Some(size) = session_size(hub, job, &events) {
            hub.note_session_size_if_current(job.member_id, thread, size)?;
        }
        // A completed RPC turn can still describe a declined action in ordinary prose.
        if self.declined
            && crate::lock_or_recover(&hub.active_turns, "active_turns")
                .get(&job.member_id)
                .is_some_and(|turn| turn.exec_task_id.is_some())
        {
            let mut blocked = String::from("BLOCKED: Codex action declined.");
            if let Some(detail) = self.reply.as_deref().filter(|text| !text.trim().is_empty()) {
                blocked.push(' ');
                blocked.push_str(detail);
            }
            return Ok(Some(blocked));
        }
        Ok(self.reply)
    }
}

fn codex_approval(
    method: &str,
    params: &Value,
    changes: &std::collections::HashMap<String, Value>,
    job: &AgentJob,
) -> Option<(&'static str, String, Option<String>)> {
    if !job.can_write {
        return None;
    }
    let reason = params["reason"].as_str();
    match method {
        "item/commandExecution/requestApproval" => {
            if !params["networkApprovalContext"].is_null() {
                return None;
            }
            let cwd = params["cwd"].as_str()?;
            let command = params["command"].as_str()?;
            if !inside_project(&job.folder, cwd) {
                return None;
            }
            let root = job.folder.canonicalize().ok()?;
            let directory = job.folder.join(cwd).canonicalize().ok()?;
            let relative = directory.strip_prefix(root).ok()?.to_str()?;
            let relative = if relative.is_empty() { "." } else { relative };
            let mut context = format!("Working directory: {relative}");
            if let Some(reason) = reason {
                context.push('\n');
                context.push_str(reason);
            }
            Some(("Bash", command.to_owned(), Some(context)))
        }
        "item/fileChange/requestApproval" => {
            let changes = changes.get(params["itemId"].as_str()?)?.as_array()?;
            let summaries = changes
                .iter()
                .map(|change| {
                    let path = change["path"].as_str()?;
                    if !inside_project(&job.folder, path) {
                        return None;
                    }
                    let destination = change["kind"]["move_path"]
                        .as_str()
                        .or_else(|| change["kind"]["movePath"].as_str());
                    let label = match (change["kind"]["type"].as_str()?, destination) {
                        ("add", None) => format!("Add {path}"),
                        ("delete", None) => format!("Delete {path}"),
                        ("update", None) => format!("Update {path}"),
                        ("update", Some(to)) if inside_project(&job.folder, to) => {
                            format!("Move {path} → {to}")
                        }
                        _ => return None,
                    };
                    Some(format!("{label}\n{}", change["diff"].as_str()?))
                })
                .collect::<Option<Vec<_>>>()?;
            if summaries.is_empty() {
                return None;
            }
            Some(("Edit", summaries.join("\n\n"), reason.map(str::to_owned)))
        }
        _ => None,
    }
}

mod discovery;
mod mount_points;
pub(crate) use discovery::*;
pub(in crate::agents) use mount_points::MountPoints;

pub(crate) async fn auth(program: &Path) -> Option<AuthStatus> {
    let mut cmd = command(program);
    cmd.args(["login", "status"]).stdin(Stdio::null());
    let out = tokio::time::timeout(Duration::from_secs(20), cmd.output())
        .await
        .ok()?
        .ok()?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
    .to_lowercase();
    let logged_in = if text.contains("not logged in") {
        false
    } else if out.status.success() && text.contains("logged in") {
        true
    } else {
        return None;
    };
    Some(AuthStatus {
        logged_in,
        expires_at: None,
    })
}

/// An answer run: a read-only sandbox that never asks, and nothing saved. The user's config
/// could add MCP servers, which run outside the sandbox, and their execpolicy rules could let
/// a command past it, so the run loads neither. It takes only the Windows sandbox from them.
pub(super) fn answer_command(
    job: &AnswerJob,
    eng: &AgentEngine,
) -> Result<tokio::process::Command> {
    let program = eng
        .codex
        .clone()
        .or_else(find_cli)
        .context("Could not find codex. Install the Codex CLI and sign in")?;
    let mut cmd = command(&program);
    cmd.args([
        "exec",
        "--sandbox",
        "read-only",
        "--json",
        "--skip-git-repo-check",
    ])
    .args(["--ephemeral", "--ignore-user-config", "--ignore-rules"])
    .args(["-c", r#"approval_policy="never""#])
    .args(["-c", r#"web_search="cached""#])
    .args(RESTRICTED_FEATURE_FLAGS);
    let config =
        codex_home().and_then(|home| std::fs::read_to_string(home.join("config.toml")).ok());
    if let Some(sandbox) = config.as_deref().and_then(windows_sandbox) {
        cmd.args(["-c", &format!(r#"windows.sandbox="{sandbox}""#)]);
    }
    if let Some(model) = &job.model {
        cmd.args(["--model", model]);
    }
    if let Some(effort) = &job.effort {
        cmd.arg("-c").arg(format!(
            "model_reasoning_effort={}",
            serde_json::to_string(effort)?
        ));
    }
    cmd.arg("-").current_dir(&job.folder);
    Ok(cmd)
}

/// The Windows sandbox the user set up. Without it Codex blocks every command on Windows,
/// reads too, and a run could not look at the project.
fn windows_sandbox(config: &str) -> Option<&'static str> {
    let mut table = "";
    for line in config.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.starts_with('[') {
            table = line;
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let sets_it = (table == "[windows]" && key.trim() == "sandbox")
            || (table.is_empty() && key.trim() == "windows.sandbox");
        if sets_it {
            let value = value.trim().trim_matches(['"', '\'']);
            return ["elevated", "unelevated"]
                .into_iter()
                .find(|known| *known == value);
        }
    }
    None
}

pub(crate) fn build_command(job: &AgentJob, eng: &AgentEngine) -> Result<tokio::process::Command> {
    let full_access = job.permission_mode == Some(RoomPermissionMode::FullAccess);
    ensure!(
        !full_access || job.can_write,
        "Full access requires a writer"
    );
    let prog = eng
        .codex
        .clone()
        .or_else(find_cli)
        .context("Could not find codex. Install the Codex CLI and sign in")?;
    let config: Value = serde_json::from_slice(&std::fs::read(&eng.claude_mcp)?)?;
    let server = &config["mcpServers"]["strix"];
    let url = server["url"].as_str().context("Missing Strix MCP URL")?;
    let token = server["headers"]["Authorization"]
        .as_str()
        .and_then(|s| s.strip_prefix("Bearer "))
        .context("Missing Strix MCP token")?;
    let mut cmd = command(&prog);
    cmd.arg("exec");
    if job.permission_mode.is_some() {
        // Pass the sandbox before resume so it replaces the saved session policy.
        cmd.args([
            "--sandbox",
            if full_access {
                "danger-full-access"
            } else if job.can_write {
                "workspace-write"
            } else {
                "read-only"
            },
        ]);
    }
    if let Some(session) = &job.session {
        cmd.args(["resume", session]);
    }
    cmd.args([
        "--json",
        "--skip-git-repo-check",
        "-c",
        "approval_policy=\"never\"",
    ]);
    if job.permission_mode.is_none() {
        cmd.args([
            "-c",
            if job.can_write {
                "sandbox_mode=\"workspace-write\""
            } else {
                "sandbox_mode=\"read-only\""
            },
        ]);
    }
    cmd
        // Override the whole Strix entry so a stale user entry cannot change its transport.
        // Strix MCP checks permissions before performing its own actions.
        .arg("-c")
        .arg(format!(
            "mcp_servers.strix={{url={},bearer_token_env_var=\"STRIX_MCP_TOKEN\",required=true,default_tools_approval_mode=\"approve\",tool_timeout_sec={}}}",
            serde_json::to_string(url)?,
            crate::permissions::MCP_CALL_BUDGET.as_secs()
        ))
        .args(["-c", STRIX_TOOLS_DIRECT])
        .env("STRIX_MCP_TOKEN", token);
    if let Some(model) = &job.model {
        cmd.args(["--model", model]);
    }
    if let Some(effort) = &job.effort {
        cmd.arg("-c").arg(format!(
            "model_reasoning_effort={}",
            serde_json::to_string(effort)?
        ));
    }
    cmd.arg("-").current_dir(&job.folder);
    Ok(cmd)
}

fn events(stdout: &[u8]) -> impl Iterator<Item = Value> + '_ {
    stdout
        .split(|b| *b == b'\n')
        .filter_map(|line| serde_json::from_slice(line).ok())
}

/// The session ID in one line of output, which `codex exec` reports as its turn starts.
pub(crate) fn reported_session(line: &[u8]) -> Option<String> {
    let event = events(line).next()?;
    (event["type"] == "thread.started")
        .then(|| event["thread_id"].as_str())
        .flatten()
        .filter(|id| !id.is_empty())
        .map(String::from)
}

pub(crate) fn parse_output(
    ok: bool,
    stdout: &[u8],
    stderr: &[u8],
) -> (Option<String>, Option<String>) {
    let mut session = None;
    let mut completed = false;
    let mut error = None;
    for event in events(stdout) {
        match event["type"].as_str() {
            Some("thread.started") => {
                session = event["thread_id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(String::from)
            }
            Some("turn.completed") => completed = true,
            Some("turn.failed" | "error") => {
                error = Some(
                    event["error"]["message"]
                        .as_str()
                        .or_else(|| event["message"].as_str())
                        .unwrap_or("Codex did not complete the turn")
                        .to_owned(),
                )
            }
            _ => {}
        }
    }
    if error.is_none() && (!ok || !completed) {
        error = Some(
            String::from_utf8_lossy(stderr)
                .lines()
                .find(|s| !s.trim().is_empty())
                .unwrap_or("Codex exited before completing the turn")
                .chars()
                .take(300)
                .collect(),
        );
    }
    (error, session)
}

pub(crate) fn final_reply(stdout: &[u8]) -> Option<String> {
    events(stdout)
        .filter(|v| v["type"] == "item.completed" && v["item"]["type"] == "agent_message")
        .filter_map(|v| {
            v["item"]["text"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
        })
        .last()
}

/// Sessions after a turn: taken from the Codex's session file (rollout). `usage` in
/// `turn.completed` adds up the session so it's not the context size.
/// Plus a fixed rate for each run; no breakdown.
pub(crate) fn session_size(hub: &Hub, job: &AgentJob, stdout: &[u8]) -> Option<SessionSize> {
    let mut path = crate::lock_or_recover(&hub.codex_rollouts, "codex_rollouts")
        .get(&job.member_id)
        .cloned();
    let size = session_size_in(sessions_dir().as_deref(), job, stdout, &mut path);
    let mut cache = crate::lock_or_recover(&hub.codex_rollouts, "codex_rollouts");
    if let Some(path) = path {
        cache.insert(job.member_id, path);
    } else {
        cache.remove(&job.member_id);
    }
    size
}

fn session_size_in(
    sessions: Option<&Path>,
    job: &AgentJob,
    stdout: &[u8],
    cached: &mut Option<PathBuf>,
) -> Option<SessionSize> {
    let started = events(stdout)
        .find(|v| v["type"] == "thread.started")
        .and_then(|v| v["thread_id"].as_str().map(String::from));
    let context = sessions
        .zip(started.as_deref().or(job.session.as_deref()))
        .and_then(|(dir, id)| {
            let suffix = format!("-{id}.jsonl");
            if !cached.as_ref().is_some_and(|p| {
                p.starts_with(dir)
                    && p.file_name().is_some_and(|name| is_rollout(name, &suffix))
                    && p.is_file()
            }) {
                *cached = rollout_file(dir, &suffix);
            }
            cached.as_deref().and_then(rollout_context_tokens)
        });
    match context {
        Some(n) => Some(SessionSize::Exact(n)),
        None => events(stdout)
            .any(|v| v["type"] == "turn.completed")
            .then_some(SessionSize::Grew(AGY_TURN_TOKENS)),
    }
}

fn codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(dirs::home_dir()?.join(".codex")))
}

fn sessions_dir() -> Option<PathBuf> {
    Some(codex_home()?.join("sessions"))
}

pub(in crate::agents) async fn cached_models() -> Vec<String> {
    let Some(home) = codex_home() else {
        return Vec::new();
    };
    let Ok(bytes) = tokio::fs::read(home.join("models_cache.json")).await else {
        return Vec::new();
    };
    visible_models(&bytes)
}

fn visible_models(bytes: &[u8]) -> Vec<String> {
    let Ok(cache) = serde_json::from_slice::<Value>(bytes) else {
        return Vec::new();
    };
    let mut models = Vec::new();
    if let Some(entries) = cache["models"].as_array() {
        for entry in entries {
            if entry["visibility"] == "list"
                && let Some(slug) = entry["slug"].as_str().map(str::trim)
                && !slug.is_empty()
                && slug != "default"
                && !models.iter().any(|model| model == slug)
            {
                models.push(slug.to_owned());
            }
        }
    }
    models
}

/// The session file is at `sessions/<year>/<month>/<day>/rollout-<time>-<thread_id>.jsonl`.
fn rollout_file(dir: &Path, suffix: &str) -> Option<PathBuf> {
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(d) = dirs.pop() {
        let mut children = Vec::new();
        for entry in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                children.push(path);
            } else if is_rollout(&entry.file_name(), suffix) && path.is_file() {
                return Some(path);
            }
        }
        // Date folders can be sorted in chronological order.
        children.sort_unstable();
        dirs.extend(children);
    }
    None
}

fn is_rollout(name: &std::ffi::OsStr, suffix: &str) -> bool {
    name.to_str()
        .is_some_and(|name| name.starts_with("rollout-") && name.ends_with(suffix))
}

/// Context size: token of final model call (`last_token_usage`) in the last 2 MB of file.
fn rollout_context_tokens(path: &Path) -> Option<i64> {
    use std::io::{Read, Seek, SeekFrom};
    const TAIL: u64 = 2 * 1024 * 1024;
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(TAIL))).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    String::from_utf8_lossy(&buf)
        .lines()
        .rev()
        .find_map(|line| {
            let v: Value = serde_json::from_str(line).ok()?;
            if v["payload"]["type"] != "token_count" {
                return None;
            }
            let last = &v["payload"]["info"]["last_token_usage"];
            let input = last["input_tokens"].as_i64()?;
            Some(input.saturating_add(last["output_tokens"].as_i64().unwrap_or(0)))
        })
}

#[cfg(test)]
mod tests;
