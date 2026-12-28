//! Log decisions at their owner. Waiters and provider replies only relay the outcome.
use crate::hub::Hub;
use rusqlite::{Connection, Params};

#[derive(Clone, Copy)]
pub(crate) enum DenialSource {
    User,
    Expired,
    WritePolicy,
    /// The user's policy for an MCP tool.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "Agent tools call the gate in #21")
    )]
    Policy,
    NotReviewable,
    TurnEnded,
    ProviderExit,
    Unidentified,
    Error,
}

impl DenialSource {
    fn name(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Expired => "expired",
            Self::WritePolicy => "write_policy",
            Self::Policy => "policy",
            Self::NotReviewable => "not_reviewable",
            Self::TurnEnded => "turn_ended",
            Self::ProviderExit => "provider_exit",
            Self::Unidentified => "unidentified",
            Self::Error => "error",
        }
    }
}

// Tool names can come from untrusted MCP input or old database rows.
fn safe_tool(tool: &str) -> &'static str {
    match tool.trim() {
        "Bash" => "Bash",
        "Edit" => "Edit",
        "Write" => "Write",
        "MultiEdit" => "MultiEdit",
        "NotebookEdit" => "NotebookEdit",
        "Read" => "Read",
        "Glob" => "Glob",
        "Grep" => "Grep",
        "WebFetch" => "WebFetch",
        "WebSearch" => "WebSearch",
        "AntigravityCommand" => "AntigravityCommand",
        "Task" => "Task",
        "SkillScript" => "SkillScript",
        "SkillScriptAdd" => "SkillScriptAdd",
        "McpTool" => "McpTool",
        _ => "unknown",
    }
}

pub(crate) fn log_denial(
    source: DenialSource,
    tool: &str,
    member: Option<i64>,
    room: Option<i64>,
    task: Option<i64>,
    request: Option<i64>,
) {
    tracing::info!(target: super::LOG_TARGET, member, room, task, request,
        tool = safe_tool(tool), source = source.name(), "Permission denied");
}

impl Hub {
    pub(crate) fn log_blocked_action(
        &self,
        source: DenialSource,
        tool: &str,
        member: i64,
        room: i64,
    ) {
        log_denial(
            source,
            tool,
            Some(member),
            Some(room),
            self.exec_task(member),
            None,
        );
    }
}

// RETURNING ties each event to a pending row that actually changed, even when
// the sweep, a dropped waiter and provider shutdown race to close the same card.
pub(super) fn expire_requests(
    conn: &Connection,
    sql: &str,
    params: impl Params,
) -> rusqlite::Result<usize> {
    let mut stmt = conn.prepare(&format!(
        "{sql} RETURNING id, member_id, room_id, task_id, tool_name"
    ))?;
    let mut rows = stmt.query(params)?;
    let mut expired = Vec::new();
    while let Some(row) = rows.next()? {
        // Keep only static labels and IDs. Logging must not turn a malformed
        // historical value into a new failure of the expiry operation.
        let tool = row
            .get_ref(4)
            .ok()
            .and_then(|v| v.as_str().ok())
            .map(safe_tool)
            .unwrap_or("unknown");
        expired.push((
            row.get(0).ok(),
            row.get(1).ok(),
            row.get(2).ok(),
            row.get(3).ok(),
            tool,
        ));
    }
    // Finish the statement before reporting any transitions.
    let count = expired.len();
    for (request, member, room, task, tool) in expired {
        log_denial(DenialSource::Expired, tool, member, room, task, request);
    }
    Ok(count)
}
