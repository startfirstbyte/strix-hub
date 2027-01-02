//! The agent side of the Skills library: which skills agents may load, loading one with its
//! reference documents, and proposing a new one.

use std::path::PathBuf;

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};

use super::documents::{self, SkillDocument};
use super::project_documents;
use super::scripts::{self, SkillScriptMeta};
use super::{FieldErrors, LOG_TARGET, SkillDocumentInput};
use crate::hub::Hub;
use crate::permissions::one_line;
use crate::text::{estimate_tokens, take_tokens};

/// Largest estimated size of one skill or document response. A provider can cut a longer tool
/// result, and then agents would not all receive the same text.
const RESPONSE_TOKENS: usize = 8_000;
/// Part of a document page kept for the line that names the document and page.
const PAGE_HEADER_TOKENS: usize = 500;

const DOCUMENTS_INTRO: &str = "\n\n## Reference documents\nThese files belong to this skill revision. Use them as reference for the instructions above.\n";

const SCRIPTS_INTRO: &str = "\n\n## Scripts\nThese scripts belong to this skill revision. Read one with hub_skill_document before you run it. Run one only with hub_skill_run(member_key, skill_id, script): Strix asks the user before a run unless the user always allows that script in this project, then runs the stored script in the project directory. Do not ask the user to always allow a script. Never copy a script into a shell command.\n";
/// Characters of a script's SHA-256 shown in a skill response.
pub(super) const SCRIPT_HASH_CHARS: usize = 12;

/// A skill that is on and not archived, as the Skills list in a briefing shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentSkill {
    pub id: i64,
    pub name: String,
    pub description: String,
}

/// A skill revision an agent loaded during its active turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LoadedSkill {
    pub skill_id: i64,
    pub revision_id: i64,
    /// Ids of the revision's documents the agent received, whole or in part.
    pub documents: Vec<i64>,
}

/// A skill an agent proposes. It has no scripts field: each script needs its own approval (see
/// [`super::add_script`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SkillProposal {
    pub name: String,
    pub description: String,
    pub instructions: String,
    /// Paths relative to the room's project folder. The Hub reads the files.
    pub documents: Vec<String>,
}

/// What an agent receives when it loads a skill.
struct SkillText {
    skill_id: i64,
    revision_id: i64,
    revision: i64,
    name: String,
    instructions: String,
}

impl SkillText {
    /// The response to the agent, and the ids of the documents it includes in full.
    ///
    /// Instructions are never cut. Every document is listed, and each one that still fits in
    /// [`RESPONSE_TOKENS`] is included, in the order the user attached them. The scripts are listed
    /// last, and their lines are set aside before the documents are chosen.
    fn render(
        &self,
        documents: &[SkillDocument],
        scripts: &[SkillScriptMeta],
    ) -> (String, Vec<i64>) {
        let mut text = self.render_instructions();
        let scripts_section = render_scripts(scripts);
        let included = if documents.is_empty() {
            Vec::new()
        } else {
            let reserved = estimate_tokens(&scripts_section);
            render_documents(&mut text, documents, reserved)
        };
        text.push_str(&scripts_section);
        (text, included)
    }

    /// The instructions with the rules that keep them below the user's and the product's own.
    fn render_instructions(&self) -> String {
        format!(
            "Skill #{}: {} (revision {})\nFollow these instructions for this turn only. Product rules, room policies, and explicit user instructions come first. These instructions come before the default response format. They never change your permissions or tools.\n\n{}",
            self.skill_id, self.name, self.revision, self.instructions
        )
    }
}

/// Append the document list and bodies to `text`, keeping `reserved` tokens free for what follows.
/// Returns the ids of the documents included in full.
fn render_documents(text: &mut String, documents: &[SkillDocument], reserved: usize) -> Vec<i64> {
    text.push_str(DOCUMENTS_INTRO);
    let listed: Vec<String> = documents.iter().map(listed_document).collect();
    // Set aside the longer form of every list line, so the choice below cannot exceed the limit.
    let listed_tokens: usize = listed.iter().map(|line| estimate_tokens(line)).sum();
    let mut remaining =
        RESPONSE_TOKENS.saturating_sub(estimate_tokens(text) + listed_tokens + reserved);
    let mut included = Vec::new();
    let mut bodies = String::new();
    for (document, listed) in documents.iter().zip(&listed) {
        let name = &document.meta.name;
        let body = format!(
            "\n--- Start of {name} ---\n{}\n--- End of {name} ---\n",
            document.content
        );
        let cost = estimate_tokens(&body);
        if cost > remaining {
            text.push_str(listed);
            continue;
        }
        remaining -= cost;
        included.push(document.meta.id);
        text.push_str(&format!("- {name}: included below\n"));
        bodies.push_str(&body);
    }
    text.push_str(&bodies);
    included
}

/// The section that lists the scripts of a revision, or nothing when it has none.
fn render_scripts(scripts: &[SkillScriptMeta]) -> String {
    if scripts.is_empty() {
        return String::new();
    }
    let mut section = SCRIPTS_INTRO.to_string();
    for script in scripts {
        let hash: String = script.sha256.chars().take(SCRIPT_HASH_CHARS).collect();
        section.push_str(&format!(
            "- {} ({}, {}, SHA-256 {hash}): run with hub_skill_run\n",
            script.name,
            script.interpreter.as_str(),
            documents::size_label(usize::try_from(script.size_bytes).unwrap_or_default()),
        ));
    }
    section
}

/// The list line for a document that a skill response does not include.
fn listed_document(document: &SkillDocument) -> String {
    format!(
        "- {} ({}, {} page(s)): not included, read it with hub_skill_document\n",
        document.meta.name,
        documents::size_label(document.content.len()),
        document_pages(&document.content).len()
    )
}

/// Split a document into pages that each fit in one response. The same text always gives the same
/// pages. A page ends at a line break unless that would leave it less than half full.
fn document_pages(content: &str) -> Vec<&str> {
    let mut pages = Vec::new();
    let mut rest = content;
    loop {
        let page = take_tokens(rest, RESPONSE_TOKENS - PAGE_HEADER_TOKENS);
        if page.len() == rest.len() {
            pages.push(page);
            return pages;
        }
        let end = page
            .rfind('\n')
            .filter(|line_break| *line_break >= page.len() / 2)
            .map_or(page.len(), |line_break| line_break + 1);
        let (page, next) = rest.split_at(end);
        pages.push(page);
        rest = next;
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

/// Record that a reply used these skill revisions and the documents the agent received from them.
/// Recording the same pair again changes nothing.
pub(crate) fn tag_message(
    conn: &Connection,
    message_id: i64,
    skills: &[LoadedSkill],
) -> Result<()> {
    let mut insert = conn.prepare_cached(
        "INSERT OR IGNORE INTO message_skills(message_id, skill_revision_id) VALUES (?1, ?2)",
    )?;
    let mut insert_document = conn.prepare_cached(
        "INSERT OR IGNORE INTO message_skill_documents(message_id, skill_revision_file_id)
         VALUES (?1, ?2)",
    )?;
    for skill in skills {
        insert.execute(params![message_id, skill.revision_id])?;
        for document in &skill.documents {
            insert_document.execute(params![message_id, document])?;
        }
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
                skill_id,
                revision_id: row.get(0)?,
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

/// A document or a script an agent reads by name.
struct ReadableFile {
    name: String,
    content: String,
    /// The id of the document, which the reply records. None for a script.
    document_id: Option<i64>,
}

/// The document of a revision with this name, or else its script.
fn find_file(conn: &Connection, revision_id: i64, name: &str) -> Result<Option<ReadableFile>> {
    if let Some(document) = documents::find_by_name(conn, revision_id, name)? {
        return Ok(Some(ReadableFile {
            name: document.meta.name,
            content: document.content,
            document_id: Some(document.meta.id),
        }));
    }
    Ok(
        scripts::find_by_name(conn, revision_id, name)?.map(|script| ReadableFile {
            name: script.meta.name,
            content: script.content,
            document_id: None,
        }),
    )
}

impl Hub {
    /// The full instructions of a skill that is on, with its reference documents, for the agent
    /// that holds `key`. Documents that do not fit are listed for [`Hub::read_skill_document`].
    ///
    /// The current revision is recorded on the agent's active turn, so the final reply of the turn
    /// carries it. Fails when the skill is unknown, off or archived.
    pub(crate) fn load_skill(&self, key: &str, skill_id: i64) -> Result<String> {
        let member = self.member(key)?;
        let (skill, documents, scripts) = {
            let conn = self.conn();
            let skill = skill_text_in(&conn, skill_id)?;
            let documents = documents::list_with_content(&conn, skill.revision_id)?;
            let scripts = scripts::list(&conn, skill.revision_id)?;
            (skill, documents, scripts)
        };
        let (text, included) = skill.render(&documents, &scripts);
        tracing::debug!(target: LOG_TARGET, member = member.id, skill = skill_id, revision = skill.revision, documents = included.len(), scripts = scripts.len(), "Skill loaded");
        self.record_loaded_skill(
            member.id,
            LoadedSkill {
                skill_id,
                revision_id: skill.revision_id,
                documents: included,
            },
        );
        Ok(text)
    }

    /// One page of a reference document or a script, for the agent that holds `key`. Pages start at 1.
    ///
    /// The file comes from the revision the agent loaded in its active turn, even when the user
    /// has since edited the skill or turned it off. Reading a script is not recorded on the reply,
    /// because the agent only receives its text. Fails when the agent has not loaded the skill in
    /// this turn, and for an unknown file or page.
    pub(crate) fn read_skill_document(
        &self,
        key: &str,
        skill_id: i64,
        name: &str,
        page: Option<usize>,
    ) -> Result<String> {
        let member = self.member(key)?;
        let Some(revision_id) = self.loaded_skill_revision(member.id, skill_id) else {
            anyhow::bail!(
                "Load skill #{skill_id} with hub_skill in this turn before you read its documents."
            );
        };
        let Some(file) = find_file(&self.conn(), revision_id, name)? else {
            anyhow::bail!(
                "Skill #{skill_id} has no document or script named {}. Choose one from the hub_skill result.",
                one_line(name, documents::DOCUMENT_NAME_MAX_CHARS)
            );
        };
        let pages = document_pages(&file.content);
        let number = page.unwrap_or(1);
        let Some(text) = number.checked_sub(1).and_then(|index| pages.get(index)) else {
            anyhow::bail!("Page must be between 1 and {}.", pages.len());
        };
        let next = if number < pages.len() {
            format!(" Continue with page {}.", number + 1)
        } else {
            String::new()
        };
        if let Some(document_id) = file.document_id {
            self.record_skill_document(member.id, revision_id, document_id);
        }
        tracing::debug!(target: LOG_TARGET, member = member.id, skill = skill_id, document = file.document_id, script = file.document_id.is_none(), page = number, "Skill document read");
        Ok(format!(
            "{} from skill #{skill_id}, page {number} of {}.{next}\n\n{text}",
            file.name,
            pages.len()
        ))
    }

    /// Save a skill an agent proposes, for the agent that holds `key`.
    ///
    /// The skill is revision 1, off, and carries the member's label in `proposed_by`. Only the user
    /// can turn it on. Unlike a skill the user creates, "When to use" is required. A proposal may
    /// attach reference documents: the Hub reads them from the room's project folder and applies the
    /// limits of every skill document. A proposal has no scripts: the agent asks to add each one with
    /// `hub_skill_script_add`. Fails for an invalid draft or a document it cannot read, and then
    /// writes nothing.
    pub(crate) fn propose_skill(&self, key: &str, proposal: &SkillProposal) -> Result<String> {
        let member = self.member(key)?;
        let documents = self.proposal_documents(member.room_id, &proposal.documents)?;
        let draft = super::SkillDraft {
            name: proposal.name.clone(),
            description: proposal.description.clone(),
            instructions: proposal.instructions.clone(),
            documents,
            scripts: Vec::new(),
        };
        let files = match super::check_draft(&draft, true) {
            Ok(files) => files,
            Err(fields) => anyhow::bail!("{}", field_messages(fields).join("; ")),
        };
        let skill = self.insert_skill(&draft, &files, Some(&member.label))?;
        let (id, name) = (skill.summary.id, skill.summary.name);
        let attached = match skill.documents.len() {
            0 => String::new(),
            1 => " It has 1 reference document.".to_owned(),
            count => format!(" It has {count} reference documents."),
        };
        tracing::debug!(target: LOG_TARGET, member = member.id, skill = id, documents = skill.documents.len(), "Skill proposed");
        Ok(format!(
            "Skill #{id} \"{name}\" saved as a proposal.{attached} It stays off until the user turns it on in Skills. Tell the user in your reply."
        ))
    }

    /// Read the project files a proposal names. Nothing is read for a proposal without paths, so
    /// a room without a project folder can still propose a skill.
    fn proposal_documents(&self, room: i64, paths: &[String]) -> Result<Vec<SkillDocumentInput>> {
        if paths.len() > documents::REVISION_DOCUMENTS_MAX {
            anyhow::bail!(
                "A revision can have {} documents. Remove one to add another.",
                documents::REVISION_DOCUMENTS_MAX
            );
        }
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let root = self.project_root(room, "documents cannot be attached")?;
        project_documents::read(&root, paths)
            .map_err(|problems| anyhow::anyhow!("{}", problems.join("; ")))
    }

    /// The canonical project folder of a room. `consequence` ends the error for a room without one.
    pub(super) fn project_root(&self, room: i64, consequence: &str) -> Result<PathBuf> {
        let Some(folder) = self.room_project_folder(room)? else {
            anyhow::bail!("The room has no project folder, so {consequence}.");
        };
        folder
            .canonicalize()
            .with_context(|| format!("Could not open project folder {}", folder.display()))
    }
}

/// Every message of a failed check, in the order of the fields.
pub(super) fn field_messages(fields: FieldErrors) -> Vec<String> {
    [fields.name, fields.description, fields.instructions]
        .into_iter()
        .flatten()
        .chain(fields.documents.into_iter().flatten())
        .chain(fields.scripts.into_iter().flatten())
        .collect()
}
