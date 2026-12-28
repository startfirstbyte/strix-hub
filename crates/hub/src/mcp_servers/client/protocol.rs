use super::{Owner, Status};
use anyhow::{Result, anyhow, bail};
use rmcp::{
    ClientHandler, Peer, RoleClient, ServiceExt,
    model::{CallToolRequest, CallToolRequestParams, ServerResult},
    service::NotificationContext,
};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::{
    process::{ChildStdin, ChildStdout},
    sync::Notify,
    task::JoinSet,
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;

struct Changes(Arc<Notify>);
impl ClientHandler for Changes {
    async fn on_tool_list_changed(&self, _: NotificationContext<RoleClient>) {
        self.0.notify_one();
    }
}

fn redact(value: &mut Value, secrets: &[String]) {
    match value {
        Value::String(text) => {
            for secret in secrets {
                if text.contains(secret) {
                    *text = text.replace(secret, "[redacted]");
                }
            }
        }
        Value::Array(values) => {
            for v in values {
                redact(v, secrets);
            }
        }
        Value::Object(fields) => {
            for field in fields.values_mut() {
                redact(field, secrets);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

impl Owner {
    async fn list(
        hub: &std::sync::Weak<crate::Hub>,
        id: i64,
        revision: i64,
        peer: &Peer<RoleClient>,
        secrets: &[String],
    ) -> Result<Value> {
        let tools = peer
            .list_all_tools()
            .await
            .map_err(|_| anyhow!("MCP tools/list failed"))?;
        let mut values = tools
            .into_iter()
            .map(serde_json::to_value)
            .collect::<Result<Vec<_>, _>>()?;
        for value in &mut values {
            // Only a tool definition's top-level name identifies the tool.
            if let Some(fields) = value.as_object_mut() {
                for (key, field) in fields {
                    if key != "name" {
                        redact(field, secrets);
                    }
                }
            }
        }
        let hub = hub.upgrade().ok_or_else(|| anyhow!("Hub stopped"))?;
        let values = hub
            .run_blocking(move |hub| {
                hub.save_tool_list(id, revision, &values)?;
                Ok(values)
            })
            .await
            .map_err(|_| anyhow!("Cannot save MCP tool list for this revision"))?;
        Ok(Value::Array(values))
    }

    pub(super) async fn session(
        &mut self,
        id: i64,
        revision: i64,
        stdio: (ChildStdout, ChildStdin),
        secrets: Arc<Vec<String>>,
    ) -> Result<()> {
        let changed = Arc::new(Notify::new());
        let (service, mut tools) = tokio::time::timeout_at(self.deadline, async {
            let service = Changes(changed.clone())
                .serve(stdio)
                .await
                .map_err(|_| anyhow!("MCP initialization failed"))?;
            let tools = Self::list(&self.hub, id, revision, service.peer(), &secrets).await?;
            Ok::<_, anyhow::Error>((service, tools))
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
        let peer = service.peer().clone();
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
                    if let Some(tool) = request.tool {
                        let peer = peer.clone();
                        let secrets = secrets.clone();
                        let limit = self.limits.call;
                        calls.spawn(async move {
                            let result = call(id, peer, tool, request.cancel, limit, &secrets).await;
                            if result.is_err() {
                                tracing::warn!(server=id, "MCP call failed");
                            }
                            // On disconnect drop the reply so the caller waits for teardown.
                            if result.as_ref().is_err_and(|e| e.is::<rmcp::ServiceError>()) {
                                return Err(());
                            }
                            // The caller may already have cancelled.
                            drop(request.reply.send(super::Response::Finished(result)));
                            Ok(())
                        });
                    } else {
                        drop(request.reply.send(super::Response::Finished(Ok(tools.clone()))));
                    }
                }
                _ = &mut idle, if calls.is_empty() => return Ok(()),
                Some(result) = refresh.join_next(), if !refresh.is_empty() => {
                    if let Ok(Ok(Ok(updated))) = result {
                        tools = updated;
                    } else {
                        tracing::warn!(server=id, "MCP tool refresh failed, retaining previous list");
                    }
                }
                _ = changed.notified(), if refresh.is_empty() => {
                    let (hub, peer, secrets) = (self.hub.clone(), peer.clone(), secrets.clone());
                    let limit = self.limits.startup;
                    refresh.spawn(async move {
                        timeout(limit, Self::list(&hub, id, revision, &peer, &secrets)).await
                    });
                }
            }
        }
    }
}

async fn call(
    id: i64,
    peer: Peer<RoleClient>,
    tool: CallToolRequestParams,
    cancel: CancellationToken,
    limit: Duration,
    secrets: &[String],
) -> Result<Value> {
    let deadline = sleep(limit);
    tokio::pin!(deadline);
    let mut request = tokio::select! {
        biased;
        _ = cancel.cancelled() => bail!("MCP call cancelled"),
        _ = &mut deadline => bail!("MCP call timed out"),
        sent = peer.send_cancellable_request(CallToolRequest::new(tool).into(), Default::default()) => sent?,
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
                    bail!("MCP error {}: {}", error.code.0, message.as_str().unwrap_or_default());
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
