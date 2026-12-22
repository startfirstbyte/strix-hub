//! Reference documents of a skill revision: which files are accepted, and how they are stored.
//!
//! A document never changes after the save that added it. Its content is stored once per SHA-256
//! hash, so revisions that keep a document share one copy.

use std::collections::HashSet;

use anyhow::{Context, Result};
use rusqlite::{Connection, Row, params};
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::permissions::one_line;

/// Largest document, in UTF-8 bytes.
pub(super) const DOCUMENT_MAX_BYTES: usize = 64 * 1024;
/// Largest total size of the documents of one revision, in UTF-8 bytes.
pub(super) const REVISION_DOCUMENTS_MAX_BYTES: usize = 256 * 1024;
/// Most documents one revision can have.
pub(super) const REVISION_DOCUMENTS_MAX: usize = 10;
/// Longest document name, counted in Unicode scalar values after trimming.
pub(super) const DOCUMENT_NAME_MAX_CHARS: usize = 120;

const FORBIDDEN_NAME_CHARS: [char; 9] = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];

/// A document the user attached: its file name and its full text.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct SkillDocumentInput {
    pub name: String,
    pub content: String,
}

/// What the skill editor lists for one document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct SkillDocumentMeta {
    pub id: i64,
    pub name: String,
    pub media_type: String,
    pub size_bytes: i64,
    pub sha256: String,
}

/// A document with its full text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct SkillDocument {
    #[serde(flatten)]
    pub meta: SkillDocumentMeta,
    pub content: String,
}

/// A document that passed [`check`], ready to be stored.
#[derive(Debug)]
pub(super) struct CheckedDocument<'a> {
    name: String,
    media_type: &'static str,
    content: &'a str,
    sha256: String,
}

/// Check the documents of a draft, or return a message for each problem.
pub(super) fn check(
    inputs: &[SkillDocumentInput],
) -> std::result::Result<Vec<CheckedDocument<'_>>, Vec<String>> {
    let mut problems = Vec::new();
    if inputs.len() > REVISION_DOCUMENTS_MAX {
        problems.push(format!(
            "A revision can have {REVISION_DOCUMENTS_MAX} documents. Remove one to add another."
        ));
    }
    let mut checked = Vec::new();
    let mut names = HashSet::new();
    let mut total = 0;
    for input in inputs {
        let document = match check_one(input) {
            Ok(document) => document,
            Err(problem) => {
                problems.push(problem);
                continue;
            }
        };
        if !names.insert(fold_name(&document.name)) {
            problems.push(format!(
                "{} is already attached. Rename or replace the existing document.",
                document.name
            ));
            continue;
        }
        let size = input.content.len();
        if total <= REVISION_DOCUMENTS_MAX_BYTES && total + size > REVISION_DOCUMENTS_MAX_BYTES {
            problems.push(format!(
                "Adding {} ({}) exceeds the {} limit for this revision.",
                document.name,
                size_label(size),
                size_label(REVISION_DOCUMENTS_MAX_BYTES)
            ));
        }
        total += size;
        checked.push(document);
    }
    if problems.is_empty() {
        Ok(checked)
    } else {
        Err(problems)
    }
}

fn check_one(input: &SkillDocumentInput) -> std::result::Result<CheckedDocument<'_>, String> {
    // macOS can hand over decomposed names. Agents type the composed form.
    let name: String = input.name.trim().nfc().collect();
    let shown = one_line(&name, DOCUMENT_NAME_MAX_CHARS);
    if name.is_empty() || name.chars().count() > DOCUMENT_NAME_MAX_CHARS {
        return Err(format!(
            "Document names must be 1 to {DOCUMENT_NAME_MAX_CHARS} characters."
        ));
    }
    if !is_portable_name(&name) {
        return Err(format!(
            "{shown} is not a valid file name. Rename it and try again."
        ));
    }
    let Some(media_type) = media_type(&name) else {
        return Err(format!(
            "{shown} is not supported. Add .md, .txt, .csv, or .json files."
        ));
    };
    if input.content.len() > DOCUMENT_MAX_BYTES {
        return Err(format!(
            "{shown} is {}. Each document must be {} or smaller.",
            size_label(input.content.len()),
            size_label(DOCUMENT_MAX_BYTES)
        ));
    }
    if input.content.contains('\0') {
        return Err(format!("{shown} is not a text file."));
    }
    Ok(CheckedDocument {
        sha256: crate::files::sha256_bytes(input.content.as_bytes()),
        name,
        media_type,
        content: &input.content,
    })
}

/// Whether `name` is one file name that Windows, macOS and Linux all accept.
pub(super) fn is_portable_name(name: &str) -> bool {
    let has_bad_char = name
        .chars()
        .any(|c| c.is_control() || FORBIDDEN_NAME_CHARS.contains(&c));
    // Windows reserves a device name whatever extension follows it.
    let device = name.split('.').next().unwrap_or(name).trim_end();
    !has_bad_char
        && !name.contains("..")
        && !name.ends_with(['.', ' '])
        && !is_windows_device(device)
}

fn is_windows_device(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    let numbered = |prefix: &str| {
        name.strip_prefix(prefix)
            .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
    };
    matches!(name.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT")
}

fn media_type(name: &str) -> Option<&'static str> {
    let (stem, extension) = name.rsplit_once('.')?;
    if stem.is_empty() {
        return None;
    }
    match extension.to_ascii_lowercase().as_str() {
        "md" => Some("text/markdown"),
        "txt" => Some("text/plain"),
        "csv" => Some("text/csv"),
        "json" => Some("application/json"),
        // rules-check: allow rust-5-wildcard-arm a file extension is an open set
        _ => None,
    }
}

/// The form in which two names of one revision must differ.
pub(super) fn fold_name(name: &str) -> String {
    name.trim().nfc().collect::<String>().to_lowercase()
}

/// A size in whole kilobytes, rounded up so a file over a limit never shows as the limit.
pub(super) fn size_label(bytes: usize) -> String {
    format!("{} KB", bytes.div_ceil(1024))
}

/// Whether a draft keeps exactly the stored documents, in any order.
pub(super) fn same_documents(draft: &[CheckedDocument<'_>], stored: &[SkillDocumentMeta]) -> bool {
    let kept: HashSet<_> = stored.iter().map(|d| (&*d.name, &*d.sha256)).collect();
    draft.len() == stored.len() && draft.iter().all(|d| kept.contains(&(&*d.name, &*d.sha256)))
}

/// Store the documents of a new revision. The caller holds the transaction.
pub(super) fn insert(
    conn: &Connection,
    revision_id: i64,
    documents: &[CheckedDocument<'_>],
) -> Result<()> {
    for document in documents {
        let size = store_blob(conn, &document.sha256, document.content)?;
        conn.execute(
            "INSERT INTO skill_revision_files(revision_id, name, media_type, size_bytes, sha256, kind)
             VALUES (?1, ?2, ?3, ?4, ?5, 'document')",
            params![
                revision_id,
                document.name,
                document.media_type,
                size,
                document.sha256
            ],
        )?;
    }
    Ok(())
}

/// Store `content` under its hash unless a revision already keeps it. Returns its size in bytes.
pub(super) fn store_blob(conn: &Connection, sha256: &str, content: &str) -> Result<i64> {
    let size = i64::try_from(content.len())?;
    conn.execute(
        "INSERT INTO skill_blobs(sha256, content, size_bytes) VALUES (?1, ?2, ?3)
         ON CONFLICT(sha256) DO NOTHING",
        params![sha256, content.as_bytes(), size],
    )?;
    Ok(size)
}

/// The text stored under `sha256`. `what` names the file kind and `id` the file, for the error.
pub(super) fn read_blob(conn: &Connection, sha256: &str, what: &str, id: i64) -> Result<String> {
    let content: Vec<u8> = conn
        .query_row(
            "SELECT content FROM skill_blobs WHERE sha256 = ?1",
            [sha256],
            |r| r.get(0),
        )
        .with_context(|| format!("Could not read skill {what} #{id}"))?;
    String::from_utf8(content).with_context(|| format!("Skill {what} #{id} is not UTF-8"))
}

const META_COLUMNS: &str = "f.id, f.name, f.media_type, f.size_bytes, f.sha256";

fn meta_of(row: &Row<'_>) -> rusqlite::Result<SkillDocumentMeta> {
    Ok(SkillDocumentMeta {
        id: row.get(0)?,
        name: row.get(1)?,
        media_type: row.get(2)?,
        size_bytes: row.get(3)?,
        sha256: row.get(4)?,
    })
}

/// The documents of a revision, in the order the user attached them.
pub(super) fn list(conn: &Connection, revision_id: i64) -> Result<Vec<SkillDocumentMeta>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {META_COLUMNS} FROM skill_revision_files f
         WHERE f.revision_id = ?1 AND f.kind = 'document' ORDER BY f.id"
    ))?;
    let documents = stmt
        .query_map([revision_id], meta_of)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(documents)
}

/// The documents of a revision with their text, in the order the user attached them.
pub(super) fn list_with_content(conn: &Connection, revision_id: i64) -> Result<Vec<SkillDocument>> {
    list(conn, revision_id)?
        .into_iter()
        .map(|meta| with_content(conn, meta))
        .collect()
}

/// A document of a revision by id, or `None` when the revision has no such document.
pub(super) fn find(
    conn: &Connection,
    revision_id: i64,
    document_id: i64,
) -> Result<Option<SkillDocument>> {
    find_where(conn, revision_id, |d| d.id == document_id)
}

/// A document of a revision by name, ignoring case.
pub(super) fn find_by_name(
    conn: &Connection,
    revision_id: i64,
    name: &str,
) -> Result<Option<SkillDocument>> {
    let wanted = fold_name(name);
    find_where(conn, revision_id, |d| fold_name(&d.name) == wanted)
}

fn find_where(
    conn: &Connection,
    revision_id: i64,
    wanted: impl Fn(&SkillDocumentMeta) -> bool,
) -> Result<Option<SkillDocument>> {
    list(conn, revision_id)?
        .into_iter()
        .find(wanted)
        .map(|meta| with_content(conn, meta))
        .transpose()
}

fn with_content(conn: &Connection, meta: SkillDocumentMeta) -> Result<SkillDocument> {
    let content = read_blob(conn, &meta.sha256, "document", meta.id)?;
    Ok(SkillDocument { meta, content })
}
