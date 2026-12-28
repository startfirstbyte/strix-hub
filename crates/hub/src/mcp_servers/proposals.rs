//! MCP servers that agents propose. A proposal is text for the user to review: it starts no
//! process, creates no server and holds no environment value. The user adds the server through the
//! desktop's create request and the desktop then dismisses the proposal.

use super::store::validate;
use crate::Hub;
use crate::hub::{Member, insert_event};
use crate::text::is_hidden_character;
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use serde::Serialize;
use std::{collections::BTreeSet, sync::Arc};

const PROPOSE_TOOL: &str = "hub_mcp_propose";
const MAX_PENDING: i64 = 20;
const MAX_REASON_CHARS: usize = 500;
const MAX_COMMAND_CHARS: usize = 1024;
const MAX_ARGS: usize = 64;
const MAX_ARG_CHARS: usize = 4096;
const MAX_ENV_NAMES: usize = 32;
const MAX_ENV_NAME_CHARS: usize = 128;

/// What an agent asks the user to add. Environment variables are names only.
pub(crate) struct ProposalDraft {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env_names: Vec<String>,
    pub shared: bool,
    pub reason: String,
}

/// A proposal that waits for the user.
#[derive(Serialize)]
pub(crate) struct Proposal {
    pub id: i64,
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env_names: Vec<String>,
    pub shared: bool,
    pub reason: String,
    pub proposed_by: String,
    pub created_at: i64,
}

#[derive(Debug)]
pub(crate) struct McpProposalNotFound(i64);

impl std::fmt::Display for McpProposalNotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MCP server proposal {} not found", self.0)
    }
}

impl std::error::Error for McpProposalNotFound {}

/// Whether `c` could make the card show something other than what would be saved and run. A
/// proposal is one line per value, so tabs and line breaks count, and so do a few invisible
/// characters that a skill script may hold.
fn is_unreadable(c: char) -> bool {
    c.is_control()
        || is_hidden_character(c)
        || matches!(
            c,
            '\u{00AD}' | '\u{2028}' | '\u{2029}' | '\u{2060}'..='\u{2064}' | '\u{E0000}'..='\u{E007F}'
        )
}

fn ensure_readable(what: &str, text: &str) -> Result<()> {
    if let Some(found) = text.chars().find(|c| is_unreadable(*c)) {
        anyhow::bail!(
            "{what} contains a control or hidden character (U+{:04X}). Remove it so the user sees exactly what you propose.",
            u32::from(found)
        );
    }
    Ok(())
}

/// Every rule that needs no database. Messages never repeat a value the agent sent, apart from
/// names that passed their own rule.
fn check(draft: &ProposalDraft) -> Result<()> {
    validate(&draft.name, &draft.command, draft.env_names.iter())?;
    ensure!(
        draft.command.chars().count() <= MAX_COMMAND_CHARS,
        "The command is longer than {MAX_COMMAND_CHARS} characters."
    );
    ensure_readable("The command", &draft.command)?;
    ensure!(
        draft.args.len() <= MAX_ARGS,
        "A proposal can have at most {MAX_ARGS} arguments."
    );
    for arg in &draft.args {
        ensure!(
            arg.chars().count() <= MAX_ARG_CHARS,
            "An argument is longer than {MAX_ARG_CHARS} characters."
        );
        ensure_readable("An argument", arg)?;
    }
    ensure!(
        draft.env_names.len() <= MAX_ENV_NAMES,
        "A proposal can have at most {MAX_ENV_NAMES} environment names."
    );
    let mut names = BTreeSet::new();
    for name in &draft.env_names {
        ensure!(
            name.len() <= MAX_ENV_NAME_CHARS,
            "An environment name is longer than {MAX_ENV_NAME_CHARS} characters."
        );
        ensure!(
            names.insert(name),
            "The environment name {name} appears more than once."
        );
    }
    let reason = draft.reason.trim();
    ensure!(!reason.is_empty(), "Give a reason for the proposal.");
    ensure!(
        reason.chars().count() <= MAX_REASON_CHARS,
        "The reason is longer than {MAX_REASON_CHARS} characters."
    );
    ensure_readable("The reason", &draft.reason)
}

/// The rules that depend on what is already stored.
fn ensure_room_for(conn: &Connection, name: &str) -> Result<()> {
    let exists = |sql: &str| conn.query_row(sql, [name], |row| row.get::<_, bool>(0));
    ensure!(
        !exists("SELECT EXISTS(SELECT 1 FROM mcp_servers WHERE name=?)")?,
        "An MCP server named {name} already exists."
    );
    ensure!(
        !exists("SELECT EXISTS(SELECT 1 FROM mcp_proposals WHERE name=?)")?,
        "A proposal for the MCP server {name} already waits for the user."
    );
    let pending: i64 =
        conn.query_row("SELECT count(*) FROM mcp_proposals", [], |row| row.get(0))?;
    ensure!(
        pending < MAX_PENDING,
        "{MAX_PENDING} MCP server proposals already wait for the user. Ask the user to add or dismiss some in Connections."
    );
    Ok(())
}

impl Hub {
    /// Save an MCP server proposal for the agent that holds `key`, while its turn lasts. A turn
    /// that cannot write may propose. Fails for an invalid draft or a taken name, and then writes
    /// nothing.
    pub(crate) async fn propose_mcp_server(
        self: &Arc<Self>,
        key: &str,
        draft: ProposalDraft,
    ) -> Result<String> {
        self.while_turn_lasts(key, PROPOSE_TOOL, |member| {
            self.run_blocking(move |h| h.save_mcp_proposal(&member, &draft))
        })
        .await
    }

    fn save_mcp_proposal(&self, member: &Member, draft: &ProposalDraft) -> Result<String> {
        check(draft).inspect_err(|_| log_refusal(member))?;
        let args = serde_json::to_string(&draft.args)?;
        let env_names = serde_json::to_string(&draft.env_names)?;
        let name = &draft.name;
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        ensure_room_for(&tx, name).inspect_err(|_| log_refusal(member))?;
        tx.execute(
            "INSERT INTO mcp_proposals(name,command,args,env_names,shared,reason,proposed_by)
             VALUES(?,?,?,?,?,?,?)",
            params![
                name,
                draft.command,
                args,
                env_names,
                draft.shared,
                draft.reason.trim(),
                member.label
            ],
        )?;
        let id = tx.last_insert_rowid();
        // Other agents read room events, so this one carries no command, argument or reason.
        insert_event(
            &tx,
            member.room_id,
            &format!(
                "{} proposed the MCP server {name}. Review it in Connections.",
                member.label
            ),
        )?;
        tx.commit()?;
        tracing::info!(
            proposal = id,
            server = %name,
            member = member.id,
            room = member.room_id,
            "Saved MCP server proposal"
        );
        Ok(format!(
            "MCP server {name} saved as a proposal. Nothing runs until the user adds it in Connections. Tell the user in your reply."
        ))
    }

    /// The proposals that wait for the user, oldest first.
    pub(crate) fn list_mcp_proposals(&self) -> Result<Vec<Proposal>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id,name,command,args,env_names,shared,reason,proposed_by,created_at
             FROM mcp_proposals ORDER BY id",
        )?;
        let mut rows = stmt.query([])?;
        let mut proposals = Vec::new();
        while let Some(row) = rows.next()? {
            proposals.push(Proposal {
                id: row.get(0)?,
                name: row.get(1)?,
                command: row.get(2)?,
                args: serde_json::from_str(row.get_ref(3)?.as_str()?)?,
                env_names: serde_json::from_str(row.get_ref(4)?.as_str()?)?,
                shared: row.get(5)?,
                reason: row.get(6)?,
                proposed_by: row.get(7)?,
                created_at: row.get(8)?,
            });
        }
        Ok(proposals)
    }

    /// Remove a proposal. Fails with [`McpProposalNotFound`] when there is none with `id`.
    pub(crate) fn dismiss_mcp_proposal(&self, id: i64) -> Result<()> {
        let removed = self
            .conn()
            .execute("DELETE FROM mcp_proposals WHERE id=?", [id])?;
        ensure!(removed > 0, McpProposalNotFound(id));
        tracing::info!(proposal = id, "Dismissed MCP server proposal");
        Ok(())
    }
}

fn log_refusal(member: &Member) {
    tracing::info!(
        member = member.id,
        room = member.room_id,
        "Refused an MCP server proposal"
    );
}
