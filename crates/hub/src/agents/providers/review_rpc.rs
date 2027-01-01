//! Stdio transport for provider turns that require an interactive approval host.

use crate::hub::MemberStatus;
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

pub(in crate::agents) struct Rpc {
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

    pub(in crate::agents) fn from_streams(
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

    pub(in crate::agents) async fn notify(&mut self, method: &str) -> Result<()> {
        self.write(json!({"jsonrpc":"2.0","method":method})).await
    }

    pub(super) async fn reply(&mut self, id: &Value, result: Value) -> Result<()> {
        self.write(json!({"jsonrpc":"2.0","id":id,"result":result}))
            .await
    }

    pub(super) async fn reject(&mut self, id: &Value) -> Result<()> {
        self.write(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Strix does not authorize this request"}})).await
    }

    pub(in crate::agents) async fn request(
        &mut self,
        method: &str,
        params: Value,
    ) -> Result<Value> {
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
    hub: &std::sync::Arc<Hub>,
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
    hub.set_agent_status(job.member_id, MemberStatus::Working, child.id())?;
    let mut rpc = Rpc::new(&mut child, &process.output)?;
    let turn = adapter.run(hub, job, &mut rpc, &cancel);
    let result = supervise_turn(
        hub,
        job.member_id,
        &mut child,
        turn,
        cancel.clone(),
        engine.timeout,
        report,
    )
    .await;
    if result.is_err() {
        record_stopped_size(hub, job);
    }
    let memory = tree.memory_limit_note();
    proctree::stop(child, tree).await;
    match (result, memory) {
        (Err(error), Some(memory)) => Err(error.context(memory)),
        (result, _) => result,
    }
}

/// Count the work of a turn that did not complete in the size of its session.
fn record_stopped_size(hub: &Hub, job: &AgentJob) {
    let session = match hub.saved_session(job.member_id) {
        Ok(session) => session,
        Err(error) => {
            tracing::warn!(member = job.member_id, %error, "Could not read the session of a stopped turn");
            return;
        }
    };
    // Another session means that a Restart replaced the one this turn used.
    if job.session.is_none() || job.session == session {
        hub.note_stopped_session_size(job, session.as_deref());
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
        // `drain` and `stall` end in `pending()`, so they never complete.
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
mod tests;

#[cfg(test)]
mod live;
