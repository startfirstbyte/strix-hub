//! Adding a script to a skill when an agent asks for it.
//!
//! An agent names a file in the project with `hub_skill_script_add`. The Hub reads it once, shows
//! the whole text on an approval card, and saves exactly that text as the next revision of the
//! skill when the user allows it. The card opens in every permission mode, Full access included,
//! and cannot be answered with "always". Saving runs nothing: `hub_skill_run` still asks.

use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};

use super::agent::{SCRIPT_HASH_CHARS, field_messages};
use super::documents::{self, SkillDocument, fold_name, size_label};
use super::scripts::{self, SkillScript};
use super::{
    LOG_TARGET, RESTORE_TO_EDIT, SKILL_NAME_MAX_CHARS, SaveOutcome, SkillDetail,
    SkillDocumentInput, SkillDraft, SkillEdit, SkillScriptInput, check_draft, detail_in,
    project_documents,
};
use crate::hub::{Hub, Member, insert_event};
use crate::permissions::{DenialSource, MAX_INPUT_JSON_BYTES, is_dangerous, one_line};
use crate::text::is_hidden_character;

/// Tool name of the approval card and of blocked-action logs.
pub(crate) const SKILL_SCRIPT_ADD_TOOL: &str = "SkillScriptAdd";
const CARD_REASON: &str = "Save a script in a skill";
/// Longest project path shown on the card.
const PATH_MAX_CHARS: usize = 200;

/// A script that passed every check and waits for the user's answer.
struct ScriptAddition {
    skill_id: i64,
    /// The skill name and the script path on one line each, as the card shows them.
    skill_name: String,
    path: String,
    enabled: bool,
    base_revision: i64,
    /// Name, interpreter, size and hash of the script, on one line.
    script_line: String,
    script_name: String,
    sha256: String,
    /// The current text of the script with the same name.
    replaced: Option<String>,
    content: String,
    /// The current revision with the script in it.
    edit: SkillEdit,
}

impl ScriptAddition {
    /// The approval card: what is saved and where, then the whole script, which is what is saved.
    /// `change` is an optional section before the script.
    fn card(&self, change: &str) -> String {
        let action = if self.replaced.is_some() {
            "Replace"
        } else {
            "Add"
        };
        let state = if self.enabled { "on" } else { "off" };
        format!(
            "{action} script {} in skill #{} {}\nRevision {}, skill is {state}. Read from {} in the project.\n{}\nStrix saves the text below as a new revision and runs nothing now. Agents in any project can ask to run it later, outside the provider sandbox.\n\n{change}{}",
            self.script_name,
            self.skill_id,
            self.skill_name,
            self.base_revision,
            self.path,
            self.script_line,
            self.content
        )
    }

    /// The card to show. It includes what changes in a replaced script when the card has room.
    ///
    /// Fails when the script could not be approved, so the user never gets a card with only Deny.
    fn reviewable_card(&self) -> Result<String> {
        let plain = self.card("");
        let header = plain.strip_suffix(self.content.as_str()).unwrap_or(&plain);
        ensure!(
            !header.chars().any(is_hidden_character),
            "The skill name or the path contains a hidden character, so the card could not show it. Tell the user."
        );
        ensure!(
            !is_dangerous(SKILL_SCRIPT_ADD_TOOL, &plain),
            "Strix blocks this script because it contains a risky command. Remove the command, or tell the user."
        );
        let Some(replaced) = &self.replaced else {
            return Ok(plain);
        };
        let with_change = self.card(&changed_part(replaced, &self.content));
        // Lines the new script removes must not block it, and the whole text matters more.
        if with_change.len() > MAX_INPUT_JSON_BYTES
            || is_dangerous(SKILL_SCRIPT_ADD_TOOL, &with_change)
        {
            return Ok(self.card(
                "The change from the current script is not shown. Compare it in Skills.\n\nWhole new script:\n",
            ));
        }
        Ok(with_change)
    }
}

/// The lines between the first and the last difference of two texts, removed lines before added
/// ones, followed by the title of the whole script.
fn changed_part(old: &str, new: &str) -> String {
    let old: Vec<&str> = old.lines().collect();
    let new: Vec<&str> = new.lines().collect();
    let same_start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[same_start..], &new[same_start..]);
    let same_end = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let removed = &old[..old.len() - same_end];
    let added = &new[..new.len() - same_end];
    if removed.is_empty() && added.is_empty() {
        return "Only line endings change.\n\nWhole new script:\n".into();
    }
    let mut part = format!(
        "Changed part, from line {} (- current, + new):\n",
        same_start + 1
    );
    for (sign, lines) in [('-', removed), ('+', added)] {
        for line in lines {
            part.push_str(&format!("{sign} {line}\n"));
        }
    }
    part.push_str("\nWhole new script:\n");
    part
}

/// The draft that keeps everything in `current` and puts `script` in place of the one with the same
/// name, or last.
fn draft_with(
    current: &SkillDetail,
    documents: Vec<SkillDocument>,
    stored: Vec<SkillScript>,
    script: SkillScriptInput,
) -> SkillDraft {
    let mut scripts: Vec<SkillScriptInput> = stored
        .into_iter()
        .map(|s| SkillScriptInput {
            name: s.meta.name,
            content: s.content,
        })
        .collect();
    let wanted = fold_name(&script.name);
    match scripts.iter_mut().find(|s| fold_name(&s.name) == wanted) {
        Some(existing) => *existing = script,
        None => scripts.push(script),
    }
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
        scripts,
    }
}

impl Hub {
    /// MCP tool `hub_skill_script_add`: save a project file as a script of a skill after the user
    /// allows it. A script with the same name is replaced.
    ///
    /// Fails without saving when the turn cannot write, the file or the script is refused, the user
    /// declines, or the skill changed while the card waited.
    pub(crate) async fn add_skill_script(
        self: &Arc<Self>,
        key: &str,
        skill_id: i64,
        path: &str,
    ) -> Result<String> {
        let path = path.trim().to_owned();
        self.while_turn_lasts(key, SKILL_SCRIPT_ADD_TOOL, |member| {
            self.review_and_add_script(member, skill_id, path)
        })
        .await
    }

    async fn review_and_add_script(
        self: &Arc<Self>,
        member: Member,
        skill_id: i64,
        path: String,
    ) -> Result<String> {
        let asking = member.clone();
        let (addition, card) = self
            .run_blocking(move |h| {
                let addition = h.prepare_script_addition(&asking, skill_id, &path)?;
                let card = addition.reviewable_card().inspect_err(|_| {
                    h.log_provider_block(
                        asking.id,
                        SKILL_SCRIPT_ADD_TOOL,
                        DenialSource::NotReviewable,
                    );
                })?;
                h.ensure_no_waiting_card(asking.id, SKILL_SCRIPT_ADD_TOOL, &card)?;
                Ok((addition, card))
            })
            .await?;
        self.provider_approval_id(member.id, SKILL_SCRIPT_ADD_TOOL, &card, Some(CARD_REASON))
            .await?
            .context(
                "Adding the script was declined or the approval expired. Stop without retrying.",
            )?;
        self.run_blocking(move |h| h.save_script_addition(&member, &addition))
            .await
    }

    /// Read the file and check the skill as it would be with the script in it.
    fn prepare_script_addition(
        &self,
        member: &Member,
        skill_id: i64,
        path: &str,
    ) -> Result<ScriptAddition> {
        self.script_turn_job(member, SKILL_SCRIPT_ADD_TOOL)?;
        let root = self.project_root(member.room_id, "a script cannot be added")?;
        let script = project_documents::read_script(&root, path)
            .map_err(|problem| anyhow::anyhow!("{problem}"))?;
        let wanted = fold_name(&script.name);
        let content = script.content.clone();
        let (current, documents, stored) = {
            let conn = self.conn();
            let current = detail_in(&conn, skill_id)?;
            ensure!(!current.summary.archived, RESTORE_TO_EDIT);
            let revision_id = current.summary.revision_id;
            let documents = documents::list_with_content(&conn, revision_id)?;
            let stored = scripts::list_with_content(&conn, revision_id)?;
            (current, documents, stored)
        };
        let replaced = stored
            .iter()
            .find(|s| fold_name(&s.meta.name) == wanted)
            .map(|s| s.content.clone());
        ensure!(
            replaced.as_ref() != Some(&content),
            "Skill #{skill_id} already has this exact script. Nothing to add."
        );
        let draft = draft_with(&current, documents, stored, script);
        let checked = match check_draft(&draft, current.summary.enabled) {
            Ok(files) => files.scripts.into_iter(),
            Err(fields) => bail!("{}", field_messages(fields).join("; ")),
        }
        .find(|s| fold_name(&s.name) == wanted)
        .context("The script was not checked")?;
        let (script_name, interpreter, sha256) =
            (checked.name, checked.interpreter, checked.sha256);
        Ok(ScriptAddition {
            skill_id,
            skill_name: one_line(&current.summary.name, SKILL_NAME_MAX_CHARS),
            path: one_line(path, PATH_MAX_CHARS),
            enabled: current.summary.enabled,
            base_revision: current.summary.revision,
            script_line: format!(
                "Script {script_name} ({}), {}, SHA-256 {sha256}",
                interpreter.as_str(),
                size_label(content.len())
            ),
            script_name,
            sha256,
            replaced,
            content,
            edit: SkillEdit {
                base_revision_id: current.summary.revision_id,
                draft,
            },
        })
    }

    /// Save the approved text. The file is not read again, so a change made while the card waited
    /// has no effect. The room also learns when the allowed script is not saved.
    fn save_script_addition(&self, member: &Member, addition: &ScriptAddition) -> Result<String> {
        let skill = self
            .write_script_revision(member, addition)
            .inspect_err(|_| self.post_unsaved_script(member, addition))?;
        let revision = skill.summary.revision;
        let verb = if addition.replaced.is_some() {
            "replaced"
        } else {
            "added"
        };
        let hash: String = addition.sha256.chars().take(SCRIPT_HASH_CHARS).collect();
        tracing::info!(target: LOG_TARGET, room = member.room_id, member = member.id, skill = addition.skill_id, revision, replaced = addition.replaced.is_some(), "Skill script saved for an agent");
        insert_event(
            &self.conn(),
            member.room_id,
            &format!(
                "{} {verb} script {} in skill #{} {} (revision {revision}, SHA-256 {hash}).",
                member.label, addition.script_name, addition.skill_id, addition.skill_name
            ),
        )?;
        let next = if skill.summary.enabled {
            "Load the skill again with hub_skill before you run it. Strix still asks the user before a run."
        } else {
            "The skill is off, so agents can run the script only after the user turns the skill on."
        };
        Ok(format!(
            "The user allowed it. Script {} is saved in skill #{} as revision {revision}. {next}",
            addition.script_name, addition.skill_id
        ))
    }

    /// Save the revision with the approved script in it. An error means nothing was written.
    fn write_script_revision(
        &self,
        member: &Member,
        addition: &ScriptAddition,
    ) -> Result<SkillDetail> {
        // Access can change while the card waits.
        self.script_turn_job(member, SKILL_SCRIPT_ADD_TOOL)?;
        match self.edit_skill(addition.skill_id, &addition.edit)? {
            SaveOutcome::Saved { skill } => Ok(skill),
            SaveOutcome::Invalid { fields } => bail!("{}", field_messages(fields).join("; ")),
            SaveOutcome::Conflict { .. } => bail!(
                "Skill #{} changed while the card waited, so the script was not saved. Call hub_skill_script_add again if it is still needed.",
                addition.skill_id
            ),
        }
    }

    /// Tell the room that a script the user allowed was not saved. The caller returns the reason to
    /// the agent, so a failure to post is only logged.
    fn post_unsaved_script(&self, member: &Member, addition: &ScriptAddition) {
        let event = format!(
            "{} could not save script {} in skill #{} {}, although it was allowed. Nothing was saved.",
            member.label, addition.script_name, addition.skill_id, addition.skill_name
        );
        if let Err(error) = insert_event(&self.conn(), member.room_id, &event) {
            tracing::warn!(target: LOG_TARGET, room = member.room_id, member = member.id, skill = addition.skill_id, "Could not post the unsaved skill script: {error}");
        }
    }
}

#[cfg(test)]
mod tests;
