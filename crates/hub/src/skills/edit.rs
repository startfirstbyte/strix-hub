//! Changing a skill when an agent asks for it.
//!
//! An agent loads a skill with `hub_skill` and sends a new name, "When to use" description or
//! instructions with `hub_skill_edit`. The Hub shows the changes on an approval card and saves them
//! as the next revision of the skill when the user allows it, with the same documents and scripts.
//! No project file changes, so the card opens in read turns too. It also opens in every permission
//! mode, Full access included, and cannot be answered with "always".

use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};

use super::agent::field_messages;
use super::diff::changed_lines;
use super::{
    Editable, LOG_TARGET, SKILL_NAME_MAX_CHARS, SaveOutcome, SkillDetail, SkillDraft, SkillEdit,
    check_draft, detail_in, documents, draft_of, scripts,
};
use crate::hub::{Hub, Member, insert_event};
use crate::permissions::{DenialSource, MAX_INPUT_JSON_BYTES, one_line};
use crate::text::is_hidden_character;

/// Tool name of the approval card and of blocked-action logs.
pub(crate) const SKILL_EDIT_TOOL: &str = "SkillEdit";
const CARD_REASON: &str = "Save changes to a skill";
/// Shown in place of a carriage return, which a card would not show by itself.
const CARRIAGE_RETURN_MARK: &str = "\u{240D}";

/// The fields an agent wants to change. An omitted field stays as it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SkillChange {
    pub name: Option<String>,
    pub description: Option<String>,
    pub instructions: Option<String>,
}

impl SkillChange {
    /// Put the given fields in `draft`. Name and description are trimmed, as a save stores them.
    fn apply(self, draft: &mut SkillDraft) {
        if let Some(name) = self.name {
            draft.name = name.trim().to_owned();
        }
        if let Some(description) = self.description {
            draft.description = description.trim().to_owned();
        }
        if let Some(instructions) = self.instructions {
            draft.instructions = instructions;
        }
    }
}

/// A change that passed every check of its fields and waits for the user's answer.
struct ProposedEdit {
    skill_id: i64,
    /// The current name on one line, as the card and the room events show it.
    skill_name: String,
    revision: i64,
    /// The fields that change, such as "name and instructions".
    fields: String,
    /// The part of the card that shows the old and new values.
    changes: String,
    /// The loaded revision with the change in it.
    edit: SkillEdit,
}

impl ProposedEdit {
    /// The card to show. The room and other agents see its first line only.
    ///
    /// Fails when the card could not show the whole change, so the user never approves text they
    /// cannot read.
    fn reviewable_card(&self) -> Result<String> {
        let mut card = format!(
            "Change the {} of skill #{} {}\nRevision {}, skill is on. Documents and scripts stay as they are.\n{}",
            self.fields, self.skill_id, self.skill_name, self.revision, self.changes
        );
        ensure!(
            !card.chars().any(is_hidden_character),
            "The skill name or a changed line contains a hidden character, so the card could not show the change. Remove it from the new text, or tell the user to edit the skill in Skills."
        );
        if card.contains('\r') {
            card = card.replace('\r', CARRIAGE_RETURN_MARK);
            card.push_str(&format!(
                "\n{CARRIAGE_RETURN_MARK} marks a carriage return.\n"
            ));
        }
        ensure!(
            card.len() <= MAX_INPUT_JSON_BYTES,
            "The change is too long to show on an approval card. Make smaller edits."
        );
        Ok(card)
    }
}

/// The old and the new value of a short field, line by line.
fn replaced_value(label: &str, old: &str, new: &str) -> String {
    let mut section = format!("\n{label}:\n");
    for (sign, value) in [('-', old), ('+', new)] {
        for line in value.split('\n') {
            section.push_str(&format!("{sign} {line}\n"));
        }
    }
    section
}

/// The kind of line breaks a text uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LineBreaks {
    Absent,
    Lf,
    CrLf,
    Mixed,
}

impl LineBreaks {
    fn of(text: &str) -> Self {
        let all = text.matches('\n').count();
        let crlf = text.matches("\r\n").count();
        match (crlf, all - crlf) {
            (0, 0) => Self::Absent,
            (0, _) => Self::Lf,
            (_, 0) => Self::CrLf,
            // rules-check: allow rust-5-wildcard-arm the arms match two counts, not a closed set
            _ => Self::Mixed,
        }
    }
}

/// What a save changes in the instructions. A change of the line breaks or of the newline at the
/// end does not show in the changed lines, so it is stated.
fn instruction_changes(old: &str, new: &str) -> String {
    let (old_breaks, new_breaks) = (LineBreaks::of(old), LineBreaks::of(new));
    // Texts with one kind of line break are compared without it, so that a change of kind is one
    // sentence instead of every line.
    let mixed = old_breaks == LineBreaks::Mixed || new_breaks == LineBreaks::Mixed;
    let comparable = |text: &str| {
        if mixed {
            text.to_owned()
        } else {
            text.replace("\r\n", "\n")
        }
    };
    let (old, new) = (comparable(old), comparable(new));
    let mut section = "\nInstructions:\n".to_owned();
    if !mixed && old_breaks == LineBreaks::CrLf && new_breaks == LineBreaks::Lf {
        section.push_str("CRLF line breaks become LF.\n");
    }
    if !mixed && old_breaks != LineBreaks::CrLf && new_breaks == LineBreaks::CrLf {
        section.push_str("Line breaks become CRLF.\n");
    }
    match (old.ends_with('\n'), new.ends_with('\n')) {
        (false, true) => section.push_str("A newline is added at the end.\n"),
        (true, false) => section.push_str("The newline at the end is removed.\n"),
        (true, true) | (false, false) => {}
    }
    let lines = |text: &str| -> Vec<String> {
        let text = text.strip_suffix('\n').unwrap_or(text);
        text.split('\n').map(str::to_owned).collect()
    };
    let (old, new) = (lines(&old), lines(&new));
    let old: Vec<&str> = old.iter().map(String::as_str).collect();
    let new: Vec<&str> = new.iter().map(String::as_str).collect();
    if let Some(part) = changed_lines(&old, &new) {
        section.push_str(&format!("Changed part, {part}"));
    }
    section
}

/// Words such as "name, description and instructions".
fn listed(words: &[&str]) -> String {
    match words {
        [rest @ .., last] if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        // rules-check: allow rust-5-wildcard-arm a slice pattern, not a closed set
        _ => words.concat(),
    }
}

impl Hub {
    /// MCP tool `hub_skill_edit`: change the name, description or instructions of a skill the
    /// agent loaded in this turn, after the user allows it.
    ///
    /// Fails without saving when the skill is not loaded, off or archived, the change is invalid or
    /// cannot be shown, the user declines, or the skill changed while the card waited.
    pub(crate) async fn change_skill(
        self: &Arc<Self>,
        key: &str,
        skill_id: i64,
        change: SkillChange,
    ) -> Result<String> {
        self.while_turn_lasts(key, SKILL_EDIT_TOOL, |member| {
            self.review_and_save_edit(member, skill_id, change)
        })
        .await
    }

    async fn review_and_save_edit(
        self: &Arc<Self>,
        member: Member,
        skill_id: i64,
        change: SkillChange,
    ) -> Result<String> {
        let asking = member.clone();
        let (proposed, card) = self
            .run_blocking(move |h| {
                let proposed = h.prepare_skill_edit(&asking, skill_id, change)?;
                let card = proposed.reviewable_card().inspect_err(|_| {
                    h.log_provider_block(asking.id, SKILL_EDIT_TOOL, DenialSource::NotReviewable);
                })?;
                h.ensure_no_waiting_card(asking.id, SKILL_EDIT_TOOL, &card)?;
                Ok((proposed, card))
            })
            .await?;
        self.provider_approval_id(member.id, SKILL_EDIT_TOOL, &card, Some(CARD_REASON))
            .await?
            .context(
                "Changing the skill was declined or the approval expired. Stop without retrying.",
            )?;
        self.run_blocking(move |h| h.save_skill_change(&member, &proposed))
            .await
    }

    /// The current revision of a skill the agent loaded, and the draft that saves it again.
    fn loaded_skill_draft(
        &self,
        member: &Member,
        skill_id: i64,
    ) -> Result<(SkillDetail, SkillDraft)> {
        let loaded = self.loaded_skill_revision(member.id, skill_id);
        let conn = self.conn();
        let current = detail_in(&conn, skill_id)?;
        ensure!(
            current.summary.enabled && !current.summary.archived,
            "Skill #{skill_id} is off or archived, so you cannot change it. Load a skill that is on with hub_skill."
        );
        let Some(loaded) = loaded else {
            bail!("Load skill #{skill_id} with hub_skill in this turn before you change it.");
        };
        let revision_id = current.summary.revision_id;
        ensure!(
            loaded == revision_id,
            "Skill #{skill_id} changed since you loaded it. Load it again with hub_skill and redo your change."
        );
        let draft = draft_of(
            &current,
            documents::list_with_content(&conn, revision_id)?,
            scripts::list_with_content(&conn, revision_id)?,
        );
        Ok((current, draft))
    }

    /// Check the skill as it would be with the change in it.
    fn prepare_skill_edit(
        &self,
        member: &Member,
        skill_id: i64,
        change: SkillChange,
    ) -> Result<ProposedEdit> {
        let (current, mut draft) = self.loaded_skill_draft(member, skill_id)?;
        change.apply(&mut draft);
        if let Err(fields) = check_draft(&draft, true) {
            bail!("{}", field_messages(fields).join("; "));
        }
        let mut fields = Vec::new();
        let mut changes = String::new();
        if draft.name != current.summary.name {
            fields.push("name");
            changes.push_str(&replaced_value("Name", &current.summary.name, &draft.name));
        }
        if draft.description != current.summary.description {
            fields.push("description");
            changes.push_str(&replaced_value(
                "When to use",
                &current.summary.description,
                &draft.description,
            ));
        }
        if draft.instructions != current.instructions {
            fields.push("instructions");
            changes.push_str(&instruction_changes(
                &current.instructions,
                &draft.instructions,
            ));
        }
        ensure!(
            !fields.is_empty(),
            "Nothing to change. Send a name, description or instructions that differ from skill #{skill_id}."
        );
        Ok(ProposedEdit {
            skill_id,
            skill_name: one_line(&current.summary.name, SKILL_NAME_MAX_CHARS),
            revision: current.summary.revision,
            fields: listed(&fields),
            changes,
            edit: SkillEdit {
                base_revision_id: current.summary.revision_id,
                draft,
            },
        })
    }

    /// Save the approved change. The room also learns when it is not saved.
    fn save_skill_change(&self, member: &Member, proposed: &ProposedEdit) -> Result<String> {
        let skill = self
            .write_skill_change(proposed)
            .inspect_err(|_| self.post_unsaved_change(member, proposed))?;
        let (skill_id, revision) = (proposed.skill_id, skill.summary.revision);
        tracing::info!(target: LOG_TARGET, room = member.room_id, member = member.id, skill = skill_id, revision, "Skill changed for an agent");
        insert_event(
            &self.conn(),
            member.room_id,
            &format!(
                "{} changed the {} of skill #{skill_id} {} (revision {revision}).",
                member.label, proposed.fields, proposed.skill_name
            ),
        )?;
        Ok(format!(
            "The user allowed it. Skill #{skill_id} is saved as revision {revision}. Load it again with hub_skill before you follow or change the new revision."
        ))
    }

    /// Save the revision with the approved change in it. An error means nothing was written.
    fn write_skill_change(&self, proposed: &ProposedEdit) -> Result<SkillDetail> {
        match self.save_edit(proposed.skill_id, &proposed.edit, Editable::OnlyOn)? {
            SaveOutcome::Saved { skill } => Ok(skill),
            SaveOutcome::Invalid { fields } => bail!("{}", field_messages(fields).join("; ")),
            SaveOutcome::Conflict { .. } => bail!(
                "Skill #{} changed while the card waited, so nothing was saved. Load it again with hub_skill and call hub_skill_edit again if the change is still needed.",
                proposed.skill_id
            ),
        }
    }

    /// Tell the room that a change the user allowed was not saved. The caller returns the reason to
    /// the agent, so a failure to post is only logged.
    fn post_unsaved_change(&self, member: &Member, proposed: &ProposedEdit) {
        let event = format!(
            "{} could not save changes to skill #{} {}, although they were allowed. Nothing was saved.",
            member.label, proposed.skill_id, proposed.skill_name
        );
        if let Err(error) = insert_event(&self.conn(), member.room_id, &event) {
            tracing::warn!(target: LOG_TARGET, room = member.room_id, member = member.id, skill = proposed.skill_id, "Could not post the unsaved skill change: {error}");
        }
    }
}

#[cfg(test)]
mod tests;
