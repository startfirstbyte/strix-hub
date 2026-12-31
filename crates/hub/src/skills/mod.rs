//! The user's Skills library: reusable instructions kept as immutable revisions.
//!
//! A skill is a row that points at its current revision. Every save that changes the name, the
//! "When to use" description, the instructions, the reference documents (see [`documents`]) or the
//! scripts (see [`scripts`]) inserts a new revision and moves the pointer, so a revision a reply
//! recorded later still reads back exactly as it was. A skill is archived and restored, never
//! deleted. The user turns a skill on or off. Only skills that are on and not archived are offered
//! to agents, which load one with `hub_skill` (see [`agent`]). An agent can ask to add
//! a script (see [`add_script`]) or to change the name, description and instructions (see
//! [`edit`]), and the user allows or denies each request.

mod add_script;
mod agent;
mod diff;
mod documents;
mod edit;
mod project_documents;
mod run;
mod scripts;
#[cfg(test)]
mod tests;
mod trust;

pub(crate) use add_script::SKILL_SCRIPT_ADD_TOOL;
pub(crate) use agent::{
    AgentSkill, LoadedSkill, SkillProposal, agent_skills, library_has_skills, tag_message,
};
pub(crate) use documents::{SkillDocument, SkillDocumentInput, SkillDocumentMeta};
pub(crate) use edit::{SKILL_EDIT_TOOL, SkillChange};
pub(crate) use run::{SCRIPT_TIMEOUT, SKILL_SCRIPT_TOOL};
pub(crate) use scripts::{SkillScript, SkillScriptInput, SkillScriptMeta};

use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::hub::Hub;
use documents::CheckedDocument;
use scripts::CheckedScript;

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

/// What the user entered for a skill. A save replaces the whole document set with `documents` and
/// the whole script set with `scripts`.
#[derive(Debug, Deserialize)]
pub(crate) struct SkillDraft {
    pub name: String,
    pub description: String,
    pub instructions: String,
    #[serde(default)]
    pub documents: Vec<SkillDocumentInput>,
    #[serde(default)]
    pub scripts: Vec<SkillScriptInput>,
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
    /// Number of reference documents of this revision.
    pub document_count: i64,
    /// Number of scripts of this revision.
    pub script_count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct SkillDetail {
    #[serde(flatten)]
    pub summary: SkillSummary,
    pub instructions: String,
    pub documents: Vec<SkillDocumentMeta>,
    pub scripts: Vec<SkillScriptMeta>,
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
    /// One message for each problem with the documents.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub documents: Option<Vec<String>>,
    /// One message for each problem with the scripts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scripts: Option<Vec<String>>,
}

impl FieldErrors {
    /// Check the text fields of a draft. A skill that is on must keep a description, so agents can tell when it fits.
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
            documents: None,
            scripts: None,
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.description.is_none()
            && self.instructions.is_none()
            && self.documents.is_none()
            && self.scripts.is_none()
    }
}

/// A draft that saves `current` again with the documents and scripts of its revision.
fn draft_of(
    current: &SkillDetail,
    documents: Vec<SkillDocument>,
    scripts: Vec<SkillScript>,
) -> SkillDraft {
    SkillDraft {
        name: current.summary.name.clone(),
        description: current.summary.description.clone(),
        instructions: current.instructions.clone(),
        documents: documents
            .into_iter()
            .map(|d| SkillDocumentInput {
                name: d.meta.name,
                content: d.content,
            })
            .collect(),
        scripts: scripts
            .into_iter()
            .map(|s| SkillScriptInput {
                name: s.meta.name,
                content: s.content,
            })
            .collect(),
    }
}

/// Which skills a save may change.
#[derive(Debug, Clone, Copy)]
enum Editable {
    /// The user edits in the desktop app, also while a skill is off.
    OnOrOff,
    /// An approved change of an agent. The user can turn the skill off while the card waits.
    OnlyOn,
}

/// A draft whose documents and scripts passed their checks, ready to store.
#[derive(Default)]
struct CheckedFiles<'a> {
    documents: Vec<CheckedDocument<'a>>,
    scripts: Vec<CheckedScript<'a>>,
}

/// Check a whole draft and return its documents and scripts ready to store, or every field that is
/// invalid.
fn check_draft(
    draft: &SkillDraft,
    enabled: bool,
) -> std::result::Result<CheckedFiles<'_>, FieldErrors> {
    let fields = FieldErrors::of(draft, enabled);
    let documents = documents::check(&draft.documents);
    let scripts = scripts::check(&draft.scripts, &draft.documents);
    match (documents, scripts) {
        (Ok(documents), Ok(scripts)) if fields.is_empty() => {
            Ok(CheckedFiles { documents, scripts })
        }
        (Ok(_), Ok(_)) => Err(fields),
        (documents, scripts) => Err(FieldErrors {
            documents: documents.err(),
            scripts: scripts.err(),
            ..fields
        }),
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
     s.archived_at IS NOT NULL, s.enabled, r.created_at, s.proposed_by,
     (SELECT count(*) FROM skill_revision_files f WHERE f.revision_id = r.id AND f.kind = 'document'),
     (SELECT count(*) FROM skill_revision_files f WHERE f.revision_id = r.id AND f.kind = 'script')";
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

    /// A skill as it was at `revision`. Its archive state and switch are the current ones.
    ///
    /// Fails with `SkillNotFound` when the skill has no such revision.
    pub(crate) fn skill_revision(&self, id: i64, revision: i64) -> Result<SkillDetail> {
        revision_in(&self.conn(), id, revision)
    }

    /// A reference document of a skill revision with its text.
    ///
    /// Fails with `SkillNotFound` when that revision of the skill has no such document.
    pub(crate) fn skill_document(
        &self,
        id: i64,
        revision: i64,
        document_id: i64,
    ) -> Result<SkillDocument> {
        let conn = self.conn();
        let revision_id = revision_in(&conn, id, revision)?.summary.revision_id;
        documents::find(&conn, revision_id, document_id)?.ok_or_else(|| {
            SkillNotFound {
                subject: "Skill document",
                id: document_id,
            }
            .into()
        })
    }

    /// A script of a skill revision with its text.
    ///
    /// Fails with `SkillNotFound` when that revision of the skill has no such script.
    pub(crate) fn skill_script(
        &self,
        id: i64,
        revision: i64,
        script_id: i64,
    ) -> Result<SkillScript> {
        let conn = self.conn();
        let revision_id = revision_in(&conn, id, revision)?.summary.revision_id;
        scripts::find(&conn, revision_id, script_id)?.ok_or_else(|| {
            SkillNotFound {
                subject: "Skill script",
                id: script_id,
            }
            .into()
        })
    }

    /// Save a new skill as revision 1, or report which fields are invalid.
    pub(crate) fn create_skill(&self, draft: &SkillDraft) -> Result<SaveOutcome> {
        // A new skill starts off, so it may be saved without a description.
        let files = match check_draft(draft, false) {
            Ok(files) => files,
            Err(fields) => return Ok(SaveOutcome::Invalid { fields }),
        };
        let skill = self.insert_skill(draft, &files, None)?;
        tracing::debug!(target: LOG_TARGET, skill = skill.summary.id, revision = 1, documents = files.documents.len(), scripts = files.scripts.len(), "Skill created");
        Ok(SaveOutcome::Saved { skill })
    }

    /// Insert a skill and its revision 1 in one transaction. The caller has validated the draft.
    fn insert_skill(
        &self,
        draft: &SkillDraft,
        files: &CheckedFiles<'_>,
        proposed_by: Option<&str>,
    ) -> Result<SkillDetail> {
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        tx.execute("INSERT INTO skills(proposed_by) VALUES (?1)", [proposed_by])?;
        let id = tx.last_insert_rowid();
        insert_revision(&tx, id, 1, draft, files)?;
        let skill = detail_in(&tx, id)?;
        tx.commit()?;
        Ok(skill)
    }

    /// Save an edit as the next revision. An edit that changes nothing writes nothing.
    ///
    /// Fails with `SkillNotFound` for an unknown id, and when the skill is archived.
    pub(crate) fn edit_skill(&self, id: i64, edit: &SkillEdit) -> Result<SaveOutcome> {
        self.save_edit(id, edit, Editable::OnOrOff)
    }

    /// [`Hub::edit_skill`] for a skill in `editable`. The checks and the save share one
    /// transaction.
    fn save_edit(&self, id: i64, edit: &SkillEdit, editable: Editable) -> Result<SaveOutcome> {
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        let current = detail_in(&tx, id)?;
        if current.summary.archived {
            bail!(RESTORE_TO_EDIT);
        }
        if matches!(editable, Editable::OnlyOn) && !current.summary.enabled {
            bail!("Skill #{id} is off, so an agent cannot change it. Nothing was saved.");
        }
        let files = match check_draft(&edit.draft, current.summary.enabled) {
            Ok(files) => files,
            Err(fields) => return Ok(SaveOutcome::Invalid { fields }),
        };
        if edit.base_revision_id != current.summary.revision_id {
            return Ok(SaveOutcome::Conflict { skill: current });
        }
        let unchanged = edit.draft.name.trim() == current.summary.name
            && edit.draft.description.trim() == current.summary.description
            && edit.draft.instructions == current.instructions
            && documents::same_documents(&files.documents, &current.documents)
            && scripts::same_scripts(&files.scripts, &current.scripts);
        if unchanged {
            return Ok(SaveOutcome::Saved { skill: current });
        }
        let revision = current.summary.revision + 1;
        insert_revision(&tx, id, revision, &edit.draft, &files)?;
        let pruned = trust::prune(&tx, id)?;
        let skill = detail_in(&tx, id)?;
        tx.commit()?;
        tracing::debug!(target: LOG_TARGET, skill = id, revision, documents = files.documents.len(), scripts = files.scripts.len(), "Skill edited");
        if pruned > 0 {
            tracing::info!(target: LOG_TARGET, skill = id, revision, trusts = pruned, "Skill script trusts removed");
        }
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
        document_count: row.get(9)?,
        script_count: row.get(10)?,
    })
}

/// The current revision of a skill.
fn detail_in(conn: &Connection, id: i64) -> Result<SkillDetail> {
    let missing = SkillNotFound {
        subject: "Skill",
        id,
    };
    detail_from(conn, &format!("{CURRENT_REVISION} WHERE s.id = ?1"), [id])?
        .ok_or_else(|| missing.into())
}

/// One numbered revision of a skill.
fn revision_in(conn: &Connection, id: i64, revision: i64) -> Result<SkillDetail> {
    let missing = SkillNotFound {
        subject: "Skill revision",
        id: revision,
    };
    detail_from(
        conn,
        "skills s JOIN skill_revisions r ON r.skill_id = s.id WHERE s.id = ?1 AND r.revision = ?2",
        [id, revision],
    )?
    .ok_or_else(|| missing.into())
}

/// The skill revision that `source`, the rest of a query after `FROM`, selects.
fn detail_from(
    conn: &Connection,
    source: &str,
    params: impl rusqlite::Params,
) -> Result<Option<SkillDetail>> {
    let detail = conn
        .query_row(
            &format!("SELECT {SUMMARY_COLUMNS}, r.instructions, s.created_at FROM {source}"),
            params,
            |r| {
                Ok(SkillDetail {
                    summary: summary_of(r)?,
                    instructions: r.get(11)?,
                    documents: Vec::new(),
                    scripts: Vec::new(),
                    created_at: r.get(12)?,
                })
            },
        )
        .optional()?;
    let Some(mut detail) = detail else {
        return Ok(None);
    };
    detail.documents = documents::list(conn, detail.summary.revision_id)?;
    detail.scripts = scripts::list(conn, detail.summary.revision_id)?;
    Ok(Some(detail))
}

/// Write the next revision of a skill and make it the current one. The caller has validated the
/// draft and holds the transaction.
fn insert_revision(
    conn: &Connection,
    skill: i64,
    revision: i64,
    draft: &SkillDraft,
    files: &CheckedFiles<'_>,
) -> Result<()> {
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
    let revision_id = conn.last_insert_rowid();
    documents::insert(conn, revision_id, &files.documents)?;
    scripts::insert(conn, revision_id, &files.scripts)?;
    conn.execute(
        "UPDATE skills SET current_revision_id = ?2 WHERE id = ?1",
        params![skill, revision_id],
    )?;
    Ok(())
}
