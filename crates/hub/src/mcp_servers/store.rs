use super::{Draft, Launch, ListedServer, Policy, Server, ToolPolicy, Trust};
use crate::Hub;
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeMap;

const PREFIX: &str = "mcp-server-";
const CONFIRM: &str = "MCP server needs confirmation";
const CHANGED: &str = "MCP server changed. Reload and try again.";

pub(super) fn validate<'a>(
    name: &str,
    command: &str,
    names: impl Iterator<Item = &'a String>,
) -> Result<()> {
    ensure!(
        (1..=32).contains(&name.len())
            && name != "strix"
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-')),
        "Invalid MCP server name"
    );
    ensure!(!command.trim().is_empty(), "Missing MCP command");
    for var in names {
        ensure!(
            var.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && var.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                && !var.to_ascii_uppercase().starts_with("STRIX_"),
            "Invalid MCP environment name"
        );
    }
    Ok(())
}

fn load(conn: &Connection, id: i64) -> Result<Server> {
    let mut stmt = conn.prepare(
        "SELECT name,command,args,env_names,shared,enabled,revision,tools,secret_rev,mac
         FROM mcp_servers WHERE id=?1",
    )?;
    let mut rows = stmt.query([id])?;
    let row = rows.next()?.ok_or(super::McpServerNotFound(id))?;
    let mut policies = BTreeMap::new();
    let mut query = conn.prepare(
        "SELECT tool,policy,read_only,fingerprint FROM mcp_tool_policies WHERE server_id=?1",
    )?;
    let mut tools = query.query([id])?;
    while let Some(tool) = tools.next()? {
        let policy = serde_json::from_value(serde_json::Value::String(tool.get(1)?))?;
        policies.insert(
            tool.get(0)?,
            ToolPolicy {
                policy,
                read_only: tool.get(2)?,
                fingerprint: tool.get(3)?,
            },
        );
    }
    Ok(Server {
        id,
        name: row.get(0)?,
        command: row.get(1)?,
        args: serde_json::from_str(row.get_ref(2)?.as_str()?)?,
        env_names: serde_json::from_str(row.get_ref(3)?.as_str()?)?,
        shared: row.get(4)?,
        enabled: row.get(5)?,
        revision: row.get(6)?,
        tools: row
            .get::<_, Option<String>>(7)?
            .map(|v| serde_json::from_str(&v))
            .transpose()?,
        secret_rev: row.get(8)?,
        mac: row.get(9)?,
        policies,
    })
}

/// Whether `load` failed because of the stored values, not the database itself.
fn is_malformed(error: &anyhow::Error) -> bool {
    use rusqlite::Error;
    error.is::<serde_json::Error>()
        || error.is::<rusqlite::types::FromSqlError>()
        || matches!(
            error.downcast_ref::<Error>(),
            Some(
                Error::InvalidColumnType(..)
                    | Error::FromSqlConversionFailure(..)
                    | Error::IntegralValueOutOfRange(..)
            )
        )
}

fn require_trusted(server: &Server, key: &str) -> Result<()> {
    if !server.trusted(key)? {
        tracing::warn!(
            server = server.id,
            "MCP server signature does not match its settings"
        );
        bail!(CONFIRM);
    }
    Ok(())
}

/// The server as the user approved it. Fails when its settings were edited outside Strix.
pub(super) fn verified(conn: &Connection, id: i64, key: &str) -> Result<Server> {
    let server = load(conn, id)?;
    require_trusted(&server, key)?;
    Ok(server)
}

pub(super) fn server_id(conn: &Connection, name: &str) -> Result<i64> {
    conn.query_row("SELECT id FROM mcp_servers WHERE name=?", [name], |row| {
        row.get(0)
    })
    .optional()?
    .context("Unknown MCP server")
}

/// The policy a tool keeps once its definition has `fingerprint`. A changed definition loses
/// Allow and the read-only mark. Block stays, and so does a choice made for this definition.
fn policy_for_definition(current: Option<&ToolPolicy>, fingerprint: &str) -> ToolPolicy {
    let policy = match current {
        Some(current) if current.fingerprint == fingerprint => return current.clone(),
        Some(ToolPolicy {
            policy: Policy::Block,
            ..
        }) => Policy::Block,
        Some(_) | None => Policy::Ask,
    };
    ToolPolicy {
        policy,
        read_only: false,
        fingerprint: fingerprint.to_owned(),
    }
}

fn write_policy(conn: &Connection, id: i64, tool: &str, value: &ToolPolicy) -> Result<()> {
    let policy = serde_json::to_value(value.policy)?;
    conn.execute(
        "INSERT OR REPLACE INTO mcp_tool_policies(server_id,tool,policy,read_only,fingerprint)
         VALUES(?,?,?,?,?)",
        params![
            id,
            tool,
            policy.as_str(),
            value.read_only,
            value.fingerprint
        ],
    )?;
    Ok(())
}

fn resign(conn: &Connection, id: i64, key: &str) -> Result<Server> {
    let mut server = load(conn, id)?;
    server.sign(key)?;
    conn.execute(
        "UPDATE mcp_servers SET mac=? WHERE id=?",
        params![server.mac, id],
    )?;
    Ok(server)
}

fn record(conn: &Connection, entry: &str) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO mcp_secret_garbage(entry) VALUES (?)",
        [entry],
    )?;
    Ok(())
}

impl Hub {
    pub(crate) fn list_mcp_servers(&self) -> Result<Vec<ListedServer>> {
        let key = self.secrets().and_then(|s| s.existing_key());
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT id,name FROM mcp_servers ORDER BY name")?;
        let mut result = Vec::new();
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id = row.get(0)?;
            let server = match load(&conn, id) {
                Ok(server) => server,
                Err(error) if is_malformed(&error) => {
                    tracing::warn!(server = id, "Invalid MCP server data");
                    result.push(ListedServer::Invalid {
                        id,
                        name: row.get(1).ok(),
                    });
                    continue;
                }
                Err(error) => return Err(error),
            };
            let state = match &key {
                Err(_) => Trust::CredentialStoreUnavailable,
                Ok(Some(key)) if server.trusted(key)? => Trust::Trusted,
                Ok(_) => Trust::NeedsConfirmation,
            };
            result.push(ListedServer::Valid {
                digest: server.review_digest()?,
                server: Box::new(server),
                state,
            });
        }
        Ok(result)
    }

    fn stored_env(&self, server: &Server) -> Result<BTreeMap<String, String>> {
        let secrets = self.secrets()?;
        let values = secrets.get(&format!("{PREFIX}{}", server.secret_rev))?;
        let env: BTreeMap<String, String> = serde_json::from_str(&values)
            .map_err(|_| anyhow::anyhow!("Invalid MCP credentials"))?;
        ensure!(env.keys().eq(&server.env_names), "Missing MCP credentials");
        Ok(env)
    }

    /// The key that verifies stored servers. Reading it can prompt the user.
    pub(super) fn mcp_signing_key(&self) -> Result<String> {
        self.secrets()?.key(false)
    }

    pub(crate) fn launch_definition(&self, id: i64) -> Result<Launch> {
        let secrets = self.secrets()?;
        let key = secrets.key(false)?;
        let server = load(&self.conn(), id)?;
        require_trusted(&server, &key)?;
        let env = self.stored_env(&server)?;
        let mut current = load(&self.conn(), id)?;
        // Another project can refresh the unsigned cache during credential lookup.
        current.tools.clone_from(&server.tools);
        ensure!(current == server, CHANGED);
        Ok(Launch { server, env })
    }

    pub(crate) fn create_mcp_server(&self, draft: Draft) -> Result<Server> {
        self.save_server(None, draft)
    }

    pub(crate) fn update_mcp_server(&self, id: i64, draft: Draft) -> Result<Server> {
        self.save_server(Some(id), draft)
    }

    fn save_server(&self, id: Option<i64>, draft: Draft) -> Result<Server> {
        validate(&draft.name, &draft.command, draft.env.keys())?;
        let secrets = self.secrets()?;
        let old = id.map(|id| load(&self.conn(), id)).transpose()?;
        if let Some(server) = &old {
            require_trusted(server, &secrets.key(false)?)?;
        }
        // Compare even complete drafts. Only a complete draft can repair a lost entry.
        let retained = match old
            .as_ref()
            .map(|server| self.stored_env(server))
            .transpose()
        {
            Ok(values) => values,
            Err(_) if draft.env.values().all(Option::is_some) => None,
            Err(error) => return Err(error),
        };
        let mut values = BTreeMap::new();
        for (name, value) in draft.env {
            let value = value
                .or_else(|| retained.as_ref()?.get(&name).cloned())
                .context("Missing environment value")?;
            values.insert(name, value);
        }
        let encoded = serde_json::to_string(&values)?;
        secrets.check_size(&encoded)?;
        let key = secrets.key(id.is_none())?;

        let _guard = secrets.sweep.read().unwrap_or_else(|e| e.into_inner());
        let rotate = retained.as_ref() != Some(&values);
        let rev = match &old {
            Some(prior) if !rotate => prior.secret_rev.clone(),
            Some(_) | None => crate::auth::new_token(),
        };
        let entry = format!("{PREFIX}{rev}");
        if rotate {
            record(&self.conn(), &entry)?;
            secrets.set(&entry, &encoded)?;
        }
        let args = serde_json::to_string(&draft.args)?;
        let names = serde_json::to_string(&values.keys().collect::<Vec<_>>())?;
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let id = if let Some(prior) = &old {
            let current = load(&tx, prior.id)?;
            require_trusted(&current, &key)?;
            ensure!(
                current.revision == prior.revision && current.name == prior.name,
                CHANGED
            );
            let reset = current.command != draft.command
                || current.args != draft.args
                || current.env_names.iter().ne(values.keys());
            if reset {
                tx.execute(
                    "DELETE FROM mcp_tool_policies WHERE server_id=?",
                    [current.id],
                )?;
            }
            let changed = reset || rotate || current.shared != draft.shared;
            tx.execute(
                "UPDATE mcp_servers SET name=?1,command=?2,args=?3,env_names=?4,shared=?5,
                 secret_rev=?6,revision=revision+?7,tools=CASE WHEN ?7 THEN NULL ELSE tools END WHERE id=?8",
                params![draft.name, draft.command, args, names, draft.shared, rev, changed, current.id],
            )?;
            if rotate {
                record(&tx, &format!("{PREFIX}{}", current.secret_rev))?;
            }
            current.id
        } else {
            tx.execute(
                "INSERT INTO mcp_servers(name,command,args,env_names,shared,secret_rev,enabled,revision,mac)
                 VALUES(?,?,?,?,?,?,0,1,x'')",
                params![draft.name, draft.command, args, names, draft.shared, rev],
            )?;
            tx.last_insert_rowid()
        };
        if rotate {
            tx.execute("DELETE FROM mcp_secret_garbage WHERE entry=?", [entry])?;
        }
        let saved = resign(&tx, id, &key)?;
        tx.commit()?;
        drop(conn);
        if rotate && let Some(prior) = old {
            self.retire(&format!("{PREFIX}{}", prior.secret_rev));
        }
        tracing::info!(server = id, "Saved MCP server");
        Ok(saved)
    }

    fn change_server(
        &self,
        id: i64,
        revision: Option<i64>,
        change: impl FnOnce(&Connection, &Server) -> Result<()>,
    ) -> Result<Server> {
        let key = self.secrets()?.key(false)?;
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let current = load(&tx, id)?;
        require_trusted(&current, &key)?;
        ensure!(revision.is_none_or(|r| r == current.revision), CHANGED);
        change(&tx, &current)?;
        let saved = resign(&tx, id, &key)?;
        tx.commit()?;
        Ok(saved)
    }

    pub(crate) fn confirm(&self, id: i64, digest: &str) -> Result<Server> {
        let key = self.secrets()?.key(true)?;
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let current = load(&tx, id)?;
        ensure!(current.review_digest()? == digest, CHANGED);
        validate(&current.name, &current.command, current.env_names.iter())?;
        tx.execute(
            "UPDATE mcp_servers SET revision=revision+1 WHERE id=?",
            [current.id],
        )?;
        let saved = resign(&tx, current.id, &key)?;
        tx.commit()?;
        tracing::info!(server = current.id, "Confirmed MCP server");
        Ok(saved)
    }

    pub(crate) fn set_enabled(&self, id: i64, enabled: bool) -> Result<Server> {
        let saved = self.change_server(id, None, |tx, _| {
            tx.execute(
                "UPDATE mcp_servers SET enabled=?1,revision=revision+1 WHERE id=?2 AND enabled<>?1",
                params![enabled, id],
            )?;
            Ok(())
        })?;
        tracing::info!(server = id, enabled, "Set MCP server enabled state");
        Ok(saved)
    }

    // Read the cache in the same transaction as the policy write. A refresh can
    // replace the tool list without changing the server revision.
    pub(crate) fn set_cached_policy(
        &self,
        id: i64,
        revision: i64,
        tool: &str,
        policy: Policy,
        read_only: bool,
        expected: &str,
    ) -> Result<Server> {
        let saved = self.change_server(id, Some(revision), |tx, current| {
            let definition = current
                .tools
                .as_ref()
                .and_then(|v| v.as_array())
                .and_then(|tools| tools.iter().find(|t| t["name"] == tool))
                .context("Unknown MCP tool. Test the server again.")?;
            let fingerprint = super::fingerprint(definition)?;
            ensure!(fingerprint == expected, CHANGED);
            write_policy(
                tx,
                id,
                tool,
                &ToolPolicy {
                    policy,
                    read_only,
                    fingerprint,
                },
            )
        })?;
        tracing::info!(
            server = id,
            ?policy,
            read_only,
            "Set cached MCP tool policy"
        );
        Ok(saved)
    }

    /// Save a choice without the cached tool list. Only tests may: the API checks the list.
    #[cfg(test)]
    pub(crate) fn set_tool_policy(
        &self,
        id: i64,
        revision: i64,
        tool: &str,
        value: &ToolPolicy,
    ) -> Result<Server> {
        let saved = self.change_server(id, Some(revision), |tx, _| {
            write_policy(tx, id, tool, value)
        })?;
        tracing::info!(
            server = id,
            policy = ?value.policy,
            read_only = value.read_only,
            "Set MCP tool policy"
        );
        Ok(saved)
    }

    /// Withdraw approval of a tool whose definition no longer matches its fingerprint.
    /// `revision` is the server revision that returned the new definition.
    pub(crate) fn reset_tool_policy(
        &self,
        id: i64,
        revision: i64,
        tool: &str,
        fingerprint: &str,
    ) -> Result<Server> {
        let mut policy = Policy::Ask;
        let saved = self.change_server(id, Some(revision), |tx, server| {
            let value = policy_for_definition(server.policies.get(tool), fingerprint);
            policy = value.policy;
            write_policy(tx, id, tool, &value)
        })?;
        tracing::info!(
            server = id,
            ?policy,
            "Checked MCP tool policy against a changed definition"
        );
        Ok(saved)
    }

    /// Cache the tools that the server returned at `revision`.
    pub(crate) fn save_tool_list(
        &self,
        id: i64,
        revision: i64,
        tools: &[serde_json::Value],
    ) -> Result<Server> {
        let saved = self.change_server(id, Some(revision), |tx, _| {
            tx.execute(
                "UPDATE mcp_servers SET tools=? WHERE id=?",
                params![serde_json::to_string(tools)?, id],
            )?;
            Ok(())
        })?;
        tracing::debug!(server = id, tools = tools.len(), "Saved MCP tool list");
        Ok(saved)
    }

    pub(crate) fn delete_mcp_server(&self, id: i64) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        // An unreadable reference must not keep the user from removing the server.
        let rev: Option<String> = tx
            .query_row(
                "DELETE FROM mcp_servers WHERE id=? RETURNING secret_rev",
                [id],
                |row| Ok(row.get_ref(0)?.as_str().ok().map(str::to_owned)),
            )
            .optional()?
            .ok_or(super::McpServerNotFound(id))?;
        let entry = rev.map(|rev| format!("{PREFIX}{rev}"));
        if let Some(entry) = &entry {
            record(&tx, entry)?;
        }
        tx.commit()?;
        drop(conn);
        match &entry {
            Some(entry) => self.retire(entry),
            None => tracing::warn!(server = id, "MCP credential reference is unreadable"),
        }
        tracing::info!(server = id, "Removed MCP server");
        Ok(())
    }

    fn retire(&self, entry: &str) {
        if self.remove_entry(entry).is_err() {
            tracing::warn!("MCP credential cleanup deferred");
        }
    }

    fn remove_entry(&self, entry: &str) -> Result<()> {
        if !entry.starts_with(PREFIX) {
            return Ok(());
        }
        let used: bool = self.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM mcp_servers WHERE 'mcp-server-' || secret_rev=?)",
            [entry],
            |r| r.get(0),
        )?;
        if !used {
            self.secrets()?.delete(entry)?;
            self.conn()
                .execute("DELETE FROM mcp_secret_garbage WHERE entry=?", [entry])?;
        }
        Ok(())
    }

    pub(crate) fn cleanup_garbage(&self) -> Result<()> {
        let _guard = self
            .secrets()?
            .sweep
            .write()
            .unwrap_or_else(|e| e.into_inner());
        let entries = self
            .conn()
            .prepare("SELECT entry FROM mcp_secret_garbage")?
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut outcome = Ok(());
        for entry in entries {
            if let Err(error) = self.remove_entry(&entry) {
                outcome = Err(error);
            }
        }
        outcome
    }
}
