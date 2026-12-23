//! Scripts of a skill revision: which files are accepted, and how they are stored.
//!
//! A script is stored like a reference document (see [`super::documents`]): in
//! `skill_revision_files`, with its text once per SHA-256 hash in `skill_blobs`. Its `kind` is
//! `script` and its extension decides the interpreter. The user adds or changes scripts, or
//! allows an agent to (see [`super::add_script`]). A script never changes after the save that added
//! it.

use std::collections::HashSet;

use anyhow::Result;
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use rusqlite::{Connection, Row, params};
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use super::documents::{
    self, DOCUMENT_NAME_MAX_CHARS, SkillDocumentInput, fold_name, is_portable_name, size_label,
};
use crate::permissions::one_line;

/// Largest script, in UTF-8 bytes. The approval card shows the whole script, so it must stay
/// well below the card's own limit.
pub(crate) const SCRIPT_MAX_BYTES: usize = 16 * 1024;
/// Most scripts one revision can have.
pub(super) const REVISION_SCRIPTS_MAX: usize = 5;

/// The program that runs a script. It is a closed set that mirrors the `interpreter` column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Interpreter {
    Sh,
    Pwsh,
    Python,
    Node,
}

impl Interpreter {
    const ALL: [Self; 4] = [Self::Sh, Self::Pwsh, Self::Python, Self::Node];

    /// The value stored in the `interpreter` column.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Sh => "sh",
            Self::Pwsh => "pwsh",
            Self::Python => "python",
            Self::Node => "node",
        }
    }

    /// The interpreter for a file name, from its extension and ignoring case.
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        let (stem, extension) = name.rsplit_once('.')?;
        if stem.is_empty() {
            return None;
        }
        match extension.to_ascii_lowercase().as_str() {
            "sh" => Some(Self::Sh),
            "ps1" => Some(Self::Pwsh),
            "py" => Some(Self::Python),
            "js" | "mjs" | "cjs" => Some(Self::Node),
            // rules-check: allow rust-5-wildcard-arm a file extension is an open set
            _ => None,
        }
    }

    pub(crate) fn media_type(self) -> &'static str {
        match self {
            Self::Sh => "text/x-shellscript",
            Self::Pwsh => "text/x-powershell",
            Self::Python => "text/x-python",
            Self::Node => "text/javascript",
        }
    }
}

impl FromSql for Interpreter {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let stored = value.as_str()?;
        Self::ALL
            .into_iter()
            .find(|interpreter| interpreter.as_str() == stored)
            .ok_or_else(|| FromSqlError::Other(format!("Unknown interpreter {stored}").into()))
    }
}

/// A script the user attached: its file name and its full text.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct SkillScriptInput {
    pub name: String,
    pub content: String,
}

/// What the skill editor lists for one script.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct SkillScriptMeta {
    pub id: i64,
    pub name: String,
    pub interpreter: Interpreter,
    pub size_bytes: i64,
    pub sha256: String,
}

/// A script with its full text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct SkillScript {
    #[serde(flatten)]
    pub meta: SkillScriptMeta,
    pub content: String,
}

/// A script that passed [`check`], ready to be stored.
#[derive(Debug)]
pub(super) struct CheckedScript<'a> {
    pub(super) name: String,
    pub(super) interpreter: Interpreter,
    content: &'a str,
    pub(super) sha256: String,
}

/// Check the scripts of a draft, or return a message for each problem. A script cannot share a name
/// with one of the draft's `documents`, because a revision keeps one name only once.
pub(super) fn check<'a>(
    inputs: &'a [SkillScriptInput],
    documents: &[SkillDocumentInput],
) -> std::result::Result<Vec<CheckedScript<'a>>, Vec<String>> {
    let mut problems = Vec::new();
    if inputs.len() > REVISION_SCRIPTS_MAX {
        problems.push(format!(
            "A revision can have {REVISION_SCRIPTS_MAX} scripts. Remove one to add another."
        ));
    }
    let document_names: HashSet<_> = documents.iter().map(|d| fold_name(&d.name)).collect();
    let mut checked = Vec::new();
    let mut names = HashSet::new();
    for input in inputs {
        let script = match check_one(input) {
            Ok(script) => script,
            Err(problem) => {
                problems.push(problem);
                continue;
            }
        };
        let folded = fold_name(&script.name);
        if document_names.contains(&folded) {
            problems.push(format!(
                "{} is already attached as a document. Rename the script.",
                script.name
            ));
        } else if !names.insert(folded) {
            problems.push(format!(
                "{} is already attached. Rename or replace the existing script.",
                script.name
            ));
        } else {
            checked.push(script);
        }
    }
    if problems.is_empty() {
        Ok(checked)
    } else {
        Err(problems)
    }
}

fn check_one(input: &SkillScriptInput) -> std::result::Result<CheckedScript<'_>, String> {
    // macOS can hand over decomposed names. Agents type the composed form.
    let name: String = input.name.trim().nfc().collect();
    let shown = one_line(&name, DOCUMENT_NAME_MAX_CHARS);
    if name.is_empty() || name.chars().count() > DOCUMENT_NAME_MAX_CHARS {
        return Err(format!(
            "Script names must be 1 to {DOCUMENT_NAME_MAX_CHARS} characters."
        ));
    }
    if !is_portable_name(&name) {
        return Err(format!(
            "{shown} is not a valid file name. Rename it and try again."
        ));
    }
    let Some(interpreter) = Interpreter::from_name(&name) else {
        return Err(format!(
            "{shown} is not supported. Add .sh, .ps1, .py, .js, .mjs, or .cjs files."
        ));
    };
    if input.content.len() > SCRIPT_MAX_BYTES {
        return Err(format!(
            "{shown} is {}. Each script must be {} or smaller.",
            size_label(input.content.len()),
            size_label(SCRIPT_MAX_BYTES)
        ));
    }
    if input.content.contains('\0') {
        return Err(format!("{shown} is not a text file."));
    }
    if let Some(hidden) = input.content.chars().find(|c| is_hidden_character(*c)) {
        return Err(format!(
            "{shown} contains a hidden character (U+{:04X}). Remove it so the approval card shows exactly what runs.",
            u32::from(hidden)
        ));
    }
    Ok(CheckedScript {
        sha256: crate::files::sha256_bytes(input.content.as_bytes()),
        name,
        interpreter,
        content: &input.content,
    })
}

/// Whether a character would be invisible or would change how the approval card reads: a control
/// character other than tab, line feed and carriage return, a zero-width character, a byte order
/// mark, or a bidirectional control. The card must show exactly what runs.
pub(super) fn is_hidden_character(c: char) -> bool {
    matches!(
        c,
        '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{061C}'
            | '\u{FEFF}'
    ) || (c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
}

/// Whether a draft keeps exactly the stored scripts, in any order.
pub(super) fn same_scripts(draft: &[CheckedScript<'_>], stored: &[SkillScriptMeta]) -> bool {
    let kept: HashSet<_> = stored.iter().map(|s| (&*s.name, &*s.sha256)).collect();
    draft.len() == stored.len() && draft.iter().all(|s| kept.contains(&(&*s.name, &*s.sha256)))
}

/// Store the scripts of a new revision. The caller holds the transaction.
pub(super) fn insert(
    conn: &Connection,
    revision_id: i64,
    scripts: &[CheckedScript<'_>],
) -> Result<()> {
    for script in scripts {
        let size = documents::store_blob(conn, &script.sha256, script.content)?;
        conn.execute(
            "INSERT INTO skill_revision_files(
                 revision_id, name, media_type, size_bytes, sha256, kind, interpreter)
             VALUES (?1, ?2, ?3, ?4, ?5, 'script', ?6)",
            params![
                revision_id,
                script.name,
                script.interpreter.media_type(),
                size,
                script.sha256,
                script.interpreter.as_str()
            ],
        )?;
    }
    Ok(())
}

fn meta_of(row: &Row<'_>) -> rusqlite::Result<SkillScriptMeta> {
    Ok(SkillScriptMeta {
        id: row.get(0)?,
        name: row.get(1)?,
        interpreter: row.get(2)?,
        size_bytes: row.get(3)?,
        sha256: row.get(4)?,
    })
}

/// The scripts of a revision, in the order the user attached them.
///
/// Fails when a stored row names an interpreter this build does not know.
pub(super) fn list(conn: &Connection, revision_id: i64) -> Result<Vec<SkillScriptMeta>> {
    let mut stmt = conn.prepare(
        "SELECT f.id, f.name, f.interpreter, f.size_bytes, f.sha256
         FROM skill_revision_files f
         WHERE f.revision_id = ?1 AND f.kind = 'script' ORDER BY f.id",
    )?;
    let scripts = stmt
        .query_map([revision_id], meta_of)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(scripts)
}

/// The scripts of a revision with their text, in the order the user attached them.
pub(super) fn list_with_content(conn: &Connection, revision_id: i64) -> Result<Vec<SkillScript>> {
    list(conn, revision_id)?
        .into_iter()
        .map(|meta| with_content(conn, meta))
        .collect()
}

/// A script of a revision by id, or `None` when the revision has no such script.
pub(super) fn find(
    conn: &Connection,
    revision_id: i64,
    script_id: i64,
) -> Result<Option<SkillScript>> {
    find_where(conn, revision_id, |s| s.id == script_id)
}

/// A script of a revision by name, ignoring case.
pub(super) fn find_by_name(
    conn: &Connection,
    revision_id: i64,
    name: &str,
) -> Result<Option<SkillScript>> {
    let wanted = fold_name(name);
    find_where(conn, revision_id, |s| fold_name(&s.name) == wanted)
}

fn find_where(
    conn: &Connection,
    revision_id: i64,
    wanted: impl Fn(&SkillScriptMeta) -> bool,
) -> Result<Option<SkillScript>> {
    list(conn, revision_id)?
        .into_iter()
        .find(wanted)
        .map(|meta| with_content(conn, meta))
        .transpose()
}

fn with_content(conn: &Connection, meta: SkillScriptMeta) -> Result<SkillScript> {
    let content = documents::read_blob(conn, &meta.sha256, "script", meta.id)?;
    Ok(SkillScript { meta, content })
}
