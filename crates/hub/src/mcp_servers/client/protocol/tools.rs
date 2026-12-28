//! The tool list of one server process, and whether it is still current.

use crate::Hub;
use crate::mcp_servers::fingerprint;
use anyhow::{Result, anyhow, bail};
use rmcp::{ClientHandler, Peer, RoleClient, service::NotificationContext};
use serde_json::Value;
use std::{
    sync::{
        Arc, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{Mutex, Notify},
    time::timeout,
};

/// Counts the server's notices that its tool list changed.
#[derive(Default)]
pub(super) struct Changes {
    count: AtomicU64,
    notice: Notify,
}

impl Changes {
    pub(super) async fn notified(&self) {
        self.notice.notified().await;
    }
}

pub(super) struct Handler(pub(super) Arc<Changes>);

impl ClientHandler for Handler {
    async fn on_tool_list_changed(&self, _: NotificationContext<RoleClient>) {
        // Counted before anything else, so the list is unverified from here on.
        self.0.count.fetch_add(1, Ordering::SeqCst);
        self.0.notice.notify_one();
    }
}

pub(super) fn redact(value: &mut Value, secrets: &[String]) {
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

/// A list is verified while the server has announced no change since it was requested. An
/// unverified list is never used: it is read again first.
pub(super) struct ToolList {
    hub: Weak<Hub>,
    id: i64,
    revision: i64,
    peer: Peer<RoleClient>,
    secrets: Arc<Vec<String>>,
    limit: Duration,
    changes: Arc<Changes>,
    /// The change count when the list was requested, and the list.
    read: Mutex<(u64, Value)>,
}

impl ToolList {
    pub(super) async fn read_first(
        hub: Weak<Hub>,
        (id, revision): (i64, i64),
        peer: Peer<RoleClient>,
        secrets: Arc<Vec<String>>,
        limit: Duration,
        changes: Arc<Changes>,
    ) -> Result<Self> {
        let list = Self {
            hub,
            id,
            revision,
            peer,
            secrets,
            limit,
            changes,
            read: Mutex::default(),
        };
        let seen = list.changes.count.load(Ordering::SeqCst);
        let tools = list.request().await?;
        *list.read.lock().await = (seen, tools);
        Ok(list)
    }

    pub(super) fn id(&self) -> i64 {
        self.id
    }

    pub(super) fn peer(&self) -> &Peer<RoleClient> {
        &self.peer
    }

    pub(super) fn secrets(&self) -> &[String] {
        &self.secrets
    }

    /// The current list. Fails when it changed and cannot be read again.
    pub(super) async fn verified(&self) -> Result<Value> {
        timeout(self.limit, async {
            let mut read = self.read.lock().await;
            loop {
                let seen = self.changes.count.load(Ordering::SeqCst);
                if read.0 == seen {
                    return Ok(read.1.clone());
                }
                *read = (seen, self.request().await?);
            }
        })
        .await
        .map_err(|_| anyhow!("MCP tool list refresh timed out"))?
    }

    /// Fail unless the current list defines `tool` with the fingerprint `approved`.
    pub(super) async fn require(&self, tool: &str, approved: &str) -> Result<()> {
        let tools = self.verified().await?;
        let listed = tools
            .as_array()
            .and_then(|tools| tools.iter().find(|t| t["name"] == tool));
        let same = match listed {
            Some(definition) => fingerprint(definition)? == approved,
            None => false,
        };
        if !same {
            tracing::info!(
                server = self.id,
                "Refused an MCP tool call: the definition differs from the approved one"
            );
            bail!("The MCP tool definition changed. The tool did not run.");
        }
        Ok(())
    }

    /// Read the list from the server and save it as the server's cached list.
    async fn request(&self) -> Result<Value> {
        let tools = self
            .peer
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
                        redact(field, &self.secrets);
                    }
                }
            }
        }
        let hub = self.hub.upgrade().ok_or_else(|| anyhow!("Hub stopped"))?;
        let (id, revision) = (self.id, self.revision);
        let values = hub
            .run_blocking(move |hub| {
                hub.save_tool_list(id, revision, &values)?;
                Ok(values)
            })
            .await
            .map_err(|_| anyhow!("Cannot save MCP tool list for this revision"))?;
        Ok(Value::Array(values))
    }
}
