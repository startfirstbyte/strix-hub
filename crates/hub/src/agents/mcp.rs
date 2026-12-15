use super::{AgentJob, uuid_v4};
use crate::permissions::RoomPermissionMode;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const MCP_NONCE_LEN: usize = 12;

/// M ⁇ T's own MCP configuration path is Claude's turn (the `base` common configuration side).
/// randomly to two turns, or the remaining files of the previous turn, never use the same name.
pub(crate) fn turn_mcp_path(base: &Path, member_id: i64) -> PathBuf {
    let nonce = uuid_v4().replace('-', "");
    base.with_file_name(format!(
        "agent-mcp-{member_id}-{}.json",
        &nonce[..MCP_NONCE_LEN]
    ))
}

/// The MCP file name is created by the Hub based on the previous member ID or the current one.
pub(crate) fn is_member_mcp_filename(name: &str) -> bool {
    let Some(stem) = name
        .strip_prefix("agent-mcp-")
        .and_then(|s| s.strip_suffix(".json"))
    else {
        return false;
    };
    let is_member_id = |s: &str| s.parse::<i64>().is_ok_and(|id| id.to_string() == s);
    is_member_id(stem)
        || stem.rsplit_once('-').is_some_and(|(id, nonce)| {
            is_member_id(id)
                && nonce.len() == MCP_NONCE_LEN
                && nonce
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// The MCP configuration content for the turn: as a general configuration, add a header carrying `member_key` to the
/// `hub_permission` (Input is not available) `member_key`I know who the agent is asking.
fn member_mcp_config(base: &Path, job: &AgentJob) -> Result<Vec<u8>> {
    let mut cfg: Value = serde_json::from_slice(
        &std::fs::read(base).with_context(|| format!("Could not read {}", base.display()))?,
    )?;
    let headers = cfg
        .pointer_mut("/mcpServers/strix/headers")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| anyhow::anyhow!("{} is missing mcpServers.strix.headers", base.display()))?;
    headers.insert(crate::mcp::MEMBER_HEADER.into(), json!(job.key));
    if job.permission_mode == Some(RoomPermissionMode::Auto)
        && let Some(servers) = cfg["mcpServers"].as_object_mut()
    {
        servers.retain(|name, _| name == "strix");
    }
    Ok(serde_json::to_vec_pretty(&cfg)?)
}

/// The MCP configuration file of a Claude turn (containing tokens and `member_key`).
/// As soon as the file is created, `Drop` deletes the file so that all routes out of turn (slow, error, overdue, lost).
/// Stop, the future is gone.
pub(crate) struct TempMcpConfig {
    path: PathBuf,
}

impl TempMcpConfig {
    /// Read the `base` general configuration, add the header of the agent and create the exclusive `path` file (no)
    /// overwrite the available file, only the owner of the file can read it on Unix).
    pub(crate) fn create(base: &Path, path: PathBuf, job: &AgentJob) -> Result<Self> {
        use std::io::Write;
        let content = member_mcp_config(base, job)?;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts
            .open(&path)
            .with_context(|| format!("Could not create {}", path.display()))?;
        // From here the guard keeps the path: record the middle error while also deleting the file; `file` later
        // declares it should be closed before the guard deletes (Windows does not delete the file being opened).
        let guard = Self { path };
        file.write_all(&content)
            .with_context(|| format!("Could not write {}", guard.path.display()))?;
        file.flush()?;
        drop(file);
        Ok(guard)
    }

    #[cfg(test)]
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempMcpConfig {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_file(&self.path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(target: super::LOG_TARGET,
                "Could not delete {} (contains a token): {e}",
                self.path.display()
            );
        }
    }
}
