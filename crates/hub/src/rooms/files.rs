//! Attachments (`hub_attach`) and design canvas (`.strix/canvas/<page>/<name>.html`).
//!
//! Messages carry attachment paths. Agents read the files directly from disk
//! and the UI fetches their contents through the API.

use std::{
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{
    hub::{Hub, MAX_MESSAGE_TOKENS, check_turn_limit, room_id},
    text,
};

/// The attachment file is byte maximum.
pub(crate) const MAX_ATTACHMENT_BYTES: u64 = 25 * 1024 * 1024;
/// An artboard canvas maximum of this byte.
pub(crate) const MAX_CANVAS_BYTES: u64 = 5 * 1024 * 1024;
/// The folder in the project contains files copied from outside into.
pub(crate) const FILES_DIR: &str = ".strix/files";
/// The canvas folder in the project.
pub(crate) const CANVAS_DIR: &str = ".strix/canvas";
/// The canvas directory of the previous version (in the project original), still reads if the project does not yet have `.strix/canvas`.
pub(crate) const LEGACY_CANVAS_DIR: &str = "canvas";

#[derive(Debug, Clone, Serialize)]
pub struct AttachmentView {
    pub id: i64,
    pub(crate) message_id: Option<i64>,
    pub(crate) from: Option<String>,
    pub path: String,
    pub(crate) name: String,
    pub mime: String,
    pub(crate) bytes: i64,
    pub(crate) note: Option<String>,
    pub(crate) created_at: i64,
    /// Content hash. Clients key caches on it because a deleted attachment's ID can be reused.
    pub(crate) sha256: String,
    pub linked: bool,
}

mod canvas;
mod project_files;

pub(crate) use canvas::*;

/// Hex SHA-256, the form stored in `attachments.sha256`.
pub fn sha256_bytes(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

/// The file name is uploaded to this byte maximum (leaving room for additional tail and `-2` suffix).
const MAX_NAME_BYTES: usize = 180;

/// Windows device names (`CON`, `NUL`, `COM1`...), including those with tails (`nul.txt`).
fn is_windows_device(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

/// Cut the name too long, keep the file tail.
fn shorten_name(name: String) -> String {
    if name.len() <= MAX_NAME_BYTES {
        return name;
    }
    let ext = name
        .rfind('.')
        .map(|i| &name[i..])
        .filter(|e| e.len() <= 16)
        .unwrap_or("");
    let mut end = MAX_NAME_BYTES - ext.len();
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{ext}", name[..end].trim_end_matches(['.', ' ']))
}

/// Make sure the file name is secure (even on Windows) and add a popular photo tail when the photo is pasted from
/// Clipboard doesn't have a tail, so the guy goes straight into the agent's background packet so he can't get down the line.
fn normalize_upload_name(name: &str, mime: Option<&str>) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    // The project path has been canonicalized (`\\?\`) so Windows keeps the dots, spaces at
    // the end of the name and creates files that other programs cannot open or delete.
    let base = clean
        .trim_start_matches(|c: char| c == '.' || c.is_whitespace())
        .trim_end_matches(|c: char| c == '.' || c.is_whitespace());
    let mut out = if base.is_empty() {
        "file".to_string()
    } else if is_windows_device(base) {
        shorten_name(format!("_{base}"))
    } else {
        shorten_name(base.to_string())
    };
    let has_ext = out
        .rsplit_once('.')
        .is_some_and(|(stem, ext)| !stem.is_empty() && !ext.is_empty());
    if !has_ext && let Some(m) = mime {
        let ext = match m
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "image/png" => Some("png"),
            "image/jpeg" => Some("jpg"),
            "image/gif" => Some("gif"),
            "image/webp" => Some("webp"),
            "image/svg+xml" => Some("svg"),
            "application/pdf" => Some("pdf"),
            _ => None,
        };
        if let Some(ext) = ext {
            out.push('.');
            out.push_str(ext);
        }
    }
    out
}

/// The relative path uses the `/` sign.
fn rel_slash(p: &Path) -> String {
    p.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Only a newly created file belongs to this operation until its attachment row commits.
struct PendingAttachment {
    path: PathBuf,
    remove_on_drop: bool,
}

impl PendingAttachment {
    fn existing(path: PathBuf) -> Self {
        Self {
            path,
            remove_on_drop: false,
        }
    }

    fn persist(mut self) {
        self.remove_on_drop = false;
    }
}

impl Drop for PendingAttachment {
    fn drop(&mut self) {
        if self.remove_on_drop
            && let Err(e) = std::fs::remove_file(&self.path)
        {
            tracing::warn!(
                "Could not remove incomplete attachment {}: {e}",
                self.path.display()
            );
        }
    }
}

/// Internal attachment storage failure (for example creating `.strix/files/` or writing/reading stored bytes).
///
/// Preserves the underlying error message verbatim while letting transport layers classify
/// storage failures as HTTP 500 without treating every `std::io::Error` as internal.
#[derive(Debug)]
pub(crate) struct StorageError(anyhow::Error);

impl StorageError {
    fn new(error: impl Into<anyhow::Error>) -> Self {
        Self(error.into())
    }
}

impl std::fmt::Display for StorageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for StorageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.0.as_ref())
    }
}

/// Agent copies may reuse matching content. User uploads always get a new file.
fn save_into_project(
    project: &Path,
    raw_name: &str,
    reuse_sha: Option<&str>,
    write_file: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> Result<PendingAttachment> {
    let dir = project.join(FILES_DIR);
    std::fs::create_dir_all(&dir).map_err(StorageError::new)?;
    let ignore = project.join(".strix").join(".gitignore");
    if !ignore.exists() {
        std::fs::write(&ignore, "files/\n").map_err(StorageError::new)?;
    }
    let name = Some(raw_name.to_string())
        .filter(|n| safe_segment(n))
        .unwrap_or_else(|| "file".into());
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.clone(), String::new()),
    };
    for i in 1..1000 {
        let candidate = if i == 1 {
            dir.join(&name)
        } else {
            dir.join(format!("{stem}-{i}{ext}"))
        };
        // `create_new`: Two downloads of the same name running in parallel without overwriting.
        match std::fs::File::create_new(&candidate) {
            Ok(mut file) => {
                let pending = PendingAttachment {
                    path: candidate,
                    remove_on_drop: true,
                };
                let result = write_file(&mut file);
                drop(file);
                result.map_err(StorageError::new)?;
                return Ok(pending);
            }
            Err(_) if candidate.exists() => {
                if let Some(sha) = reuse_sha
                    && sha256_file(&candidate).map_err(StorageError::new)? == sha
                {
                    return Ok(PendingAttachment::existing(candidate));
                }
            }
            Err(e) => return Err(StorageError::new(e).into()),
        }
    }
    Err(StorageError::new(anyhow::anyhow!(
        "Could not find an unused filename in {FILES_DIR}"
    ))
    .into())
}

/// Connect the extra-project file to `.strix/files/`, avoiding overwriting other content files.
fn copy_into_project(src: &Path, project: &Path, sha: &str) -> Result<PendingAttachment> {
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    save_into_project(project, &name, Some(sha), |dest| {
        std::io::copy(&mut std::fs::File::open(src)?, dest)?;
        Ok(())
    })
}

/// The files of a room that is being deleted, read before its rows are gone.
pub(crate) struct RoomUploads {
    project: Option<PathBuf>,
    /// (path, sha256) of files the user uploaded: the only ones a deletion may remove.
    uploads: Vec<(String, String)>,
    /// (project folder, path) of the room's agent attachments, which stay on disk.
    kept: Vec<(String, String)>,
}

impl RoomUploads {
    pub(crate) fn of_room(conn: &Connection, room: i64) -> Result<Self> {
        let folder: Option<String> = conn
            .query_row(
                "SELECT p.folder FROM rooms r JOIN projects p ON p.id = r.project_id WHERE r.id = ?1",
                [room],
                |r| r.get(0),
            )
            .optional()?;
        let mut uploads = Vec::new();
        let mut kept = Vec::new();
        if let Some(folder) = &folder {
            // An upload has no member, and neither does the message that carries it.
            let mut stmt = conn.prepare(
                "SELECT a.path, a.sha256, a.linked = 0 AND a.member_id IS NULL AND NOT EXISTS(
                     SELECT 1 FROM messages m WHERE m.id = a.message_id AND m.member_id IS NOT NULL)
                 FROM attachments a WHERE a.room_id = ?1",
            )?;
            let mut rows = stmt.query([room])?;
            while let Some(row) = rows.next()? {
                if row.get::<_, bool>(2)? {
                    uploads.push((row.get(0)?, row.get(1)?));
                } else {
                    kept.push((folder.clone(), row.get(0)?));
                }
            }
        }
        Ok(Self {
            project: folder.map(PathBuf::from),
            uploads,
            kept,
        })
    }
}

/// Include all projects because their roots may overlap.
fn attachment_references(conn: &Connection) -> Result<Vec<(String, String)>> {
    Ok(conn
        .prepare(
            "SELECT p.folder, a.path FROM attachments a JOIN rooms r ON r.id = a.room_id
             JOIN projects p ON p.id = r.project_id",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

fn referenced_paths(references: Vec<(String, String)>) -> std::collections::HashSet<PathBuf> {
    // A symlink can refer to an upload under a different filename.
    references
        .into_iter()
        .filter_map(|(folder, path)| Path::new(&folder).join(path).canonicalize().ok())
        .collect()
}

/// Delete the upload at `path` only if it is a regular file directly in the project's
/// `.strix/files/` (no symlink or junction on the way), still has the uploaded content, and no
/// record in `references` points to it.
fn remove_unreferenced_upload(
    project: &Path,
    path: &str,
    sha: &str,
    references: &std::collections::HashSet<PathBuf>,
) {
    let Some(name) = path
        .strip_prefix(FILES_DIR)
        .and_then(|rest| rest.strip_prefix('/'))
        .filter(|name| safe_segment(name))
    else {
        return;
    };
    // No more folders or files on the drive, nothing to delete.
    let Ok(project) = project.canonicalize() else {
        return;
    };
    let expected = project.join(".strix").join("files").join(name);
    let Ok(full) = expected.canonicalize() else {
        return;
    };
    if full != expected || !sha256_file(&full).is_ok_and(|now| now == sha) {
        return;
    }
    if !references.contains(&full)
        && let Err(e) = std::fs::remove_file(&full)
    {
        tracing::warn!("Could not delete {}: {e}", full.display());
    }
}

impl Hub {
    pub(crate) fn project_folder(&self, room: i64) -> Result<Option<PathBuf>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT p.folder FROM rooms r JOIN projects p ON p.id = r.project_id WHERE r.id = ?1",
                [room],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .map(PathBuf::from))
    }

    /// `hub_attach`: Send a file to the room.
    /// other than the project copied to `.strix/files/`.
    pub fn attach(&self, key: &str, path: &str, note: Option<&str>) -> Result<String> {
        // Keep until there's a record: don't let the chip delete the file that's being sent,
        // and don't let a room deletion run between the member lookup and the record.
        let _files = crate::lock_or_recover(&self.files, "files");
        let m = self.member(key)?;
        if m.observer {
            bail!("Observers cannot send files to the room");
        }
        if m.role_name.is_none() {
            bail!("You have no role yet. The Hub will wake you when the user assigns one.");
        }
        let Some(project) = self.project_folder(m.room_id)? else {
            bail!("The room has no project folder");
        };
        let project = project
            .canonicalize()
            .with_context(|| format!("Could not open project folder {}", project.display()))?;
        let member_folder: Option<PathBuf> = self
            .conn()
            .query_row("SELECT folder FROM members WHERE id = ?1", [m.id], |r| {
                r.get::<_, Option<String>>(0)
            })?
            .map(PathBuf::from);
        let given = PathBuf::from(path.trim());
        let candidate = if given.is_absolute() {
            given
        } else {
            member_folder.unwrap_or_else(|| project.clone()).join(given)
        };
        let src = candidate
            .canonicalize()
            .with_context(|| format!("File {} does not exist", candidate.display()))?;
        let meta = std::fs::metadata(&src)?;
        if !meta.is_file() {
            bail!("{} is not a file", src.display());
        }
        if meta.len() > MAX_ATTACHMENT_BYTES {
            bail!("File exceeds {} MB", MAX_ATTACHMENT_BYTES / 1024 / 1024);
        }
        let sha = sha256_file(&src)?;
        let pending = if src.starts_with(&project) {
            PendingAttachment::existing(src)
        } else {
            if self.active_turn_access(m.id) == Some(crate::agents::TurnAccess::Read) {
                bail!("Read turns can only attach existing project files");
            }
            copy_into_project(&src, &project, &sha)?
        };
        let stored = &pending.path;
        let rel = rel_slash(stored.strip_prefix(&project).unwrap_or(stored));
        let name = stored
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| rel.clone());
        let note = note.map(str::trim).filter(|n| !n.is_empty());
        let body = match note {
            Some(n) => format!("FILE {rel} {n}"),
            None => format!("FILE {rel}"),
        };
        if text::estimate_tokens(&body) > MAX_MESSAGE_TOKENS {
            bail!("Note is too long");
        }
        let (msg_id, woken) = {
            let conn = self.conn();
            // messages, link plans, mailboxes and file recording the
            // same transaction: no message left "FILE"... without attached files.
            let tx = conn.unchecked_transaction()?;
            check_turn_limit(&tx, &m)?;
            let (id, woken) = self.post_member_message(&tx, &m, &body, None)?;
            tx.execute(
                "INSERT INTO attachments(room_id, message_id, member_id, path, name, mime, bytes, sha256, note)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![m.room_id, id, m.id, rel, name, mime_for(&name), meta.len() as i64, sha, note],
            )?;
            tx.commit()?;
            pending.persist();
            (id, woken)
        };
        self.wake(&woken);
        Ok(format!("Posted #{msg_id}: {rel}"))
    }

    /// Users upload files/pictures to the room (save to `.strix/files/` and wait to attach to the message).
    pub(crate) fn upload_user_file(
        &self,
        code: &str,
        name: &str,
        mime: Option<&str>,
        data: &[u8],
    ) -> Result<AttachmentView> {
        if data.len() as u64 > MAX_ATTACHMENT_BYTES {
            bail!("File exceeds {} MB", MAX_ATTACHMENT_BYTES / 1024 / 1024);
        }
        let sha = sha256_bytes(data);
        let normalized = normalize_upload_name(name, mime);
        // Held from the room lookup, so a room deletion cannot leave this file without a record.
        let _files = crate::lock_or_recover(&self.files, "files");
        let conn = self.conn();
        let rid = room_id(&conn, code)?;
        drop(conn);
        let Some(project) = self.project_folder(rid)? else {
            bail!("The room has no project folder");
        };
        let project = project
            .canonicalize()
            .with_context(|| format!("Could not open project folder {}", project.display()))?;
        let pending = save_into_project(&project, &normalized, None, |dest| {
            std::io::Write::write_all(dest, data)
        })?;
        let stored = &pending.path;
        let rel = rel_slash(stored.strip_prefix(&project).unwrap_or(stored));
        let final_name = stored
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| rel.clone());
        let detected = mime_for(&final_name);
        let final_mime = if detected == "application/octet-stream" {
            mime.map(str::trim)
                .filter(|m| !m.is_empty() && !m.contains(['\r', '\n']))
                .unwrap_or(detected)
        } else {
            detected
        };
        let bytes = data.len() as i64;
        let conn = self.conn();
        conn.execute(
            "INSERT INTO attachments(room_id, message_id, member_id, path, name, mime, bytes, sha256, note)
             VALUES (?1, NULL, NULL, ?2, ?3, ?4, ?5, ?6, NULL)",
            params![rid, rel, final_name, final_mime, bytes, sha],
        )?;
        pending.persist();
        let id = conn.last_insert_rowid();
        let created_at: i64 = conn.query_row(
            "SELECT created_at FROM attachments WHERE id = ?1",
            [id],
            |r| r.get(0),
        )?;
        Ok(AttachmentView {
            id,
            message_id: None,
            from: None,
            path: rel,
            name: final_name,
            mime: final_mime.to_string(),
            bytes,
            note: None,
            created_at,
            sha256: sha.clone(),
            linked: false,
        })
    }

    /// The user leaves a file that was uploaded but not sent. The file on the drive is deleted only when it is located
    /// In `.strix/files/`, the actual content was uploaded and no other recordings pointed to it.
    /// (`hub_attach` may have sent that file himself).
    pub(crate) fn delete_unsent_file(&self, code: &str, id: i64) -> Result<()> {
        let _files = crate::lock_or_recover(&self.files, "files");
        let (rid, path, sha, others) = {
            let conn = self.conn();
            let rid = room_id(&conn, code)?;
            let (path, sha, linked): (String, String, bool) = conn
                .query_row(
                    "DELETE FROM attachments WHERE id = ?1 AND room_id = ?2 AND member_id IS NULL AND message_id IS NULL RETURNING path, sha256, linked",
                    params![id, rid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
                .with_context(|| format!("Attachment #{id} is invalid or has already been sent"))?;
            if linked {
                return Ok(());
            }
            let others = attachment_references(&conn)?;
            (rid, path, sha, others)
        };
        let Some(project) = self.project_folder(rid)? else {
            return Ok(());
        };
        remove_unreferenced_upload(&project, &path, &sha, &referenced_paths(others));
        Ok(())
    }

    /// After a room's rows are deleted, remove the uploads that nothing else refers to. A file
    /// that cannot be removed stays on disk.
    pub(crate) fn remove_room_uploads(&self, room: RoomUploads) {
        let Some(project) = room.project else {
            return;
        };
        let _files = crate::lock_or_recover(&self.files, "files");
        let mut references = match attachment_references(&self.conn()) {
            Ok(references) => references,
            Err(e) => {
                tracing::warn!("Kept the uploads of the deleted room: {e}");
                return;
            }
        };
        references.extend(room.kept);
        let references = referenced_paths(references);
        for (path, sha) in room.uploads {
            remove_unreferenced_upload(&project, &path, &sha, &references);
        }
    }

    pub fn attachments(&self, code: &str) -> Result<Vec<AttachmentView>> {
        let conn = self.conn();
        let rid = room_id(&conn, code)?;
        let mut stmt = conn.prepare(
            "SELECT a.id, a.message_id, m.label, a.path, a.name, a.mime, a.bytes, a.note, a.created_at, a.sha256, a.linked
             FROM attachments a LEFT JOIN members m ON m.id = a.member_id WHERE a.room_id = ?1 ORDER BY a.id DESC",
        )?;
        let rows = stmt
            .query_map([rid], |r| {
                Ok(AttachmentView {
                    id: r.get(0)?,
                    message_id: r.get(1)?,
                    from: r.get(2)?,
                    path: r.get(3)?,
                    name: r.get(4)?,
                    mime: r.get(5)?,
                    bytes: r.get(6)?,
                    note: r.get(7)?,
                    created_at: r.get(8)?,
                    sha256: r.get(9)?,
                    linked: r.get(10)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// Contains an attachment file: (name, type, byte). The file must still be in the project directory.
    pub fn attachment_content(&self, id: i64) -> Result<(String, String, Vec<u8>)> {
        let (room, path, name, mime, linked): (i64, String, String, String, bool) =
            self.conn().query_row(
                "SELECT room_id, path, name, mime, linked FROM attachments WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?;
        let Some(project) = self.project_folder(room)? else {
            bail!("The room no longer has a project folder");
        };
        let project = project.canonicalize()?;
        let full = if linked {
            project_files::resolve(&project, &path)
                .context("File no longer exists or is unavailable")?
        } else {
            project
                .join(&path)
                .canonicalize()
                .context("Attachment is no longer on disk")?
        };
        if !full.starts_with(&project) {
            bail!("Attachment is outside the project folder");
        }
        if std::fs::metadata(&full).map_err(StorageError::new)?.len() > MAX_ATTACHMENT_BYTES {
            bail!("File exceeds {} MB", MAX_ATTACHMENT_BYTES / 1024 / 1024);
        }
        let mut bytes = Vec::new();
        std::fs::File::open(full)
            .map_err(StorageError::new)?
            .take(MAX_ATTACHMENT_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(StorageError::new)?;
        if bytes.len() as u64 > MAX_ATTACHMENT_BYTES {
            bail!("File exceeds {} MB", MAX_ATTACHMENT_BYTES / 1024 / 1024);
        }
        Ok((name, mime, bytes))
    }

    /// Page and artboard in the `.strix/canvas/` of the room.
    pub fn canvas(&self, code: &str) -> Result<serde_json::Value> {
        let rid = room_id(&self.conn(), code)?;
        let pages = match self.project_folder(rid)? {
            Some(f) => canvas_pages(&f),
            None => vec![],
        };
        Ok(serde_json::json!({
            "version": self.canvas_version(rid),
            "pages": pages.into_iter().map(|(name, boards)| serde_json::json!({"name": name, "boards": boards})).collect::<Vec<_>>(),
        }))
    }

    pub fn canvas_file(&self, code: &str, page: &str, file: &str) -> Result<Vec<u8>> {
        let rid = room_id(&self.conn(), code)?;
        let Some(f) = self.project_folder(rid)? else {
            bail!("The room has no project folder");
        };
        read_canvas(&f, page, file)
    }

    /// User comment on canvas: message to `@vai`, accompanied by location.
    pub fn canvas_comment(
        &self,
        code: &str,
        page: &str,
        file: &str,
        selector: Option<&str>,
        comment: &str,
        role: Option<&str>,
    ) -> Result<i64> {
        if !safe_segment(page) || !safe_segment(file) {
            bail!("Invalid canvas page or filename");
        }
        let comment = comment.trim();
        if comment.is_empty() {
            bail!("Comment is empty");
        }
        let (rid, flow, master_member_id): (i64, String, Option<i64>) = {
            let conn = self.conn();
            conn.query_row(
                "SELECT id, flow, master_member_id FROM rooms WHERE code = ?1",
                [code],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or_else(|| anyhow!("Room {code} does not exist"))?
        };
        let explicit_role = role.map(str::trim).filter(|r| !r.is_empty());
        let target: String = if let Some(r) = explicit_role {
            r.to_string()
        } else if flow == "labels" {
            let conn = self.conn();
            let members: Vec<(i64, String)> = conn
                .prepare(
                    "SELECT m.id, m.label FROM members m
                     WHERE m.room_id = ?1 AND m.status != 'removed' ORDER BY m.id",
                )?
                .query_map([rid], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            let mut label_stmt = conn.prepare(
                "SELECT l.name FROM member_labels ml JOIN labels l ON l.id = ml.label_id
                 WHERE ml.member_id = ?1 ORDER BY l.builtin DESC, l.id ASC",
            )?;
            let mut design_member: Option<String> = None;
            'find_design: for (mid, mlabel) in &members {
                let names: Vec<String> = label_stmt
                    .query_map([mid], |r| r.get(0))?
                    .collect::<Result<_, _>>()?;
                for name in names {
                    if text::same_name(&name, "Design") {
                        design_member = Some(mlabel.clone());
                        break 'find_design;
                    }
                }
            }
            if let Some(label) = design_member {
                label
            } else if let Some(master_id) = master_member_id
                && let Some((_, master_label)) = members.iter().find(|(mid, _)| *mid == master_id)
            {
                master_label.clone()
            } else if members.len() == 1 {
                members[0].1.clone()
            } else {
                DEFAULT_CANVAS_ROLE.to_string()
            }
        } else {
            DEFAULT_CANVAS_ROLE.to_string()
        };
        let dir = match self.project_folder(rid)? {
            Some(f) => canvas_dir_name(&f),
            None => CANVAS_DIR,
        };
        let place = match selector.map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => format!("{dir}/{page}/{file}, {s}"),
            None => format!("{dir}/{page}/{file}"),
        };
        self.post_user(
            code,
            &format!("@{} [{place}] {comment}", target.replace(' ', "")),
        )
    }
}

#[cfg(test)]
mod tests;
