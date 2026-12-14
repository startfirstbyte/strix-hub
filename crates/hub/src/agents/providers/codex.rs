//! Codex CLI adapter. Credentials stay in the CLI's own auth store.
use super::review_rpc::{Rpc, inside_project, mcp_server};
use crate::agents::{AGY_TURN_TOKENS, AgentEngine, AgentJob, AuthStatus, SessionSize, command};
use crate::hub::Hub;
use crate::permissions::RoomPermissionMode;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

const RESTRICTED_FEATURE_FLAGS: [&str; 6] = [
    "--disable",
    "hooks",
    "--disable",
    "plugins",
    "--disable",
    "apps",
];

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
        "mcp_servers.strix={{url={},bearer_token_env_var=\"STRIX_MCP_TOKEN\",required=true,default_tools_approval_mode=\"approve\"}}",
        serde_json::to_string(&url)?,
    )]).args(["app-server", "--listen", "stdio://"])
        .env("STRIX_MCP_TOKEN", token).current_dir(&job.folder);
    if job.permission_mode == Some(RoomPermissionMode::Auto) {
        cmd.args(RESTRICTED_FEATURE_FLAGS)
            .args(["-c", "sandbox_workspace_write.network_access=false"])
            // Search OpenAI's index without fetching arbitrary pages, which would leave
            // the machine with no card. This also overrides a configured `live`.
            .args(["-c", r#"web_search="cached""#]);
    }
    Ok(cmd)
}

/// Read configuration without admitting a thread or starting any model work.
pub(in crate::agents) async fn verify_plan_profile(
    job: &AgentJob,
    engine: &AgentEngine,
) -> Result<()> {
    let mut command = review_command(job, engine)?;
    command.args(RESTRICTED_FEATURE_FLAGS);
    let mut child = command.stderr(std::process::Stdio::null()).spawn()?;
    let mut rpc = Rpc::new(&mut child)?;
    rpc.request(
        "initialize",
        json!({
            "clientInfo": {"name":"strix","title":"Strix","version":env!("CARGO_PKG_VERSION")}
        }),
    )
    .await?;
    rpc.notify("initialized").await?;
    let requirements = rpc.request("configRequirements/read", json!({})).await?;
    let config = rpc
        .request("config/read", json!({"cwd":job.folder}))
        .await?;
    validate_restricted_profile(&requirements, &config)
        .context("Could not verify the Codex Plan profile")
}

fn validate_restricted_profile(requirements: &Value, response: &Value) -> Result<()> {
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
    ensure!(
        servers
            .iter()
            .all(|(name, server)| name == "strix" || server["enabled"] == false),
        "External Codex MCP servers must be disabled"
    );
    Ok(())
}

async fn verify_auto_rule_files(response: &Value) -> Result<()> {
    let layers = response["layers"]
        .as_array()
        .filter(|layers| !layers.is_empty())
        .context("Codex Auto could not verify the App Server configuration layers")?;
    for layer in layers {
        if layer["disabledReason"].as_str().is_some() {
            continue;
        }
        let source = &layer["name"];
        let folder = match source["type"].as_str() {
            Some("user" | "system" | "packagedDefaults" | "legacyManagedConfigTomlFromFile") => {
                source["file"]
                    .as_str()
                    .and_then(|file| Path::new(file).parent())
            }
            Some("project") => source["dotCodexFolder"].as_str().map(Path::new),
            Some(
                "sessionFlags" | "mdm" | "legacyManagedConfigTomlFromMdm" | "enterpriseManaged",
            ) => continue,
            _ => bail!("Codex Auto encountered an unrecognized App Server configuration layer"),
        };
        let folder = folder
            .filter(|folder| folder.is_absolute())
            .context("Codex Auto could not verify a configuration layer path")?;
        let rules = folder.join("rules");
        let mut entries = match tokio::fs::read_dir(&rules).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("Could not check Codex rules in {}", rules.display())
                });
            }
        };
        while let Some(entry) = entries
            .next_entry()
            .await
            .with_context(|| format!("Could not check Codex rules in {}", rules.display()))?
        {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "rules")
                && entry
                    .file_type()
                    .await
                    .with_context(|| format!("Could not check Codex rule file {}", path.display()))?
                    .is_file()
            {
                bail!(
                    "Codex Auto cannot verify Strix approval with a saved rule file at {}. Use a Codex configuration without active rule files.",
                    path.display()
                );
            }
        }
    }
    Ok(())
}

struct ReviewThread {
    id: String,
    approval: &'static str,
    writable: bool,
}

fn review_thread_params(job: &AgentJob) -> (&'static str, Value, &'static str, bool) {
    let manual = job.permission_mode == Some(RoomPermissionMode::Manual);
    let approval = if manual {
        "untrusted"
    } else if job.permission_mode == Some(RoomPermissionMode::Auto) && !job.can_write {
        "never"
    } else {
        "on-request"
    };
    let writable = job.can_write && !manual;
    let mut params = json!({
        "cwd": job.folder,
        "approvalPolicy": approval,
        "approvalsReviewer": "user",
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
    let auto = job.permission_mode == Some(RoomPermissionMode::Auto);
    if auto {
        let requirements = rpc.request("configRequirements/read", json!({})).await?;
        let config = rpc
            .request(
                "config/read",
                json!({"cwd":job.folder,"includeLayers":true}),
            )
            .await?;
        validate_restricted_profile(&requirements, &config)
            .context("Could not verify the Codex Auto profile")?;
        verify_auto_rule_files(&config).await?;
    }
    let (method, params, approval, writable) = review_thread_params(job);
    let started = rpc.request(method, params).await?;
    validate_review_policy(&started, approval, writable, auto)?;
    let id = started["thread"]["id"]
        .as_str()
        .context("Codex did not return a thread ID")?
        .to_owned();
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
    auto: bool,
) -> Result<()> {
    let sandbox_type = if writable {
        "workspaceWrite"
    } else {
        "readOnly"
    };
    if started["approvalPolicy"] != approval
        || started["approvalsReviewer"]
            .as_str()
            .is_some_and(|reviewer| reviewer != "user")
        || started["sandbox"]["type"] != sandbox_type
    {
        bail!("Codex cannot enforce this room's approval policy. Choose another permission mode.");
    }
    if auto {
        ensure!(
            started["approvalsReviewer"] == "user" && started["sandbox"]["networkAccess"] == false,
            "Codex Auto requires user approvals and a sandbox with networking disabled"
        );
    }
    Ok(())
}

struct Delivery {
    request: Value,
    item: Value,
    card: i64,
    resolved: bool,
}

pub(super) async fn review_turn(
    hub: &Hub,
    job: &AgentJob,
    rpc: &mut Rpc,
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
        "approvalsReviewer":"user",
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
    let mut turn_id = None;
    let mut deliveries = Vec::<Delivery>::new();
    let mut declined = false;
    let mut changes = std::collections::HashMap::new();
    let mut reply = None;
    loop {
        let message = rpc.recv().await?;
        let method = message["method"].as_str().unwrap_or_default();
        let params = &message["params"];
        if let Some(id) = message.get("id") {
            if method.is_empty() {
                if id.as_u64() == Some(request) {
                    let response = Rpc::result(message, "turn/start")?;
                    if let Some(id) = response["turn"]["id"].as_str() {
                        turn_id = Some(id.to_owned());
                    }
                    hub.set_agent_session(job.member_id, thread)?;
                }
                continue;
            }
            let matching = params["threadId"] == thread
                && turn_id
                    .as_deref()
                    .is_some_and(|turn| params["turnId"] == turn);
            let summary = matching
                .then(|| codex_approval(method, params, &changes, job))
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
                    None => Ok(None),
                };
                let card = decision.as_ref().ok().copied().flatten();
                declined |= matching && card.is_none();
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
                        deliveries.push(Delivery {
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
            continue;
        }
        if params["threadId"] != thread {
            continue;
        }
        if method == "serverRequest/resolved" {
            for delivery in &mut deliveries {
                if delivery.request == params["requestId"] {
                    delivery.resolved = true;
                }
            }
        }
        // Resolution alone can also mean the server cleared an interrupted request.
        if method == "item/completed"
            && turn_id.as_deref().is_some_and(|id| params["turnId"] == id)
            && matches!(
                params["item"]["status"].as_str(),
                Some("completed" | "failed")
            )
        {
            for delivery in &deliveries {
                if delivery.resolved && delivery.item == params["item"]["id"] {
                    hub.finish_delivery(delivery.card, "delivered")?;
                }
            }
        }
        if matches!(method, "item/started" | "item/completed") {
            hub.note_agent_output(job.member_id, &serde_json::to_vec(&message)?);
        }
        let item = &params["item"];
        match method {
            "turn/started" => turn_id = params["turn"]["id"].as_str().map(str::to_owned),
            "item/started" if item["type"] == "fileChange" => {
                if let Some(id) = item["id"].as_str() {
                    changes.insert(id.to_owned(), item["changes"].clone());
                }
            }
            "item/completed" if item["type"] == "agentMessage" => {
                reply = item["text"].as_str().map(str::to_owned)
            }
            "item/completed" if item["type"] == "fileChange" => {
                if let Some(id) = item["id"].as_str() {
                    changes.remove(id);
                }
            }
            "turn/completed" => {
                if params["turn"]["status"] != "completed" {
                    bail!(
                        "{}",
                        params["turn"]["error"]["message"]
                            .as_str()
                            .unwrap_or("Codex did not complete the turn")
                    );
                }
                hub.set_agent_session(job.member_id, thread)?;
                let opened = json!({"type":"thread.started","thread_id":thread});
                let mut events = serde_json::to_vec(&opened)?;
                events.extend_from_slice(b"\n{\"type\":\"turn.completed\"}\n");
                if let Some(size) = session_size(hub, job, &events) {
                    hub.note_session_size(job.member_id, size)?;
                }
                // A completed RPC turn can still describe a declined action in ordinary prose.
                if declined
                    && hub
                        .active_turns
                        .lock()
                        .expect("active_turns")
                        .get(&job.member_id)
                        .is_some_and(|turn| turn.exec_task_id.is_some())
                {
                    let mut blocked = String::from("BLOCKED: Codex action declined.");
                    if let Some(detail) = reply.as_deref().filter(|text| !text.trim().is_empty()) {
                        blocked.push(' ');
                        blocked.push_str(detail);
                    }
                    return Ok(Some(blocked));
                }
                return Ok(reply);
            }
            _ => {}
        }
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

pub(crate) fn find_cli() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("STRIX_CODEX_CMD") {
        return Some(p.into());
    }
    let paths: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let releases = dirs::home_dir().map(|h| h.join(".codex/packages/standalone/releases"));
    find_installed_cli(dirs::data_local_dir(), releases, paths)
}

/// Order: Codex Desktop bin, then the newest standalone release, then npm / PATH / `~/.local/bin`.
/// The desktop bin is a junction chain that may not resolve from a `is_file` check, so the
/// newest release is the fallback. Without it, an older npm shim (e.g. 0.175) would be used.
/// An npm install on PATH still wins when its `package.json` version is newer than that release.
fn find_installed_cli(
    local_data: Option<PathBuf>,
    releases: Option<PathBuf>,
    mut paths: Vec<PathBuf>,
) -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["codex.exe", "codex.cmd"]
    } else {
        &["codex"]
    };
    let desktop = local_data.map(|root| root.join("Programs/OpenAI/Codex/bin"));
    if let Some(p) = dirs::data_dir() {
        paths.push(p.join("npm"));
    }
    if let Some(p) = dirs::home_dir() {
        paths.push(p.join(".local/bin"));
    }
    if !cfg!(windows) {
        // Off Windows keep the previous order: PATH first, then the desktop bin.
        return paths
            .iter()
            .find_map(|p| first_file(p, names))
            .or_else(|| desktop.as_ref().and_then(|d| first_file(d, names)));
    }
    // Windows: an npm shim can precede the Desktop install on PATH, so Desktop comes first.
    if let Some(p) = desktop.as_ref().and_then(|d| first_file(d, names)) {
        return Some(p);
    }
    let standalone = releases.as_deref().and_then(newest_release_cli);
    let on_path = paths.iter().find_map(|p| first_file(p, names));
    match (standalone, on_path) {
        // A PATH CLI wins only when its npm version is known and newer than the standalone one,
        // so a leftover old standalone release cannot shadow a newer npm install.
        (Some((sv, sp)), Some(pp)) => match npm_cli_version(&pp) {
            Some(pv) if pv > sv => Some(pp),
            _ => Some(sp),
        },
        (Some((_, sp)), None) => Some(sp),
        (None, pp) => pp,
    }
}

/// Stable numeric version (`0.177.3`); pre-release text such as `0.180.0-alpha.1` yields `None`.
fn parse_version(text: &str) -> Option<Vec<u64>> {
    text.trim()
        .split('.')
        .map(|p| p.parse::<u64>().ok())
        .collect()
}

/// Version of an npm-installed shim, read from `node_modules/@openai/codex/package.json`
/// next to it. `None` when the CLI is not an npm install or the version is not stable.
fn npm_cli_version(cli: &Path) -> Option<Vec<u64>> {
    let manifest = cli
        .parent()?
        .join("node_modules/@openai/codex/package.json");
    let v: Value = serde_json::from_slice(&std::fs::read(manifest).ok()?).ok()?;
    parse_version(v.get("version")?.as_str()?)
}

fn first_file(dir: &Path, names: &[&str]) -> Option<PathBuf> {
    names.iter().map(|n| dir.join(n)).find(|p| p.is_file())
}

/// Release folders are named `<version>-<target>` (e.g. `0.177.3-x86_64-pc-windows-msvc`).
/// Pick the highest version for this machine's architecture that has a binary under `bin/`.
fn newest_release_cli(releases: &Path) -> Option<(Vec<u64>, PathBuf)> {
    let name = if cfg!(windows) { "codex.exe" } else { "codex" };
    let arch_prefix = format!("{}-", std::env::consts::ARCH);
    let mut best: Option<(Vec<u64>, PathBuf)> = None;
    for entry in std::fs::read_dir(releases).ok()?.flatten() {
        let dir_name = entry.file_name().to_string_lossy().into_owned();
        // Only stable releases built for this architecture: the suffix after the version must be
        // a target triple for `ARCH` (skips `0.180.0-rc1-<target>` and other architectures).
        let Some((version_text, rest)) = dir_name.split_once('-') else {
            continue;
        };
        if !rest.starts_with(&arch_prefix) {
            continue;
        }
        let Some(version) = parse_version(version_text) else {
            continue;
        };
        let exe = entry.path().join("bin").join(name);
        if exe.is_file() && best.as_ref().is_none_or(|(v, _)| version > *v) {
            best = Some((version, exe));
        }
    }
    best
}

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
    let plan = job.permission_mode == Some(RoomPermissionMode::Plan);
    if plan {
        cmd.arg("--ignore-rules").args(RESTRICTED_FEATURE_FLAGS);
    }
    if job.permission_mode.is_some() {
        // Pass the sandbox before resume so it replaces the saved session policy.
        cmd.args([
            "--sandbox",
            if full_access {
                "danger-full-access"
            } else if job.can_write && !plan {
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
            "mcp_servers.strix={{url={},bearer_token_env_var=\"STRIX_MCP_TOKEN\",required=true,default_tools_approval_mode=\"approve\"}}",
            serde_json::to_string(url)?
        ))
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
    let mut path = hub
        .codex_rollouts
        .lock()
        .expect("codex rollouts")
        .get(&job.member_id)
        .cloned();
    let size = session_size_in(sessions_dir().as_deref(), job, stdout, &mut path);
    let mut cache = hub.codex_rollouts.lock().expect("codex rollouts");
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
mod tests {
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
    fn plan_requires_unmanaged_configuration_and_only_strix_mcp() {
        let local = json!({"requirements":null});
        let config = json!({"config":{"mcp_servers":{
            "strix":{"enabled":true},
            "disabled":{"enabled":false}
        }}});
        assert!(validate_restricted_profile(&local, &config).is_ok());
        assert!(
            validate_restricted_profile(
                &json!({"requirements":{"featureRequirements":{"hooks":true}}}),
                &config
            )
            .is_err()
        );
        assert!(validate_restricted_profile(&json!({}), &config).is_err());
        assert!(validate_restricted_profile(&local, &json!({"config": {}})).is_err());
        assert!(
            validate_restricted_profile(&local, &json!({"config": {"mcp_servers": {}}})).is_err()
        );
        assert!(
            validate_restricted_profile(
                &local,
                &json!({"config":{"mcp_servers":{
                    "strix":{"enabled":true},
                    "workspace-tools":{"command":"helper"}
                }}})
            )
            .is_err()
        );
    }

    #[tokio::test]
    async fn auto_checks_rules_in_enabled_config_layers() {
        let dir = tempfile::tempdir().unwrap();
        let user = dir.path().join("user");
        let project = dir.path().join(".codex");
        let mut config = json!({"layers":[
            {"name":{"type":"user","file":user.join("config.toml")}},
            {"name":{"type":"project","dotCodexFolder":project},"disabledReason":"untrusted"},
            {"name":{"type":"sessionFlags"}}
        ]});
        std::fs::create_dir_all(project.join("rules")).unwrap();
        std::fs::write(project.join("rules/allow.rules"), "").unwrap();
        std::fs::create_dir_all(user.join("rules")).unwrap();
        std::fs::write(user.join("rules/README.md"), "").unwrap();
        assert!(verify_auto_rule_files(&config).await.is_ok());

        config["layers"][1]["disabledReason"] = Value::Null;
        let blocked = verify_auto_rule_files(&config)
            .await
            .unwrap_err()
            .to_string();
        assert!(blocked.contains("allow.rules"));

        config["layers"][1]["disabledReason"] = json!("untrusted");
        std::fs::write(user.join("rules/default.rules"), "").unwrap();
        let blocked = verify_auto_rule_files(&config)
            .await
            .unwrap_err()
            .to_string();
        assert!(blocked.contains("default.rules"));

        assert!(verify_auto_rule_files(&json!({})).await.is_err());
    }

    #[test]
    fn review_thread_rejects_a_policy_mismatch() {
        let manual = json!({
            "approvalPolicy":"untrusted",
            "approvalsReviewer":"user",
            "sandbox":{"type":"readOnly"},
        });
        assert!(validate_review_policy(&manual, "untrusted", false, false).is_ok());
        assert!(validate_review_policy(&manual, "on-request", false, false).is_err());
        assert!(validate_review_policy(&manual, "untrusted", true, false).is_err());
        let mut delegated = manual;
        delegated["approvalsReviewer"] = json!("auto_review");
        assert!(validate_review_policy(&delegated, "untrusted", false, false).is_err());

        let mut auto = json!({
            "approvalPolicy":"on-request",
            "approvalsReviewer":"user",
            "sandbox":{"type":"workspaceWrite","networkAccess":false},
        });
        assert!(validate_review_policy(&auto, "on-request", true, true).is_ok());
        auto["sandbox"]["networkAccess"] = json!(true);
        assert!(validate_review_policy(&auto, "on-request", true, true).is_err());
        auto["sandbox"]["networkAccess"] = json!(false);
        auto["approvalsReviewer"] = Value::Null;
        assert!(validate_review_policy(&auto, "on-request", true, true).is_err());
    }
    use crate::{
        agents::Provider,
        hub::{Hub, NewRoomProvider},
        runner,
    };
    use tokio_util::sync::CancellationToken;

    fn fixture(dir: &Path) -> (Hub, AgentJob, AgentEngine) {
        let hub = Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        );
        let room = hub
            .create_room("", "Codex", Some(dir.to_str().unwrap()), "review")
            .unwrap();
        hub.conn()
            .execute(
                "UPDATE rooms SET permission_mode = NULL WHERE id = ?1",
                [room.id],
            )
            .unwrap();
        let id = hub
            .launch_agent(&room.code, Provider::Codex, "Coder", None, Some("high"))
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
    fn review_grants_are_recomputed_on_start_and_resume() {
        let dir = tempfile::tempdir().unwrap();
        let (_hub, mut job, _) = fixture(dir.path());
        for mode in [
            RoomPermissionMode::Manual,
            RoomPermissionMode::AcceptEdits,
            RoomPermissionMode::Auto,
        ] {
            job.permission_mode = Some(mode);
            for session in [None, Some("thread-123".to_string())] {
                job.session = session;
                for grant in [false, true, false] {
                    job.can_write = grant;
                    let (method, params, approval, writable) = review_thread_params(&job);
                    assert_eq!(method == "thread/resume", job.session.is_some());
                    assert_eq!(writable, grant && mode != RoomPermissionMode::Manual);
                    if mode == RoomPermissionMode::Auto && !grant {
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
                    && a.contains("default_tools_approval_mode=\"approve\"")));
                assert!(args.contains(&"model_reasoning_effort=\"high\"".into()));
                assert!(args.windows(2).any(|w| w == ["--model", "custom-model"]));
                assert!(!args.join(" ").contains("test-token"));
                assert!(!args.iter().any(|a| a.contains("dangerously")));
                assert!(cmd.as_std().get_envs().any(|(k, v)| k == "STRIX_MCP_TOKEN"
                    && v == Some(std::ffi::OsStr::new("test-token"))));
                assert_eq!(cmd.as_std().get_current_dir(), Some(dir.path()));
            }
        }
        assert!(
            crate::agents::normalize_provider_opts(Provider::Codex, None, Some("max")).is_err()
        );
        job.permission_mode = Some(crate::permissions::RoomPermissionMode::Plan);
        job.can_write = true;
        let cmd = build_command(&job, &eng).unwrap();
        let args: Vec<_> = cmd.as_std().get_args().collect();
        assert_eq!(
            &args[..12],
            [
                "exec",
                "--ignore-rules",
                "--disable",
                "hooks",
                "--disable",
                "plugins",
                "--disable",
                "apps",
                "--sandbox",
                "read-only",
                "resume",
                "thread-123",
            ]
        );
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
        for (mode, can_write) in [
            (Some(RoomPermissionMode::Auto), false),
            (Some(RoomPermissionMode::Plan), true),
            (None, true),
        ] {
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
}
