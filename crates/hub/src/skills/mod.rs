//! The user's Skills library: reusable instructions kept as immutable revisions.
//!
//! A skill is a row that points at its current revision. Every save that changes the name, the
//! "When to use" description or the instructions inserts a new revision and moves the pointer, so
//! a revision a reply recorded later still reads back exactly as it was. A skill is archived and
//! restored, never deleted. The user turns a skill on or off. Only skills that are on and not
//! archived are offered to agents, which load one with `hub_skill` (see [`agent`]).

mod agent;
#[cfg(test)]
mod tests;

pub(crate) use agent::{AgentSkill, LoadedSkill, agent_skills, library_has_skills, tag_message};

use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::hub::Hub;

const LOG_TARGET: &str = module_path!();

/// Longest skill name, counted in Unicode scalar values after trimming.
pub(crate) const SKILL_NAME_MAX_CHARS: usize = 80;
/// Longest "When to use" description, counted in Unicode scalar values after trimming.
pub(crate) const SKILL_DESCRIPTION_MAX_CHARS: usize = 300;
/// Largest skill instructions text, in UTF-8 bytes.
pub(crate) const SKILL_INSTRUCTIONS_MAX_BYTES: usize = 32 * 1024;

const NAME_REQUIRED: &str = "Enter a name";
const NAME_TOO_LONG: &str = "Name must be 80 characters or fewer";
const DESCRIPTION_TOO_LONG: &str = "When to use must be 300 characters or fewer";
const DESCRIPTION_REQUIRED_WHILE_ON: &str = "Describe when to use this skill, or turn it off first";
const INSTRUCTIONS_REQUIRED: &str = "Enter instructions";
const INSTRUCTIONS_TOO_LARGE: &str = "Instructions must be 32 KB or smaller";
const RESTORE_TO_EDIT: &str = "Restore the skill to edit it";
const RESTORE_TO_SWITCH: &str = "Restore the skill to turn it on or off";
const DESCRIPTION_REQUIRED_TO_ENABLE: &str = "Add when to use this skill before turning it on";

/// A skill or skill revision that does not exist. The management API answers it with HTTP 404.
#[derive(Debug)]
pub(crate) struct SkillNotFound {
    subject: &'static str,
    id: i64,
}

impl std::fmt::Display for SkillNotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} #{} does not exist", self.subject, self.id)
    }
}

impl std::error::Error for SkillNotFound {}

/// The name, "When to use" description and instructions the user typed for a skill.
#[derive(Debug, Deserialize)]
pub(crate) struct SkillDraft {
    pub name: String,
    pub description: String,
    pub instructions: String,
}

/// An edit of a skill, made on top of the revision the user saw.
#[derive(Debug, Deserialize)]
pub(crate) struct SkillEdit {
    #[serde(flatten)]
    pub draft: SkillDraft,
    pub base_revision_id: i64,
}

/// What the skills list shows for one skill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct SkillSummary {
    pub id: i64,
    pub name: String,
    /// When to use the skill. Empty until the user writes one.
    pub description: String,
    /// Number of the current revision, starting at 1.
    pub revision: i64,
    pub revision_id: i64,
    pub archived: bool,
    /// The user turned the skill on. An archived skill is never offered to agents, whatever this is.
    pub enabled: bool,
    /// When the current revision was saved, in Unix seconds.
    pub updated_at: i64,
    /// Label of the agent that proposed the skill. None when the user made it.
    pub proposed_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct SkillDetail {
    #[serde(flatten)]
    pub summary: SkillSummary,
    pub instructions: String,
    /// When the skill was first created, in Unix seconds.
    pub created_at: i64,
}

/// A message for each field that failed validation.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct FieldErrors {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
}

impl FieldErrors {
    /// Check a draft. A skill that is on must keep a description, so agents can tell when it fits.
    pub(super) fn of(draft: &SkillDraft, enabled: bool) -> Self {
        let name = draft.name.trim();
        let name = if name.is_empty() {
            Some(NAME_REQUIRED)
        } else if name.chars().count() > SKILL_NAME_MAX_CHARS {
            Some(NAME_TOO_LONG)
        } else {
            None
        };
        let description = draft.description.trim();
        let description = if description.chars().count() > SKILL_DESCRIPTION_MAX_CHARS {
            Some(DESCRIPTION_TOO_LONG)
        } else if enabled && description.is_empty() {
            Some(DESCRIPTION_REQUIRED_WHILE_ON)
        } else {
            None
        };
        let instructions = if draft.instructions.trim().is_empty() {
            Some(INSTRUCTIONS_REQUIRED)
        } else if draft.instructions.len() > SKILL_INSTRUCTIONS_MAX_BYTES {
            Some(INSTRUCTIONS_TOO_LARGE)
        } else {
            None
        };
        Self {
            name: name.map(str::to_string),
            description: description.map(str::to_string),
            instructions: instructions.map(str::to_string),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.name.is_none() && self.description.is_none() && self.instructions.is_none()
    }
}

/// The result of a create or an edit. It is a normal response, not an error, because the desktop
/// app only forwards the text of an error.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum SaveOutcome {
    /// The skill is saved, or the edit changed nothing.
    Saved { skill: SkillDetail },
    /// A field failed validation. Nothing was written.
    Invalid { fields: FieldErrors },
    /// Another save came first. Carries the skill as it is now. Nothing was written.
    Conflict { skill: SkillDetail },
}

const SUMMARY_COLUMNS: &str = "s.id, r.name, r.description, r.revision, r.id,
     s.archived_at IS NOT NULL, s.enabled, r.created_at, s.proposed_by";
const CURRENT_REVISION: &str = "skills s JOIN skill_revisions r ON r.id = s.current_revision_id";

impl Hub {
    /// Active skills, or archived ones when `archived` is set, the most recently saved first.
    pub(crate) fn list_skills(&self, archived: bool) -> Result<Vec<SkillSummary>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {SUMMARY_COLUMNS} FROM {CURRENT_REVISION}
             WHERE (s.archived_at IS NOT NULL) = ?1
             ORDER BY r.created_at DESC, r.id DESC"
        ))?;
        let skills = stmt
            .query_map([archived], summary_of)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(skills)
    }

    /// The current state of a skill, archived or not.
    ///
    /// Fails with `SkillNotFound` for an unknown id.
    pub(crate) fn skill(&self, id: i64) -> Result<SkillDetail> {
        detail_in(&self.conn(), id)
    }

    /// Save a new skill as revision 1, or report which fields are invalid.
    pub(crate) fn create_skill(&self, draft: &SkillDraft) -> Result<SaveOutcome> {
        // A new skill starts off, so it may be saved without a description.
        let fields = FieldErrors::of(draft, false);
        if !fields.is_empty() {
            return Ok(SaveOutcome::Invalid { fields });
        }
        let skill = self.insert_skill(draft, None)?;
        tracing::debug!(target: LOG_TARGET, skill = skill.summary.id, revision = 1, "Skill created");
        Ok(SaveOutcome::Saved { skill })
    }

    /// Insert a skill and its revision 1 in one transaction. The caller has validated the draft.
    fn insert_skill(&self, draft: &SkillDraft, proposed_by: Option<&str>) -> Result<SkillDetail> {
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        tx.execute("INSERT INTO skills(proposed_by) VALUES (?1)", [proposed_by])?;
        let id = tx.last_insert_rowid();
        insert_revision(&tx, id, 1, draft)?;
        let skill = detail_in(&tx, id)?;
        tx.commit()?;
        Ok(skill)
    }

    /// Save an edit as the next revision. An edit that changes nothing writes nothing.
    ///
    /// Fails with `SkillNotFound` for an unknown id, and when the skill is archived.
    pub(crate) fn edit_skill(&self, id: i64, edit: &SkillEdit) -> Result<SaveOutcome> {
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        let current = detail_in(&tx, id)?;
        if current.summary.archived {
            bail!(RESTORE_TO_EDIT);
        }
        let fields = FieldErrors::of(&edit.draft, current.summary.enabled);
        if !fields.is_empty() {
            return Ok(SaveOutcome::Invalid { fields });
        }
        if edit.base_revision_id != current.summary.revision_id {
            return Ok(SaveOutcome::Conflict { skill: current });
        }
        let unchanged = edit.draft.name.trim() == current.summary.name
            && edit.draft.description.trim() == current.summary.description
            && edit.draft.instructions == current.instructions;
        if unchanged {
            return Ok(SaveOutcome::Saved { skill: current });
        }
        let revision = current.summary.revision + 1;
        insert_revision(&tx, id, revision, &edit.draft)?;
        let skill = detail_in(&tx, id)?;
        tx.commit()?;
        tracing::debug!(target: LOG_TARGET, skill = id, revision, "Skill edited");
        Ok(SaveOutcome::Saved { skill })
    }

    /// Move a skill out of the active list. Archiving an archived skill changes nothing.
    pub(crate) fn archive_skill(&self, id: i64) -> Result<SkillSummary> {
        self.set_archived(id, true)
    }

    /// Put an archived skill back in the active list, with its history.
    pub(crate) fn restore_skill(&self, id: i64) -> Result<SkillSummary> {
        self.set_archived(id, false)
    }

    /// Turn a skill on or off. Setting the state it already has changes nothing.
    ///
    /// Turning a skill on needs a "When to use" description. It never writes a revision. Fails with
    /// `SkillNotFound` for an unknown id, and when the skill is archived.
    pub(crate) fn set_skill_enabled(&self, id: i64, enabled: bool) -> Result<SkillSummary> {
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        let current = detail_in(&tx, id)?.summary;
        if current.archived {
            bail!(RESTORE_TO_SWITCH);
        }
        if current.enabled == enabled {
            return Ok(current);
        }
        if enabled && current.description.is_empty() {
            bail!(DESCRIPTION_REQUIRED_TO_ENABLE);
        }
        tx.execute(
            "UPDATE skills SET enabled = ?2 WHERE id = ?1",
            params![id, enabled],
        )?;
        let summary = detail_in(&tx, id)?.summary;
        tx.commit()?;
        tracing::debug!(target: LOG_TARGET, skill = id, enabled, "Skill switched");
        Ok(summary)
    }

    fn set_archived(&self, id: i64, archived: bool) -> Result<SkillSummary> {
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        let changed = detail_in(&tx, id)?.summary.archived != archived;
        if changed {
            let sql = if archived {
                "UPDATE skills SET archived_at = unixepoch() WHERE id = ?1"
            } else {
                "UPDATE skills SET archived_at = NULL WHERE id = ?1"
            };
            tx.execute(sql, [id])?;
        }
        let summary = detail_in(&tx, id)?.summary;
        tx.commit()?;
        if changed {
            tracing::debug!(target: LOG_TARGET, skill = id, archived, "Skill archive state changed");
        }
        Ok(summary)
    }
}

fn summary_of(row: &Row<'_>) -> rusqlite::Result<SkillSummary> {
    Ok(SkillSummary {
        id: row.get(0)?,
        name: row.get(1)?,
        description: row.get(2)?,
        revision: row.get(3)?,
        revision_id: row.get(4)?,
        archived: row.get(5)?,
        enabled: row.get(6)?,
        updated_at: row.get(7)?,
        proposed_by: row.get(8)?,
    })
}

fn detail_in(conn: &Connection, id: i64) -> Result<SkillDetail> {
    conn.query_row(
        &format!(
            "SELECT {SUMMARY_COLUMNS}, r.instructions, s.created_at FROM {CURRENT_REVISION}
             WHERE s.id = ?1"
        ),
        [id],
        |r| {
            Ok(SkillDetail {
                summary: summary_of(r)?,
                instructions: r.get(9)?,
                created_at: r.get(10)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| {
        SkillNotFound {
            subject: "Skill",
            id,
        }
        .into()
    })
}

/// Write the next revision of a skill and make it the current one. The caller has validated the
/// draft and holds the transaction.
fn insert_revision(conn: &Connection, skill: i64, revision: i64, draft: &SkillDraft) -> Result<()> {
    conn.execute(
        "INSERT INTO skill_revisions(skill_id, revision, name, description, instructions)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            skill,
            revision,
            draft.name.trim(),
            draft.description.trim(),
            draft.instructions
        ],
    )?;
    conn.execute(
        "UPDATE skills SET current_revision_id = ?2 WHERE id = ?1",
        params![skill, conn.last_insert_rowid()],
    )?;
    Ok(())
}
