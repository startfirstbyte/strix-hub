//! Local MCP storage and stdio clients. Run credential operations on blocking threads.
pub(crate) mod client;
mod fingerprint;
pub(crate) mod gate;
mod proposals;
pub(crate) use fingerprint::fingerprint;
mod secrets;
mod signature;
mod store;
#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
pub(crate) use proposals::Proposal;
pub(crate) use proposals::{McpProposalNotFound, ProposalDraft};
pub(crate) use secrets::Secrets;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, time::Duration};

/// How long a server may take to start, initialize and list its tools.
pub(crate) const STARTUP_TIMEOUT: Duration = Duration::from_secs(60);
/// How long one `tools/call` may run.
pub(crate) const CALL_TIMEOUT: Duration = Duration::from_secs(240);

/// A JSON-RPC error. Its message is the server's text, so agents get it labeled as external data.
#[derive(Debug)]
pub(crate) struct ServerText(pub(crate) String);

impl std::fmt::Display for ServerText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ServerText {}

/// A server process that ended with an error. The message can end with its stderr, which is for
/// the user: a shared server's stderr can hold another room's calls.
#[derive(Debug)]
pub(crate) struct ProcessFailed(pub(crate) String);

impl ProcessFailed {
    /// What happened, without the stderr.
    pub(crate) fn kind(&self) -> &str {
        self.0.split_once(": ").map_or(&self.0, |(kind, _)| kind)
    }

    /// The stderr the process left, with saved environment values masked. For the desktop owner only.
    pub(crate) fn output(&self) -> Option<&str> {
        let (_, output) = self.0.split_once(": ")?;
        Some(output.trim()).filter(|output| !output.is_empty())
    }
}

impl std::fmt::Display for ProcessFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ProcessFailed {}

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
