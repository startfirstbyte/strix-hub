use super::digest::render_quoted_context;
use super::*;

const MAX_HANDOFF_TOKENS: usize = 1_500;

impl Hub {
    pub(crate) fn save_handoff(&self, key: &str, handoff: &str) -> Result<String> {
        let conn = self.conn();
        let member = find_member(&conn, key)?.ok_or_else(|| anyhow!("Invalid member_key"))?;
        let handoff = handoff.trim();
        if handoff.is_empty() {
            bail!("Session handoff cannot be empty");
        }
        if text::estimate_tokens(handoff) > MAX_HANDOFF_TOKENS {
            bail!(
                "Session handoff exceeds the {MAX_HANDOFF_TOKENS}-token limit. Shorten it and try again."
            );
        }

        let through: i64 = conn.query_row(
            "INSERT OR REPLACE INTO member_handoffs(member_id, text, through_msg_id)
             VALUES (?1, ?2, (SELECT COALESCE(max(id), 0) FROM messages WHERE room_id = ?3))
             RETURNING through_msg_id",
            params![member.id, handoff, member.room_id],
            |row| row.get(0),
        )?;
        tracing::debug!(target: super::LOG_TARGET, room = member.room_id, member = member.id, through, "Saved session handoff");
        Ok(format!("Handoff saved through #{through}."))
    }
}

pub(super) fn append_session_handoff(
    conn: &Connection,
    member: &Member,
    out: &mut String,
    budget: &mut usize,
) -> Result<Option<i64>> {
    if member.read_upto.is_some() {
        return Ok(None);
    }
    let handoff: Option<(i64, String, i64)> = conn
        .query_row(
            "SELECT id, text, through_msg_id FROM member_handoffs WHERE member_id = ?1",
            [member.id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((id, handoff, through)) = handoff else {
        return Ok(None);
    };
    let section = render_quoted_context(
        &format!("## Your handoff from the previous session (written at #{through})"),
        &handoff,
    );
    let section = text::take_tokens(&section, MAX_HANDOFF_TOKENS);
    out.push_str(section.trim_end());
    out.push('\n');
    *budget = budget.saturating_sub(text::estimate_tokens(section));
    Ok(Some(id))
}
