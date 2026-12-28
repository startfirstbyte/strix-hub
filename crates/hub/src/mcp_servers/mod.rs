//! Local MCP storage and stdio clients. Run credential operations on blocking threads.
#![cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "Policy enforcement and agent calls arrive in #20–21"
    )
)]
pub(crate) mod client;
mod fingerprint;
pub(crate) use fingerprint::fingerprint;
mod secrets;
mod signature;
mod store;
#[cfg(test)]
mod tests;

pub(crate) use secrets::Secrets;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Policy {
    Allow,
    Ask,
    Block,
}

#[derive(Serialize, Clone, PartialEq)]
pub(crate) struct ToolPolicy {
    pub policy: Policy,
    pub read_only: bool,
    pub fingerprint: String,
}

#[derive(Serialize, Clone, PartialEq)]
pub(crate) struct Server {
    pub id: i64,
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env_names: Vec<String>,
    pub shared: bool,
    pub enabled: bool,
    pub revision: i64,
    pub policies: BTreeMap<String, ToolPolicy>,
    #[serde(skip)]
    pub tools: Option<serde_json::Value>,
    secret_rev: String,
    #[serde(skip)]
    mac: Vec<u8>,
}

#[derive(Deserialize)]
pub(crate) struct Draft {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub shared: bool,
    pub env: BTreeMap<String, Option<String>>,
}

#[derive(PartialEq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Trust {
    Trusted,
    NeedsConfirmation,
    CredentialStoreUnavailable,
}

pub(crate) struct Launch {
    pub server: Server,
    pub env: BTreeMap<String, String>,
}

pub(crate) enum ListedServer {
    Valid {
        server: Box<Server>,
        state: Trust,
        digest: String,
    },
    Invalid {
        id: i64,
        /// `None` when the stored name itself cannot be read.
        name: Option<String>,
    },
}

#[derive(Debug)]
pub(crate) struct McpServerNotFound(i64);

impl std::fmt::Display for McpServerNotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MCP server {} not found", self.0)
    }
}

impl std::error::Error for McpServerNotFound {}
