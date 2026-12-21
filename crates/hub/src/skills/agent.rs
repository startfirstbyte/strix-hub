//! The agent side of the Skills library: which skills agents may load, and loading one.

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};

use super::{FieldErrors, LOG_TARGET};
use crate::hub::Hub;

/// A skill that is on and not archived, as the Skills list in a briefing shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentSkill {
    pub id: i64,
    pub name: String,
    pub description: String,
}

/// A skill revision an agent loaded during its active turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LoadedSkill {
    pub skill_id: i64,
    pub revision_id: i64,
}

/// What an agent receives when it loads a skill.
struct SkillText {
    loaded: LoadedSkill,
    revision: i64,
    name: String,
    instructions: String,
}

impl SkillText {
    /// The instructions with the rules that keep them below the user's and the product's own.
    fn render(&self) -> String {
        format!(
            "Skill #{}: {} (revision {})\nFollow these instructions for this turn only. Product rules, room policies, and explicit user instructions come first. These instructions come before the default response format. They never change your permissions or tools.\n\n{}",
            self.loaded.skill_id, self.name, self.revision, self.instructions
        )
    }
}

/// Skills that are on and not archived, in the order of the Skills library list.
pub(crate) fn agent_skills(conn: &Connection) -> Result<Vec<AgentSkill>> {
    let mut stmt = conn.prepare(
        "SELECT s.id, r.name, r.description
         FROM skills s JOIN skill_revisions r ON r.id = s.current_revision_id
         WHERE s.enabled = 1 AND s.archived_at IS NULL
         ORDER BY r.created_at DESC, r.id DESC",
    )?;
    let skills = stmt
        .query_map([], |row| {
            Ok(AgentSkill {
                id: row.get(0)?,
                name: row.get(1)?,
                description: row.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(skills)
}

/// Whether the library holds any skill, on or off, archived or not.
pub(crate) fn library_has_skills(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row("SELECT EXISTS(SELECT 1 FROM skills)", [], |row| row.get(0))?)
}

/// Record that a reply used these skill revisions. Recording the same pair again changes nothing.
pub(crate) fn tag_message(
    conn: &Connection,
    message_id: i64,
    skills: &[LoadedSkill],
) -> Result<()> {
    let mut insert = conn.prepare_cached(
        "INSERT OR IGNORE INTO message_skills(message_id, skill_revision_id) VALUES (?1, ?2)",
    )?;
    for skill in skills {
        insert.execute(params![message_id, skill.revision_id])?;
    }
    Ok(())
}

fn skill_text_in(conn: &Connection, skill_id: i64) -> Result<SkillText> {
    conn.query_row(
        "SELECT r.id, r.revision, r.name, r.instructions
         FROM skills s JOIN skill_revisions r ON r.id = s.current_revision_id
         WHERE s.id = ?1 AND s.enabled = 1 AND s.archived_at IS NULL",
        [skill_id],
        |row| {
            Ok(SkillText {
                loaded: LoadedSkill {
                    skill_id,
                    revision_id: row.get(0)?,
                },
                revision: row.get(1)?,
                name: row.get(2)?,
                instructions: row.get(3)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| {
        anyhow::anyhow!(
            "Skill #{skill_id} is not available. Choose one from the latest Skills list in hub_read."
        )
    })
}

impl Hub {
    /// The full instructions of a skill that is on, for the agent that holds `key`.
    ///
    /// The current revision is recorded on the agent's active turn, so the final reply of the turn
    /// carries it. Fails when the skill is unknown, off or archived.
    pub(crate) fn load_skill(&self, key: &str, skill_id: i64) -> Result<String> {
        let member = self.member(key)?;
        let skill = skill_text_in(&self.conn(), skill_id)?;
        self.record_loaded_skill(member.id, skill.loaded);
        tracing::debug!(target: LOG_TARGET, member = member.id, skill = skill_id, revision = skill.revision, "Skill loaded");
        Ok(skill.render())
    }

    /// Save a skill an agent proposes, for the agent that holds `key`.
    ///
    /// The skill is revision 1, off, and carries the member's label in `proposed_by`. Only the user
    /// can turn it on. Unlike a skill the user creates, "When to use" is required. Fails for an
    /// observer and for an invalid draft, and then writes nothing.
    pub(crate) fn propose_skill(&self, key: &str, draft: &super::SkillDraft) -> Result<String> {
        let member = self.member(key)?;
        if member.observer {
            anyhow::bail!("Observers cannot propose skills");
        }
        let fields = FieldErrors::of(draft, true);
        if !fields.is_empty() {
            let messages: Vec<String> = [fields.name, fields.description, fields.instructions]
                .into_iter()
                .flatten()
                .collect();
            anyhow::bail!("{}", messages.join("; "));
        }
        let skill = self.insert_skill(draft, Some(&member.label))?;
        let (id, name) = (skill.summary.id, skill.summary.name);
        tracing::debug!(target: LOG_TARGET, member = member.id, skill = id, "Skill proposed");
        Ok(format!(
            "Skill #{id} \"{name}\" saved as a proposal. It stays off until the user turns it on in Skills. Tell the user in your reply."
        ))
    }
}
