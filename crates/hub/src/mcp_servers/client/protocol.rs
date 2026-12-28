mod tools;

use super::{Owner, Status, ToolCall};
use crate::mcp_servers::ServerText;
use anyhow::{Result, anyhow, bail};
use rmcp::{
    ServiceExt,
    model::{CallToolRequest, ServerResult},
};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::{
    process::{ChildStdin, ChildStdout},
    task::JoinSet,
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;

use tools::{Changes, Handler, ToolList, redact};

impl Owner {
    pub(super) async fn session(
        &mut self,
        id: i64,
        revision: i64,
        stdio: (ChildStdout, ChildStdin),
        secrets: Arc<Vec<String>>,
    ) -> Result<()> {
        let changes = Arc::new(Changes::default());
        let (service, tools) = tokio::time::timeout_at(self.deadline, async {
            let service = Handler(changes.clone())
                .serve(stdio)
                .await
                .map_err(|_| anyhow!("MCP initialization failed"))?;
            let tools = ToolList::read_first(
                self.hub.clone(),
                (id, revision),
                service.peer().clone(),
                secrets,
                self.limits.startup,
                changes.clone(),
            )
            .await?;
            Ok::<_, anyhow::Error>((service, Arc::new(tools)))
        })
        .await
        .map_err(|_| anyhow!("MCP startup timed out"))??;
        self.state.send_replace(Status::Connected);
        tracing::info!(server = id, "Connected to MCP server");
        // Make the disconnect-before-receive race deterministic in the retry test.
        #[cfg(test)]
        if self
            .hub
            .upgrade()
            .is_some_and(|hub| hub.mcp_clients.disconnect_before_dispatch)
        {
            bail!("MCP connection closed");
        }
        let closed = service.waiting();
        tokio::pin!(closed);
        let mut calls = JoinSet::new();
        let mut refresh = JoinSet::new();
        let idle = sleep(self.limits.idle);
        tokio::pin!(idle);
        loop {
            tokio::select! {
                biased;
                _ = &mut closed => bail!("MCP connection closed"),
                Some(done) = calls.join_next(), if !calls.is_empty() => {
                    if !matches!(done, Ok(Ok(()))) {
                        bail!("MCP connection lost during call");
                    }
                    idle.as_mut().reset(tokio::time::Instant::now() + self.limits.idle);
                }
                request = self.inbox.recv() => {
                    let Some(request) = request else { return Ok(()) };
                    idle.as_mut().reset(tokio::time::Instant::now() + self.limits.idle);
                    calls.spawn(answer(tools.clone(), request, self.limits.call));
                }
                _ = &mut idle, if calls.is_empty() => return Ok(()),
                Some(result) = refresh.join_next(), if !refresh.is_empty() => {
                    if !matches!(result, Ok(Ok(_))) {
                        tracing::warn!(server=id, "MCP tool refresh failed, the list is unverified");
                    }
                }
                _ = changes.notified(), if refresh.is_empty() => {
                    let tools = tools.clone();
                    refresh.spawn(async move { tools.verified().await });
                }
            }
        }
    }
}

/// Answer one request. An `Err` means the connection is lost.
async fn answer(tools: Arc<ToolList>, request: super::Request, limit: Duration) -> Result<(), ()> {
    let super::Request {
        tool,
        cancel,
        reply,
        ..
    } = request;
    let result = match tool {
        Some(tool) => {
            let result = call(&tools, tool, cancel, limit).await;
            if result.is_err() {
                tracing::warn!(server = tools.id(), "MCP call failed");
            }
            result
        }
        None => unless_cancelled(&cancel, tools.verified()).await,
    };
    // On disconnect drop the reply so the caller waits for teardown.
    if result.as_ref().is_err_and(|e| e.is::<rmcp::ServiceError>()) {
        return Err(());
    }
    // The caller may already have cancelled.
    drop(reply.send(super::Response::Finished(result)));
    Ok(())
}

async fn unless_cancelled<T>(
    cancel: &CancellationToken,
    work: impl Future<Output = Result<T>>,
) -> Result<T> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => bail!("MCP call cancelled"),
        done = work => done,
    }
}

/// Send `tools/call` once. A call with an approved definition is sent only if this process lists
/// that definition now.
async fn call(
    tools: &ToolList,
    tool: ToolCall,
    cancel: CancellationToken,
    limit: Duration,
) -> Result<Value> {
    let ToolCall { params, approved } = tool;
    if let Some(approved) = approved {
        unless_cancelled(&cancel, tools.require(&params.name, &approved)).await?;
    }
    let (id, peer, secrets) = (tools.id(), tools.peer(), tools.secrets());
    let deadline = sleep(limit);
    tokio::pin!(deadline);
    let mut request = tokio::select! {
        biased;
        _ = cancel.cancelled() => bail!("MCP call cancelled"),
        _ = &mut deadline => bail!("MCP call timed out"),
        sent = peer.send_cancellable_request(CallToolRequest::new(params).into(), Default::default()) => sent?,
    };
    let message = tokio::select! {
        biased;
        _ = cancel.cancelled() => "MCP call cancelled",
        _ = &mut deadline => "MCP call timed out",
        response = &mut request.rx => {
            match response {
                Ok(Ok(ServerResult::CallToolResult(result))) => {
                    let mut value = serde_json::to_value(result)?;
                    redact(&mut value, secrets);
                    return Ok(value);
                }
                Err(_) | Ok(Err(rmcp::ServiceError::TransportClosed | rmcp::ServiceError::TransportSend(_))) =>
                    return Err(rmcp::ServiceError::TransportClosed.into()),
                Ok(Err(rmcp::ServiceError::McpError(error))) => {
                    let mut message = Value::String(error.message.into_owned());
                    redact(&mut message, secrets);
                    let message = message.as_str().unwrap_or_default();
                    return Err(ServerText(format!("MCP error {}: {message}", error.code.0)).into());
                }
                Ok(_) => bail!("MCP tool call failed"),
            }
        }
    };
    tracing::warn!(server = id, kind = message, "MCP call interrupted");
    if !matches!(
        timeout(Duration::from_secs(1), request.cancel(None)).await,
        Ok(Ok(()))
    ) {
        tracing::warn!("Could not deliver MCP cancellation");
    }
    bail!("{message}")
}
