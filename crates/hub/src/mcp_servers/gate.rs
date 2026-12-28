//! The one way an agent reaches the tools of a local MCP server. Every provider runs Strix tools
//! without asking, so the user's policy is applied here, before anything reaches a server.
//!
//! A call is admitted, checked against the live definition, approved on a card when the policy
//! is Ask, and checked once more at the commit point. `tools/call` is sent only after that.

use super::{ListedServer, Policy, ProcessFailed, Server, ToolPolicy, Trust, fingerprint, store};
use crate::Hub;
use crate::hub::Member;
use crate::permissions::{DenialSource, MCP_TOOL, PromptOutcome, WritePolicy, member_folder};
use anyhow::{Context, Result, anyhow, bail, ensure};
use rmcp::model::CallToolRequestParams;
use rusqlite::Connection;
use serde_json::{Map, Value};
use std::{path::PathBuf, sync::Arc};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

const CARD_REASON: &str =
    "Call an MCP tool. The server runs outside the agent sandbox with your desktop access.";
const CHANGED: &str = "The MCP tool, its permission or this turn's access changed. The tool did not run. Request the call again if it is still needed.";
const BLOCKED: &str = "The user blocked this MCP tool.";
const NEEDS_MARK: &str =
    "This turn cannot write, and the user has not marked this MCP tool as read-only.";

/// The tools one server offers the caller, or one line saying why it offers none.
pub(crate) struct ServerTools {
    pub server: String,
    pub tools: Result<Vec<Value>, String>,
}

/// The facts a call was admitted with. The commit point compares them with the current ones.
struct Admitted {
    member: Member,
    server: i64,
    name: String,
    revision: i64,
    folder: PathBuf,
    writes: bool,
    full_access: bool,
    cancelled: CancellationToken,
    exited: CancellationToken,
}

/// The member side of a call: who asks, where, and with what access.
struct Caller {
    member: Member,
    folder: PathBuf,
    writes: bool,
}

impl Hub {
    /// Call `tool` of `server` for the agent that holds `key`, under the user's policy for it.
    ///
    /// Sends `tools/call` at most once, and only when the tool is set to Allow or the user allowed
    /// this call. Ending the turn drops the call, expires its card and cancels a call in flight.
    pub(crate) async fn mcp_gated_call(
        self: &Arc<Self>,
        key: &str,
        server: &str,
        tool: &str,
        arguments: Map<String, Value>,
    ) -> Result<Value> {
        let (server, tool) = (server.to_owned(), tool.to_owned());
        self.while_turn_lasts(key, MCP_TOOL, |member| {
            self.gate_call(member, server, tool, arguments)
        })
        .await
        .map_err(|error| match error.downcast::<ProcessFailed>() {
            Ok(failed) => anyhow!(failed.kind().to_owned()),
            Err(error) => error,
        })
    }

    /// The tools the agent may use, per enabled server in name order. Blocked tools are left out,
    /// and a turn that cannot write sees only tools the user marked read-only. With `only`, no
    /// other server is started.
    pub(crate) async fn mcp_gated_tools(
        self: &Arc<Self>,
        key: &str,
        only: Option<&str>,
    ) -> Result<Vec<ServerTools>> {
        let only = only.map(str::to_owned);
        self.while_turn_lasts(key, MCP_TOOL, |member| self.list_gated_tools(member, only))
            .await
    }

    async fn gate_call(
        self: &Arc<Self>,
        member: Member,
        server: String,
        tool: String,
        arguments: Map<String, Value>,
    ) -> Result<Value> {
        // Taken before the first await, so they are the tokens of the turn that asked.
        let tokens = self.turn_tokens(member.id).context("Turn ended")?;
        let name = tool.clone();
        let admitted = Arc::new(
            self.run_blocking(move |h| h.admit_mcp_call(member, tokens, &server, &name))
                .await?,
        );
        let live = self.live_fingerprint(&admitted, &tool).await?;
        let (call, name, seen) = (admitted.clone(), tool.clone(), live.clone());
        let policy = self
            .run_blocking(move |h| h.check_mcp_definition(&call, &name, &seen))
            .await?;
        let approved = match policy {
            Policy::Allow => false,
            Policy::Ask => {
                self.ask_mcp_call(&admitted, &tool, &arguments).await?;
                // The server may have redefined the tool while the card waited.
                ensure!(
                    self.live_fingerprint(&admitted, &tool).await? == live,
                    CHANGED
                );
                true
            }
            Policy::Block => bail!(BLOCKED),
        };
        let (call, name) = (admitted.clone(), tool.clone());
        let seen = live.clone();
        self.run_blocking(move |h| h.commit_mcp_call(&call, &name, &seen, approved))
            .await
            .inspect_err(|_| {
                tracing::info!(
                    server = admitted.server,
                    member = admitted.member.id,
                    room = admitted.member.room_id,
                    approved,
                    "Refused an MCP tool call before sending it"
                );
            })?;
        self.mcp_call_approved(
            (admitted.server, admitted.revision),
            &live,
            &admitted.folder,
            CallToolRequestParams::new(tool).with_arguments(arguments),
            CancellationToken::new(),
        )
        .await
    }

    fn mcp_caller(&self, conn: &Connection, member: Member) -> Result<Caller> {
        let folder = member_folder(conn, member.id)?
            .filter(|folder| !folder.is_empty())
            .context("This room has no project folder, so MCP tools are unavailable.")?;
        let writes = self.write_policy(conn, member.id)? == WritePolicy::Full;
        Ok(Caller {
            member,
            folder: folder.into(),
            writes,
        })
    }

    /// Refuse what needs no server process to refuse.
    fn admit_mcp_call(
        &self,
        member: Member,
        (cancelled, exited): (CancellationToken, CancellationToken),
        server: &str,
        tool: &str,
    ) -> Result<Admitted> {
        // A line break in the name could fake the card's layout and the room event.
        ensure!(
            !tool.is_empty() && !tool.chars().any(char::is_control),
            "Invalid MCP tool name"
        );
        let key = self.mcp_signing_key()?;
        let conn = self.conn();
        let id = store::server_id(&conn, server)?;
        let server = store::verified(&conn, id, &key)?;
        ensure!(server.enabled, "MCP server disabled");
        let caller = self.mcp_caller(&conn, member)?;
        let rule = server.policies.get(tool);
        if rule.is_some_and(|rule| rule.policy == Policy::Block) {
            self.log_mcp_refusal(DenialSource::Policy, &caller.member);
            bail!(BLOCKED);
        }
        if !caller.writes && !rule.is_some_and(|rule| rule.read_only) {
            self.log_mcp_refusal(DenialSource::WritePolicy, &caller.member);
            bail!(NEEDS_MARK);
        }
        Ok(Admitted {
            full_access: self.holds_full_access(caller.member.room_id, caller.member.id),
            member: caller.member,
            server: id,
            name: server.name,
            revision: server.revision,
            folder: caller.folder,
            writes: caller.writes,
            cancelled,
            exited,
        })
    }

    fn log_mcp_refusal(&self, source: DenialSource, member: &Member) {
        self.log_blocked_action(source, MCP_TOOL, member.id, member.room_id);
    }

    /// Start the server in the member's folder if needed, and fingerprint the tool it lists there.
    async fn live_fingerprint(self: &Arc<Self>, call: &Admitted, tool: &str) -> Result<String> {
        let tools = self
            .mcp_tools_revision(call.server, call.revision, &call.folder)
            .await?;
        let definition = tools
            .as_array()
            .and_then(|tools| tools.iter().find(|t| t["name"] == tool))
            .ok_or_else(|| anyhow!("Unknown MCP tool. List the tools again."))?;
        fingerprint(definition)
    }

    /// The policy that applies to the definition the server lists now. A choice made for another
    /// definition is withdrawn here.
    fn check_mcp_definition(&self, call: &Admitted, tool: &str, live: &str) -> Result<Policy> {
        let key = self.mcp_signing_key()?;
        let server = store::verified(&self.conn(), call.server, &key)?;
        ensure!(server.revision == call.revision, CHANGED);
        let mut rule = server.policies.get(tool).cloned();
        if rule.as_ref().is_some_and(|rule| rule.fingerprint != live) {
            let server = self.reset_tool_policy(call.server, call.revision, tool, live)?;
            rule = server.policies.get(tool).cloned();
        }
        if !call.writes && !rule.as_ref().is_some_and(|rule| rule.read_only) {
            self.log_mcp_refusal(DenialSource::WritePolicy, &call.member);
            bail!(NEEDS_MARK);
        }
        Ok(rule.map_or(Policy::Ask, |rule| rule.policy))
    }

    /// Show the card and wait. Returns only when the user allowed this one call.
    async fn ask_mcp_call(
        self: &Arc<Self>,
        call: &Admitted,
        tool: &str,
        arguments: &Map<String, Value>,
    ) -> Result<()> {
        let mut shown = Value::Object(arguments.clone());
        shown.sort_all_objects();
        let card = format!(
            "{}: {tool}\n{}",
            call.name,
            serde_json::to_string_pretty(&shown)?
        );
        let (outcome, _) = self
            .ask_live_approval(
                call.member.id,
                MCP_TOOL.to_owned(),
                card,
                Some(CARD_REASON.to_owned()),
                self.mcp_clients.card_wait(),
            )
            .await?;
        match outcome {
            PromptOutcome::Allow => Ok(()),
            PromptOutcome::Deny(reason) => bail!("{reason}"),
        }
    }

    /// The commit point. Everything that could withdraw the permission is read under the database
    /// lock, so a change that committed before this moment stops the call.
    fn commit_mcp_call(
        &self,
        call: &Admitted,
        tool: &str,
        live: &str,
        approved: bool,
    ) -> Result<()> {
        // The credential store can prompt, so read the key before taking the lock.
        let key = self.mcp_signing_key()?;
        let conn = self.conn();
        ensure!(
            !call.cancelled.is_cancelled() && !call.exited.is_cancelled(),
            "Turn ended"
        );
        let server = store::verified(&conn, call.server, &key)?;
        ensure!(server.enabled && server.revision == call.revision, CHANGED);
        let writes = self.write_policy(&conn, call.member.id)? == WritePolicy::Full;
        ensure!(writes == call.writes, CHANGED);
        ensure!(
            !call.full_access || self.holds_full_access(call.member.room_id, call.member.id),
            CHANGED
        );
        ensure!(
            still_permitted(server.policies.get(tool), live, approved, writes),
            CHANGED
        );
        tracing::info!(
            server = call.server,
            member = call.member.id,
            room = call.member.room_id,
            approved,
            "Sending an MCP tool call"
        );
        Ok(())
    }

    async fn list_gated_tools(
        self: &Arc<Self>,
        member: Member,
        only: Option<String>,
    ) -> Result<Vec<ServerTools>> {
        let (caller, servers) = self
            .run_blocking(move |h| {
                let caller = h.mcp_caller(&h.conn(), member)?;
                Ok((caller, h.list_mcp_servers()?))
            })
            .await?;
        let mut listed = Vec::new();
        let mut pending = JoinSet::new();
        for entry in servers {
            let ListedServer::Valid { server, state, .. } = entry else {
                continue;
            };
            // A read turn has nothing to see on a server without a marked tool, so leave it off.
            let hidden = !caller.writes && !server.policies.values().any(|rule| rule.read_only);
            let unwanted = only.as_ref().is_some_and(|name| *name != server.name);
            if !server.enabled || hidden || unwanted {
                continue;
            }
            if let Some(blocked) = untrusted(state) {
                listed.push(ServerTools {
                    server: server.name,
                    tools: Err(blocked.into()),
                });
                continue;
            }
            let (hub, folder, writes) = (self.clone(), caller.folder.clone(), caller.writes);
            pending.spawn(async move {
                let tools = match hub.mcp_tools(server.id, &folder).await {
                    Ok(tools) => permitted_tools(&server, &tools, writes),
                    Err(error) => Err(error),
                };
                ServerTools {
                    server: server.name,
                    // The rest of the message can hold the server's stderr.
                    tools: tools
                        .map_err(|error| ProcessFailed(error.to_string()).kind().to_owned()),
                }
            });
        }
        // Dropping the set on a cancelled turn aborts the listings still running.
        while let Some(done) = pending.join_next().await {
            listed.push(done.context("MCP tool listing stopped")?);
        }
        listed.sort_by(|a, b| a.server.cmp(&b.server));
        Ok(listed)
    }
}

/// Why a server in this state is not started.
fn untrusted(state: Trust) -> Option<&'static str> {
    match state {
        Trust::Trusted => None,
        Trust::NeedsConfirmation => Some("MCP server needs confirmation in Connections"),
        Trust::CredentialStoreUnavailable => Some("The credential store is unavailable"),
    }
}

/// Whether the current rule still allows a call of the definition `live`.
fn still_permitted(rule: Option<&ToolPolicy>, live: &str, approved: bool, writes: bool) -> bool {
    let Some(rule) = rule else {
        // A tool without a rule is Ask and not read-only.
        return approved && writes;
    };
    let granted = match rule.policy {
        Policy::Allow => true,
        Policy::Ask => approved,
        Policy::Block => false,
    };
    granted && rule.fingerprint == live && (writes || rule.read_only)
}

fn permitted_tools(server: &Server, tools: &Value, writes: bool) -> Result<Vec<Value>> {
    let mut permitted = Vec::new();
    for tool in tools.as_array().into_iter().flatten() {
        let rule = tool["name"]
            .as_str()
            .and_then(|name| server.policies.get(name));
        if rule.is_some_and(|rule| rule.policy == Policy::Block) {
            continue;
        }
        let marked = match rule {
            Some(rule) if rule.read_only => rule.fingerprint == fingerprint(tool)?,
            Some(_) | None => false,
        };
        if writes || marked {
            permitted.push(tool.clone());
        }
    }
    Ok(permitted)
}
