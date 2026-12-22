//! Permission approval for agents. Phase 1 approves after a turn and wakes the agent again.
//!
//! When an agent is blocked on a command or tool, the Hub records a permission request. The user
//! can allow once, always allow in the project, or deny. Approved rules are passed
//! to the agent's next turn (Claude: `--allowedTools`; Antigravity: `settings.json`).
//! Users approve through the management API. Agents have no approval tool.
//! See current rules in `docs/domain/permissions.md` and original design in `docs/archive/permissions-design.md`.

use crate::agents::Provider;
use anyhow::{Result, bail};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

mod decision;
mod denial;
pub(crate) use denial::{DenialSource, log_denial};
mod full_access;
mod grants;
mod live;
mod policy;
mod prompt_waits;
mod requests;
mod rules;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::DenialCapture;

pub(crate) use full_access::FullAccessGrant;
pub(crate) use prompt_waits::PromptWaits;

pub(crate) use policy::WritePolicy;
pub(crate) use requests::{
    PENDING_REQUEST_FILTER, expire_task_permissions, has_pending_for_task, pending_count,
};

pub(crate) use decision::was_approved_always;
pub(crate) use rules::{is_dangerous, revoke_risky_prefix_rules, well_formed_rule};

const LOG_TARGET: &str = module_path!();
/// Requests for authorization that haven't been processed for so long have expired.
pub(crate) const REQUEST_TTL_SECS: i64 = 24 * 3600;
/// Interface just about the closest requirement of a room.
const MAX_LISTED: i64 = 200;
/// Pass a card that the agent has another card waiting for: turn back this second, so that the browsers
/// And then they're put together in one turn, and there's enough rules.
pub(crate) const PERMISSION_SETTLE_SECS: i64 = 5;
/// Claude Code asks the right in the middle of the turn: hold the maximum number of queries and return the refusal (card still open).
pub(crate) const PERMISSION_PROMPT_WAIT: std::time::Duration =
    std::time::Duration::from_secs(5 * 60);
/// The longest a Strix MCP call can take: the approval wait, a skill script run, and a margin.
/// Provider MCP timeouts must be at least this, or the provider gives up and the agent retries
/// while the card or the script is still running.
pub(crate) const MCP_CALL_BUDGET: std::time::Duration = std::time::Duration::from_secs(
    PERMISSION_PROMPT_WAIT.as_secs() + crate::skills::SCRIPT_TIMEOUT.as_secs() + 60,
);
/// The display commands longer than this are cut.
const MAX_COMMAND_CHARS: usize = 2000;
/// Maximize the number of bytes.
const MAX_INPUT_JSON_BYTES: usize = 20_000;
/// The length of the summary command in the room's event sequence.
const EVENT_COMMAND_CHARS: usize = 60;

/// Room setting applied at the start of each Strix-managed turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RoomPermissionMode {
    Auto,
    Manual,
    AcceptEdits,
    FullAccess,
}

impl RoomPermissionMode {
    pub(crate) const STORED: [Self; 3] = [Self::Auto, Self::Manual, Self::AcceptEdits];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Manual => "manual",
            Self::AcceptEdits => "accept_edits",
            Self::FullAccess => "full_access",
        }
    }

    /// Whether a turn in this mode runs an always-allowed skill script without a card, and may
    /// offer to always allow one. Manual asks every time.
    pub(crate) fn honors_script_trust(self) -> bool {
        match self {
            Self::Auto | Self::AcceptEdits | Self::FullAccess => true,
            Self::Manual => false,
        }
    }

    pub(crate) fn uses_isolation(self, provider: Provider, isolated_session: bool) -> bool {
        provider == Provider::Antigravity
            && (!matches!(self, Self::Auto | Self::FullAccess) || isolated_session)
    }

    pub(crate) fn unsupported_reason(self, provider: Provider) -> Option<&'static str> {
        if self.uses_isolation(provider, false) {
            crate::agents::antigravity_review_unavailable_reason()
        } else {
            None
        }
    }
}

impl rusqlite::types::FromSql for RoomPermissionMode {
    fn column_result(value: rusqlite::types::ValueRef<'_>) -> rusqlite::types::FromSqlResult<Self> {
        let value = value.as_str()?;
        Self::STORED
            .into_iter()
            .find(|mode| mode.as_str() == value)
            .ok_or_else(|| {
                rusqlite::types::FromSqlError::Other(
                    anyhow::anyhow!("Invalid room permission mode").into(),
                )
            })
    }
}

pub(crate) fn validate_room_provider(
    conn: &Connection,
    room_id: i64,
    provider: Provider,
) -> Result<()> {
    let mode: Option<RoomPermissionMode> = conn.query_row(
        "SELECT permission_mode FROM rooms WHERE id = ?1",
        [room_id],
        |row| row.get(0),
    )?;
    if let Some(reason) = mode.and_then(|mode| mode.unsupported_reason(provider)) {
        bail!("{reason} Choose Auto to add this provider without isolation.");
    }
    Ok(())
}

/// Once the tool is denied permission (the `permission_denials` goal in the result of Claude Code).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Denial {
    pub(crate) tool_name: String,
    #[serde(default, alias = "tool_input")]
    pub(crate) input: Value,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PermissionRequestView {
    pub(crate) id: i64,
    pub(crate) member_id: i64,
    /// The agent's license plate.
    pub(crate) from: String,
    pub(crate) provider: String,
    pub(crate) tool_name: String,
    pub(crate) command: String,
    pub(crate) reason: Option<String>,
    /// Proposed (or given) rules, Claude-style; many rules are one line per line.
    pub(crate) rule: String,
    /// The transition to Antigravity of the rules, connected by an "", when there is an equivalent.
    pub(crate) agy_rule: Option<String>,
    /// Each rule (separate into multiple sections) allows the current card to select for each.
    pub(crate) rules: Vec<RuleOption>,
    pub(crate) dangerous: bool,
    /// The rule of thumb is that the syntax is not separable: just Allow once.
    pub(crate) once_only: bool,
    pub(crate) provider_approval: bool,
    /// The card can be answered with "always": a waiting skill script run that this project may
    /// always allow.
    pub(crate) script_trust: bool,
    pub(crate) delivery: Option<String>,
    /// The pending card that the proposed rule has been covered by the project's Always rule: the order remains
    /// blocking means that the rule is invalid (like P5), the alert card to the user.
    pub(crate) already_allowed: Vec<String>,
    /// Claude Code is waiting for an answer right in the middle: no rules match.
    /// Allow once, the hub pays straight for that run.
    pub(crate) in_turn: bool,
    pub(crate) status: String,
    pub(crate) note: Option<String>,
    pub(crate) created_at: i64,
    pub(crate) decided_at: Option<i64>,
}

/// A rule of thumb on the license card.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct RuleOption {
    pub(crate) rule: String,
    /// The copy will record for Antigravity, when the provider = antigravity and has an equivalent.
    pub(crate) agy_rule: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PermissionRuleView {
    pub(crate) id: i64,
    pub(crate) project_id: i64,
    pub(crate) provider: String,
    pub(crate) rule: String,
    pub(crate) scope: String,
    pub(crate) member_id: Option<i64>,
    pub(crate) preexisting: bool,
    pub(crate) created_at: i64,
}

/// The rule for an agent's run.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct TurnRule {
    pub(crate) id: i64,
    pub(crate) provider: String,
    pub(crate) rule: String,
    pub(crate) scope: String,
    pub(crate) preexisting: bool,
    pub(crate) written: bool,
}

/// The rule information just recovered, to call the place to remove it from the provider's configuration.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Revoked {
    pub(crate) provider: String,
    pub(crate) rule: String,
    pub(crate) preexisting: bool,
    pub(crate) written: bool,
}

// -------------------------------------------------------------------- Helpers

/// The `provider` value of the rule: the same as `members.app`; the old Gemini CLI has moved to antigravity.
fn provider_of(app: &str) -> &str {
    match app {
        "gemini_cli" | "antigravity" => Provider::Antigravity.app(),
        other => other,
    }
}

/// Rules in the room message: each cut as command in the request message, linked by "`, `".
fn rules_text(rules: &[String]) -> String {
    rules
        .iter()
        .map(|r| one_line(r, EVENT_COMMAND_CHARS))
        .collect::<Vec<_>>()
        .join("`, `")
}

pub(crate) fn one_line(s: &str, max_chars: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        flat
    } else {
        let cut: String = flat.chars().take(max_chars).collect();
        format!("{}…", cut.trim_end())
    }
}

/// The answer to Claude Code's once-interrogative question is right in the middle (`--permission-prompt-tool`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PromptOutcome {
    Allow,
    /// A message to Claude Code.
    Deny(String),
}

/// Recognize permission notices, including those already stored in room history.
pub(crate) fn is_permission_notice(body: &str) -> bool {
    body.contains(" requested permission: ")
        || is_grant_notice(body)
        || body.starts_with("Allowed once `")
        || body.starts_with("Always allowed `")
        || body.starts_with("User denied permission for `")
        || body.starts_with("Permission request #")
        || body.contains(" xin quyền: ")
        || body.starts_with("Đã cho phép một lần `")
        || body.starts_with("Người dùng từ chối quyền `")
        || body.starts_with("Yêu cầu quyền #")
}

/// Recognize the grant notices that wake the requesting member to retry the blocked step:
/// the decision notice and the notice for a rule granted during the previous turn.
pub(crate) fn is_grant_notice(body: &str) -> bool {
    body.starts_with("Granted permission for `")
        || body.starts_with("Đã cấp quyền `")
        || (body.starts_with("Permission for `") && body.ends_with("retry the blocked step."))
        || (body.starts_with("Quyền `") && body.ends_with("chạy lại bước bị chặn."))
}

/// Write a line of events into the room and let it wake up a member alone.
fn notify_decision(conn: &Connection, id: i64, room: i64, member: i64, body: &str) -> Result<()> {
    let task = conn.query_row(
        "SELECT task_id FROM permission_requests WHERE id=?1",
        [id],
        |r| r.get(0),
    )?;
    notify_member(conn, room, member, task, body)
}

fn notify_member(
    conn: &Connection,
    room_id: i64,
    member_id: i64,
    task_id: Option<i64>,
    body: &str,
) -> Result<()> {
    conn.execute(
        "INSERT INTO messages(room_id,kind,body,task_id) VALUES (?1,'event',?2,?3)",
        params![room_id, body, task_id],
    )?;
    let msg = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO inbox(member_id, message_id, wake) VALUES (?1, ?2, 1)",
        params![member_id, msg],
    )?;
    Ok(())
}
