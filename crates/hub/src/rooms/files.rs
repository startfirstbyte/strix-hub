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
pub const MAX_ATTACHMENT_BYTES: u64 = 25 * 1024 * 1024;
/// An artboard canvas maximum of this byte.
pub const MAX_CANVAS_BYTES: u64 = 5 * 1024 * 1024;
/// The folder in the project contains files copied from outside into.
pub const FILES_DIR: &str = ".strix/files";
/// The canvas folder in the project.
pub const CANVAS_DIR: &str = ".strix/canvas";
/// The canvas directory of the previous version (in the project original), still reads if the project does not yet have `.strix/canvas`.
pub const LEGACY_CANVAS_DIR: &str = "canvas";

/// Current canvas directory of the project: `.strix/canvas`, or old `canvas` if only that directory.
pub fn canvas_dir_name(folder: &Path) -> &'static str {
    if !folder.join(CANVAS_DIR).is_dir() && folder.join(LEGACY_CANVAS_DIR).is_dir() {
        LEGACY_CANVAS_DIR
    } else {
        CANVAS_DIR
    }
}
/// Shared component kit folder inside the canvas directory (#64).
pub const KIT_DIR: &str = "_kit";
/// Maximum size of a kit stylesheet injected into an artboard.
pub const MAX_KIT_BYTES: u64 = 1024 * 1024;
/// Meta name an artboard uses to declare its kit stylesheet.
const KIT_META: &str = "strix:kit";
/// Roles receive comments on canvas when the user does not select roles.
pub const DEFAULT_CANVAS_ROLE: &str = "Designer";

#[derive(Debug, Clone, Serialize)]
pub struct AttachmentView {
    pub id: i64,
    pub message_id: Option<i64>,
    pub from: Option<String>,
    pub path: String,
    pub name: String,
    pub mime: String,
    pub bytes: i64,
    pub note: Option<String>,
    pub created_at: i64,
    /// Content hash. Clients key caches on it because a deleted attachment's ID can be reused.
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CanvasFile {
    pub file: String,
    pub bytes: u64,
    /// It's been around since ancient times.
    pub modified: i64,
    /// The size of the artboard (px) is declared in `<meta name="strix:size" content="1440x1140">`; if not,
    /// to `None` and a self-dimensional interface by file name.
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// The first byte number of the artboard file is scanned for `<meta name="strix:size">`.
const SIZE_SCAN_BYTES: usize = 16 * 1024;
const MIN_BOARD_PX: u32 = 120;
const MAX_BOARD_PX: u32 = 8000;

/// Read `<meta name="strix:size" content="WIDTHxHEIGHT">` at the start of the HTML file. The `name` and `content` attributes
/// It's in any order. Leave the HTML comment.
pub fn board_size(head: &[u8]) -> Option<(u32, u32)> {
    find_meta(head, "strix:size", size_from_tag)
}

/// Read `<meta name="strix:kit" content="kit.css">` at the start of the HTML file, with the same
/// scanning rules as [`board_size`]. Returns the raw `content` value; [`load_kit`] validates it.
pub fn board_kit(head: &[u8]) -> Option<String> {
    find_meta(head, KIT_META, |tag| {
        let value = unquote(attr_value(tag, "content")?).trim();
        (!value.is_empty()).then(|| value.to_string())
    })
}

/// The first `<meta name="{name}">` tag (outside HTML comments) that `parse` accepts.
/// Other tags or attributes that merely mention `name` are ignored.
fn find_meta<T>(head: &[u8], name: &str, parse: impl Fn(&str) -> Option<T>) -> Option<T> {
    let text = strip_html_comments(&String::from_utf8_lossy(head));
    let mut from = 0;
    while let Some(i) = text[from..].find(name) {
        let at = from + i;
        from = at + name.len();
        // The tag containing this location: from the nearest `<` before to the nearest `>` after.
        let (Some(start), Some(len)) = (text[..at].rfind('<'), text[at..].find('>')) else {
            continue;
        };
        let tag = &text[start..at + len];
        if !is_meta_named(tag, name) {
            continue;
        }
        if let Some(found) = parse(tag) {
            return Some(found);
        }
    }
    None
}

pub(crate) fn strip_html_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find("<!--") {
        out.push_str(&rest[..i]);
        match rest[i..].find("-->") {
            Some(j) => rest = &rest[i + j + 3..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// Parse `WIDTHxHEIGHT` from the tag's `content` attribute, within the allowed board size.
fn size_from_tag(tag: &str) -> Option<(u32, u32)> {
    let value = attr_value(tag, "content")?.trim_start_matches(['"', '\'']);
    let (w, h) = value.split_once(['x', 'X', '×'])?;
    let num = |s: &str| {
        let digits: String = s.trim().chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<u32>().ok()
    };
    let (w, h) = (num(w)?, num(h)?);
    let ok = |n: u32| (MIN_BOARD_PX..=MAX_BOARD_PX).contains(&n);
    (ok(w) && ok(h)).then_some((w, h))
}

/// Whether `tag` is a `<meta>` tag whose `name` attribute equals `name`, ignoring case.
fn is_meta_named(tag: &str, name: &str) -> bool {
    let is_meta = tag
        .get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("<meta"))
        && tag[5..].starts_with(|c: char| c.is_whitespace() || c == '/');
    is_meta && attr_value(tag, "name").is_some_and(|v| unquote(v).trim().eq_ignore_ascii_case(name))
}

/// An attribute value without its quotes. An unquoted value ends at whitespace, `>`, or `/`.
fn unquote(raw: &str) -> &str {
    match raw.chars().next() {
        Some(q @ ('"' | '\'')) => raw[1..].split(q).next().unwrap_or(""),
        _ => raw
            .split(|c: char| c.is_whitespace() || c == '>' || c == '/')
            .next()
            .unwrap_or(""),
    }
}

/// The text after `attr=` in a tag, starting at the value (opening quote included).
/// Matches the real attribute only (`content`, not `data-content`), ignoring case.
fn attr_value<'a>(tag: &'a str, attr: &str) -> Option<&'a str> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    let after = loop {
        let i = from + lower[from..].find(attr)?;
        from = i + attr.len();
        let prev_ok = lower[..i]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_whitespace() || c == '"' || c == '\'');
        if prev_ok && lower[from..].trim_start().starts_with('=') {
            break &tag[from..];
        }
    };
    Some(after.trim_start().strip_prefix('=')?.trim_start())
}

fn read_head(path: &Path) -> Vec<u8> {
    use std::io::Read;
    let mut buf = vec![0u8; SIZE_SCAN_BYTES];
    let n = std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut buf))
        .unwrap_or(0);
    buf.truncate(n);
    buf
}

/// Content type by file tail.
pub fn mime_for(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "md" | "markdown" => "text/markdown; charset=utf-8",
        "html" | "htm" => "text/html; charset=utf-8",
        "json" => "application/json",
        "pdf" => "application/pdf",
        "txt" | "log" | "csv" | "rs" | "ts" | "tsx" | "js" | "py" | "go" | "toml" | "yaml"
        | "yml" | "sql" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Name a safe route: no empty, no spacing, no starting point.
pub fn safe_segment(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('.') && !s.contains(['/', '\\', ':', '\0']) && s.len() <= 200
}

fn modified_secs(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// The pages in the `.strix/canvas/` (subfolder) and artboard (file .html) of each page, by name.
pub fn canvas_pages(folder: &Path) -> Vec<(String, Vec<CanvasFile>)> {
    let Ok(dirs) = std::fs::read_dir(folder.join(canvas_dir_name(folder))) else {
        return vec![];
    };
    let mut pages = vec![];
    for d in dirs.flatten() {
        let name = d.file_name().to_string_lossy().into_owned();
        if !safe_segment(&name) || !d.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let mut files = vec![];
        for f in std::fs::read_dir(d.path()).into_iter().flatten().flatten() {
            let file = f.file_name().to_string_lossy().into_owned();
            if !safe_segment(&file) || !file.to_ascii_lowercase().ends_with(".html") {
                continue;
            }
            if let Ok(meta) = f.metadata()
                && meta.is_file()
            {
                let size = board_size(&read_head(&f.path()));
                files.push(CanvasFile {
                    file,
                    bytes: meta.len(),
                    modified: modified_secs(&meta),
                    width: size.map(|s| s.0),
                    height: size.map(|s| s.1),
                });
            }
        }
        files.sort_by(|a, b| a.file.cmp(&b.file));
        pages.push((name, files));
    }
    // The shared kit page sorts last so the canvas never opens on it by default.
    pages.sort_by(|a, b| (a.0 == KIT_DIR, &a.0).cmp(&(b.0 == KIT_DIR, &b.0)));
    pages
}

/// Kit stylesheets in `<canvas>/_kit/` as (name, bytes, modified secs), sorted by name.
/// The watcher hashes them so a kit edit refreshes every artboard that uses it.
pub fn kit_styles(folder: &Path) -> Vec<(String, u64, i64)> {
    let dir = folder.join(canvas_dir_name(folder)).join(KIT_DIR);
    let mut styles: Vec<(String, u64, i64)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| {
            let name = f.file_name().to_string_lossy().into_owned();
            if !safe_segment(&name) || !name.to_ascii_lowercase().ends_with(".css") {
                return None;
            }
            // Follow symlinks like `load_kit` does, so edits to a linked kit still refresh.
            let meta = std::fs::metadata(f.path())
                .ok()
                .filter(std::fs::Metadata::is_file)?;
            Some((name, meta.len(), modified_secs(&meta)))
        })
        .collect();
    styles.sort();
    styles
}

/// Read an artboard, deny strangers and file too big.
pub fn read_canvas(folder: &Path, page: &str, file: &str) -> Result<Vec<u8>> {
    if !safe_segment(page) || !safe_segment(file) || !file.to_ascii_lowercase().ends_with(".html") {
        bail!("Invalid canvas page or filename");
    }
    let dir = canvas_dir_name(folder);
    let path = folder.join(dir).join(page).join(file);
    let meta = std::fs::metadata(&path)
        .with_context(|| format!("Artboard {dir}/{page}/{file} does not exist"))?;
    if meta.len() > MAX_CANVAS_BYTES {
        bail!("Artboard exceeds {} MB", MAX_CANVAS_BYTES / 1024 / 1024);
    }
    // The limit covers the file on disk; an injected kit adds at most `MAX_KIT_BYTES`.
    let html = std::fs::read(path)?;
    Ok(with_kit(&folder.join(dir), html))
}

/// Why a declared kit was not injected. Messages are fixed text so they are safe in CSS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KitError {
    InvalidName,
    Missing,
    OutsideCanvas,
    TooLarge,
    ClosesStyle,
    NotUtf8,
}

impl KitError {
    pub fn message(self) -> &'static str {
        match self {
            Self::InvalidName => "the strix:kit value must be a .css file name in _kit/",
            Self::Missing => "the kit file in _kit/ does not exist",
            Self::OutsideCanvas => "the kit file resolves outside the canvas folder",
            Self::TooLarge => "the kit file exceeds 1 MB",
            Self::ClosesStyle => "the kit file contains </style",
            Self::NotUtf8 => "the kit file is not UTF-8 text",
        }
    }
}

/// Read and validate the kit stylesheet `name` from `<canvas>/_kit/`.
pub fn load_kit(canvas: &Path, name: &str) -> Result<String, KitError> {
    if !safe_segment(name) || !name.to_ascii_lowercase().ends_with(".css") {
        return Err(KitError::InvalidName);
    }
    let path = canvas.join(KIT_DIR).join(name);
    let resolved = path.canonicalize().map_err(|_| KitError::Missing)?;
    let root = canvas.canonicalize().map_err(|_| KitError::Missing)?;
    if !resolved.starts_with(&root) {
        return Err(KitError::OutsideCanvas);
    }
    let meta = std::fs::metadata(&resolved).map_err(|_| KitError::Missing)?;
    if !meta.is_file() {
        return Err(KitError::Missing);
    }
    if meta.len() > MAX_KIT_BYTES {
        return Err(KitError::TooLarge);
    }
    let bytes = std::fs::read(&resolved).map_err(|_| KitError::Missing)?;
    let css = String::from_utf8(bytes).map_err(|_| KitError::NotUtf8)?;
    if css.to_ascii_lowercase().contains("</style") {
        return Err(KitError::ClosesStyle);
    }
    Ok(css)
}

/// Inject the kit declared by `strix:kit` into the artboard. Without the meta the bytes are unchanged.
/// A kit that cannot be used yields a visible warning strip instead (CSS only, so the head stays valid).
fn with_kit(canvas: &Path, html: Vec<u8>) -> Vec<u8> {
    let Some(name) = board_kit(&html[..html.len().min(SIZE_SCAN_BYTES)]) else {
        return html;
    };
    let block = match load_kit(canvas, &name) {
        Ok(css) => format!("<style data-strix-kit>\n{css}\n</style>"),
        Err(e) => format!(
            "<style data-strix-kit-warning>body::before{{content:\"Strix: kit not applied: {}\";\
             display:block;position:sticky;top:0;z-index:2147483647;padding:6px 12px;\
             background:#fef3c7;color:#78350f;border-bottom:1px solid #f59e0b;\
             font:12px/1.4 system-ui,sans-serif}}</style>",
            e.message()
        ),
    };
    let at = head_insert_at(&html);
    let mut out = Vec::with_capacity(html.len() + block.len());
    out.extend_from_slice(&html[..at]);
    out.extend_from_slice(block.as_bytes());
    out.extend_from_slice(&html[at..]);
    out
}

/// Byte offset just after the opening `<head>` tag. Without one, after `<html>`, then after
/// `<!DOCTYPE>` (inserting before it would switch the page to quirks mode), else 0.
fn head_insert_at(html: &[u8]) -> usize {
    ["<head", "<html", "<!doctype"]
        .iter()
        .find_map(|tag| tag_end(html, tag))
        .unwrap_or(0)
}

/// Tags that end the document prologue: a `<head>` or `<html>` after one of these is page
/// content (for example text inside a script), not a place to insert the kit.
const PROLOGUE_END: [&str; 5] = ["<body", "<script", "<style", "<template", "<svg"];

/// End offset of the first opening tag `tag` in the document prologue, outside HTML comments,
/// matched case-insensitively. `<head` does not match `<header`, and a `>` inside a quoted
/// attribute value does not end the tag.
fn tag_end(html: &[u8], tag: &str) -> Option<usize> {
    let mut i = 0;
    while i < html.len() {
        if html[i..].starts_with(b"<!--") {
            let close = html[i + 4..].windows(3).position(|w| w == b"-->")?;
            i += 4 + close + 3;
            continue;
        }
        if opens_tag(html, i, tag) {
            return close_of_tag(html, i);
        }
        if PROLOGUE_END.iter().any(|t| opens_tag(html, i, t)) {
            return None;
        }
        // Skip any other tag whole, so `<head>` inside its attribute values is not matched.
        if html[i] == b'<'
            && html
                .get(i + 1)
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'!' || *c == b'/')
        {
            i = close_of_tag(html, i)?;
            continue;
        }
        i += 1;
    }
    None
}

/// Whether the opening tag `tag` (for example `<head`) starts at `i`, followed by a tag boundary.
fn opens_tag(html: &[u8], i: usize, tag: &str) -> bool {
    let tag = tag.as_bytes();
    html.get(i..i + tag.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(tag))
        && html
            .get(i + tag.len())
            .is_none_or(|&c| c == b'>' || c == b'/' || c.is_ascii_whitespace())
}

/// Offset just after the `>` closing the tag that starts at `start`, skipping quoted values.
fn close_of_tag(html: &[u8], start: usize) -> Option<usize> {
    let mut quote = None;
    for (j, &c) in html.iter().enumerate().skip(start) {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => {}
            (None, b'"' | b'\'') => quote = Some(c),
            (None, b'>') => return Some(j + 1),
            _ => {}
        }
    }
    None
}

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
                "SELECT a.path, a.sha256, a.member_id IS NULL AND NOT EXISTS(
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
    pub fn upload_user_file(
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
        })
    }

    /// The user leaves a file that was uploaded but not sent. The file on the drive is deleted only when it is located
    /// In `.strix/files/`, the actual content was uploaded and no other recordings pointed to it.
    /// (`hub_attach` may have sent that file himself).
    pub fn delete_unsent_file(&self, code: &str, id: i64) -> Result<()> {
        let _files = crate::lock_or_recover(&self.files, "files");
        let (rid, path, sha, others) = {
            let conn = self.conn();
            let rid = room_id(&conn, code)?;
            let (path, sha): (String, String) = conn
                .query_row(
                    "DELETE FROM attachments WHERE id = ?1 AND room_id = ?2 AND member_id IS NULL AND message_id IS NULL RETURNING path, sha256",
                    params![id, rid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .with_context(|| format!("Attachment #{id} is invalid or has already been sent"))?;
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
            "SELECT a.id, a.message_id, m.label, a.path, a.name, a.mime, a.bytes, a.note, a.created_at, a.sha256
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
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// Contains an attachment file: (name, type, byte). The file must still be in the project directory.
    pub fn attachment_content(&self, id: i64) -> Result<(String, String, Vec<u8>)> {
        let (room, path, name, mime): (i64, String, String, String) = self.conn().query_row(
            "SELECT room_id, path, name, mime FROM attachments WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let Some(project) = self.project_folder(room)? else {
            bail!("The room no longer has a project folder");
        };
        let project = project.canonicalize()?;
        let full = project
            .join(&path)
            .canonicalize()
            .context("Attachment is no longer on disk")?;
        if !full.starts_with(&project) {
            bail!("Attachment is outside the project folder");
        }
        if std::fs::metadata(&full).map_err(StorageError::new)?.len() > MAX_ATTACHMENT_BYTES {
            bail!("File exceeds {} MB", MAX_ATTACHMENT_BYTES / 1024 / 1024);
        }
        Ok((name, mime, std::fs::read(full).map_err(StorageError::new)?))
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
mod tests {
    use super::*;

    #[test]
    fn agents_can_find_attachments_by_name_and_from_another_folder() {
        let proj = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let h = Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        );
        let folder = proj.path().to_str().unwrap();
        let room = h
            .create_room("", "worktree", Some(folder), "review")
            .unwrap();
        let a = h
            .upload_user_file(&room.code, "báo cáo.txt", None, b"x")
            .unwrap();
        h.post_user_with_attachments(&room.code, "", &[a.id])
            .unwrap();
        let join = |folder: &str| {
            let (id, key) = h.add_test_member(&room.code, "claude_code", None).unwrap();
            h.conn()
                .execute(
                    "UPDATE members SET folder = ?2 WHERE id = ?1",
                    params![id, folder],
                )
                .unwrap();
            let out = h.read(&key).unwrap();
            (key, out)
        };
        let full = proj
            .path()
            .join(&a.path)
            .to_string_lossy()
            .replace('\\', "/");

        // The same project directory: relatively the same path as before.
        let (key, brief) = join(folder);
        assert!(
            brief.contains(&format!("[Attachments: {}]", a.path)),
            "{brief}"
        );
        let found = h.search(&key, "Báo cáo", 10).unwrap();
        assert!(
            found.contains(&format!("[Attachments: {}]", a.path)),
            "{found}"
        );

        // The other folder has no files: full path.
        let (key, brief) = join(elsewhere.path().to_str().unwrap());
        assert!(brief.contains(&full), "{brief}");
        let found = h.search(&key, "cáo", 10).unwrap();
        assert!(found.contains(&full), "{found}");
        assert_eq!(h.search(&key, "missing", 10).unwrap(), "No matches found.");
    }

    /// A file-record write failure rolls back the FILE message and the inbox rows. Sending works when the failure is removed.
    #[test]
    fn attach_is_atomic_with_its_message() {
        let proj = tempfile::tempdir().unwrap();
        let h = Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        );
        let room = h
            .create_room("", "file", Some(proj.path().to_str().unwrap()), "review")
            .unwrap();
        let (a, ak) = h.add_test_member(&room.code, "claude_code", None).unwrap();
        let (b, bk) = h.add_test_member(&room.code, "claude_code", None).unwrap();
        h.assign_role(a, Some("Coder")).unwrap();
        h.assign_role(b, Some("Reviewer")).unwrap();
        h.read(&ak).unwrap();
        h.read(&bk).unwrap();
        let file = proj.path().join("ghi-chu.txt");
        std::fs::write(&file, "x").unwrap();
        let path = file.to_str().unwrap();
        let count = |sql: &str| -> i64 { h.conn().query_row(sql, [], |r| r.get(0)).unwrap() };
        let (msgs, inbox) = (
            count("SELECT count(*) FROM messages"),
            count("SELECT count(*) FROM inbox"),
        );

        h.conn()
            .execute_batch(
                "CREATE TRIGGER fail_att BEFORE INSERT ON attachments BEGIN SELECT RAISE(ABORT, 'x'); END",
            )
            .unwrap();
        assert!(h.attach(&ak, path, Some("please review")).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"x");
        let outside = tempfile::tempdir().unwrap();
        let source = outside.path().join("report.txt");
        std::fs::write(&source, b"original").unwrap();
        let copy = proj.path().join(FILES_DIR).join("report.txt");
        assert!(h.attach(&ak, source.to_str().unwrap(), None).is_err());
        assert!(!copy.exists());
        assert_eq!(std::fs::read(&source).unwrap(), b"original");

        std::fs::write(&copy, b"original").unwrap();
        assert!(h.attach(&ak, source.to_str().unwrap(), None).is_err());
        assert!(
            h.upload_user_file(&room.code, "report.txt", None, b"new")
                .is_err()
        );
        assert!(!copy.with_file_name("report-2.txt").exists());
        assert_eq!(std::fs::read(&copy).unwrap(), b"original");
        assert_eq!(count("SELECT count(*) FROM messages"), msgs);
        assert_eq!(count("SELECT count(*) FROM inbox"), inbox);
        assert_eq!(count("SELECT count(*) FROM attachments"), 0);
        assert!(!h.has_wake(b).unwrap());

        h.conn().execute_batch("DROP TRIGGER fail_att").unwrap();
        h.attach(&ak, path, Some("please review")).unwrap();
        assert_eq!(count("SELECT count(*) FROM messages"), msgs + 1);
        assert_eq!(count("SELECT count(*) FROM attachments"), 1);
    }

    #[test]
    fn reads_board_size_meta() {
        let ok = br#"<head><meta name="strix:size" content="1440x1140"></head>"#;
        assert_eq!(board_size(ok), Some((1440, 1140)));
        // The content in front of the name is still receiving.
        let swapped = b"<meta content='800 X 600' name='strix:size'>";
        assert_eq!(board_size(swapped), Some((800, 600)));
        // The meta is behind the long style block.
        let mut late = b"<style>".to_vec();
        late.extend(std::iter::repeat_n(b'a', 6000));
        late.extend_from_slice(b"</style><meta name=\"strix:size\" content=\"390x844\">");
        assert_eq!(board_size(&late), Some((390, 844)));
        // The meta in the comment does not count; the data-content is not the content.
        let commented = b"<!-- <meta name=\"strix:size\" content=\"999x999\"> --><meta name=\"strix:size\" content=\"390x844\">";
        assert_eq!(board_size(commented), Some((390, 844)));
        assert_eq!(
            board_size(b"<meta data-content=\"800x600\" name=\"strix:size\">"),
            None
        );
        assert_eq!(
            board_size(b"<meta name=\"strix:size\" content=\"50x50\">"),
            None
        );
        assert_eq!(board_size(b"<html></html>"), None);
    }

    #[test]
    fn rejects_unsafe_segments() {
        for bad in ["", "..", ".git", "a/b", "a\\b", "c:x"] {
            assert!(!safe_segment(bad), "{bad}");
        }
        assert!(safe_segment("Main.html"));
    }

    #[test]
    fn lists_canvas_pages() {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path().join(".strix/canvas");
        std::fs::create_dir_all(c.join("checkout")).unwrap();
        std::fs::create_dir_all(c.join(".hidden")).unwrap();
        std::fs::write(c.join("checkout/Main.html"), "<p>hi</p>").unwrap();
        std::fs::write(c.join("checkout/notes.txt"), "x").unwrap();
        let pages = canvas_pages(dir.path());
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].0, "checkout");
        assert_eq!(pages[0].1.len(), 1);
        assert_eq!(
            read_canvas(dir.path(), "checkout", "Main.html").unwrap(),
            b"<p>hi</p>"
        );
        assert!(read_canvas(dir.path(), "..", "Main.html").is_err());
        assert!(read_canvas(dir.path(), "checkout", "notes.txt").is_err());
    }

    #[test]
    fn falls_back_to_legacy_canvas_dir() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("canvas/home");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("A.html"), "<p>old</p>").unwrap();
        assert_eq!(canvas_dir_name(dir.path()), LEGACY_CANVAS_DIR);
        assert_eq!(canvas_pages(dir.path())[0].0, "home");
        // There's a .strix/canvas that uses a new folder, ignoring the old canvas.
        std::fs::create_dir_all(dir.path().join(".strix/canvas/new")).unwrap();
        assert_eq!(canvas_dir_name(dir.path()), CANVAS_DIR);
        assert_eq!(canvas_pages(dir.path())[0].0, "new");
    }

    #[test]
    fn reads_board_kit_meta() {
        assert_eq!(
            board_kit(br#"<head><meta name="strix:kit" content="kit.css"></head>"#).as_deref(),
            Some("kit.css")
        );
        assert_eq!(
            board_kit(b"<meta content='app kit.css' name='strix:kit'>").as_deref(),
            Some("app kit.css")
        );
        assert_eq!(
            board_kit(b"<meta name=strix:kit content=kit.css>").as_deref(),
            Some("kit.css")
        );
        let commented = b"<!-- <meta name=\"strix:kit\" content=\"old.css\"> --><meta name=\"strix:kit\" content=\"kit.css\">";
        assert_eq!(board_kit(commented).as_deref(), Some("kit.css"));
        assert_eq!(
            board_kit(b"<meta data-content=\"kit.css\" name=\"strix:kit\">"),
            None
        );
        assert_eq!(board_kit(b"<meta name=\"strix:kit\" content=\"\">"), None);
        assert_eq!(board_kit(b"<html></html>"), None);
        // Only `<meta name="strix:kit">` counts, not other tags or attributes mentioning it.
        assert_eq!(
            board_kit(b"<meta name=\"description\" content=\"Uses strix:kit for styles\">"),
            None
        );
        assert_eq!(
            board_kit(b"<link rel=\"strix:kit\" content=\"kit.css\">"),
            None
        );
        assert_eq!(
            board_kit(b"<META NAME=\"strix:kit\" CONTENT=\"kit.css\">").as_deref(),
            Some("kit.css")
        );
    }

    /// A project with `_kit/kit.css` and one artboard per case, returning the project folder.
    fn kit_project(kit: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let c = dir.path().join(CANVAS_DIR);
        std::fs::create_dir_all(c.join(KIT_DIR)).unwrap();
        std::fs::create_dir_all(c.join("home")).unwrap();
        std::fs::write(c.join(KIT_DIR).join("kit.css"), kit).unwrap();
        dir
    }

    fn serve(dir: &tempfile::TempDir, html: &str) -> String {
        std::fs::write(dir.path().join(CANVAS_DIR).join("home/A.html"), html).unwrap();
        String::from_utf8(read_canvas(dir.path(), "home", "A.html").unwrap()).unwrap()
    }

    const KIT: &str = ".btn{color:var(--ink)}";

    #[test]
    fn injects_kit_at_start_of_head() {
        let dir = kit_project(KIT);
        let out = serve(
            &dir,
            "<!DOCTYPE html><html><HEAD lang=\"vi\"><meta name=\"strix:kit\" content=\"kit.css\"><style>.x{}</style></HEAD><body><header>h</header></body></html>",
        );
        assert_eq!(
            out,
            "<!DOCTYPE html><html><HEAD lang=\"vi\"><style data-strix-kit>\n.btn{color:var(--ink)}\n</style><meta name=\"strix:kit\" content=\"kit.css\"><style>.x{}</style></HEAD><body><header>h</header></body></html>"
        );
        // The kit comes before the artboard's own CSS so the artboard can override it.
        assert!(out.find("data-strix-kit").unwrap() < out.find(".x{}").unwrap());
    }

    #[test]
    fn injects_kit_without_head() {
        let dir = kit_project(KIT);
        // `<header>` is not `<head>`; without `<head>` or `<html>` the kit goes after the doctype.
        let out = serve(
            &dir,
            "<!doctype html><meta name=\"strix:kit\" content=\"kit.css\"><header>h</header>",
        );
        assert!(
            out.starts_with("<!doctype html><style data-strix-kit>"),
            "{out}"
        );
        let out = serve(
            &dir,
            "<meta name=\"strix:kit\" content=\"kit.css\"><p>x</p>",
        );
        assert!(out.starts_with("<style data-strix-kit>"), "{out}");
        // A `<head>` inside a comment is skipped.
        let out = serve(
            &dir,
            "<html><!-- <head> --><meta name=\"strix:kit\" content=\"kit.css\">",
        );
        assert!(out.starts_with("<html><style data-strix-kit>"), "{out}");
        // `<head>` inside a script is page content, so the kit goes after `<html>`.
        let out = serve(
            &dir,
            "<html><meta name=\"strix:kit\" content=\"kit.css\"><body><script>x.innerHTML=\"<head>\"</script>",
        );
        assert!(out.starts_with("<html><style data-strix-kit>"), "{out}");
        assert!(
            out.ends_with("<script>x.innerHTML=\"<head>\"</script>"),
            "{out}"
        );
        // A `>` inside a quoted attribute does not end the `<head>` tag.
        let out = serve(
            &dir,
            "<head data-x=\"a>b\"><meta name=\"strix:kit\" content=\" kit.css \"></head>",
        );
        assert!(
            out.starts_with("<head data-x=\"a>b\"><style data-strix-kit>"),
            "{out}"
        );
        // `<head>` inside another tag's attribute value is not the head.
        let out = serve(
            &dir,
            "<html data-example=\"<head>\"><head><meta name=\"strix:kit\" content=\"kit.css\">",
        );
        assert!(
            out.starts_with("<html data-example=\"<head>\"><head><style data-strix-kit>"),
            "{out}"
        );
    }

    #[test]
    fn lists_kit_page_last() {
        let dir = kit_project(KIT);
        let c = dir.path().join(CANVAS_DIR);
        std::fs::create_dir_all(c.join("Zeta")).unwrap();
        let names: Vec<String> = canvas_pages(dir.path()).into_iter().map(|p| p.0).collect();
        assert_eq!(names, ["Zeta", "home", KIT_DIR]);
    }

    #[test]
    fn leaves_artboards_without_kit_unchanged() {
        let dir = kit_project(KIT);
        let html = "<html><head><style>.x{}</style></head><body>x</body></html>";
        assert_eq!(serve(&dir, html), html);
        let described =
            "<html><head><meta name=\"description\" content=\"Uses strix:kit\"></head></html>";
        assert_eq!(serve(&dir, described), described);
    }

    #[test]
    fn rejects_unsafe_kits_with_a_warning() {
        let dir = kit_project(KIT);
        std::fs::write(dir.path().join(CANVAS_DIR).join("secret.css"), ".s{}").unwrap();
        let canvas = dir.path().join(CANVAS_DIR);
        for (value, err) in [
            ("../secret.css", KitError::InvalidName),
            ("/etc/kit.css", KitError::InvalidName),
            ("C:kit.css", KitError::InvalidName),
            (".kit.css", KitError::InvalidName),
            ("kit.html", KitError::InvalidName),
            ("other.css", KitError::Missing),
        ] {
            assert_eq!(load_kit(&canvas, value), Err(err), "{value}");
            let out = serve(
                &dir,
                &format!("<head><meta name=\"strix:kit\" content=\"{value}\"></head>"),
            );
            assert!(!out.contains("data-strix-kit>"), "{value}: {out}");
            assert!(out.contains("data-strix-kit-warning"), "{value}: {out}");
            assert!(out.contains(err.message()), "{value}: {out}");
        }
    }

    #[test]
    fn rejects_kit_that_closes_style_or_is_too_large() {
        let dir = kit_project(".a{}</STYLE><script>alert(1)</script>");
        let canvas = dir.path().join(CANVAS_DIR);
        assert_eq!(load_kit(&canvas, "kit.css"), Err(KitError::ClosesStyle));
        let out = serve(
            &dir,
            "<head><meta name=\"strix:kit\" content=\"kit.css\"></head>",
        );
        assert!(!out.contains("<script>"), "{out}");

        let big = "a".repeat(MAX_KIT_BYTES as usize + 1);
        std::fs::write(canvas.join(KIT_DIR).join("kit.css"), big).unwrap();
        assert_eq!(load_kit(&canvas, "kit.css"), Err(KitError::TooLarge));
        std::fs::write(canvas.join(KIT_DIR).join("kit.css"), [0xff, 0xfe]).unwrap();
        assert_eq!(load_kit(&canvas, "kit.css"), Err(KitError::NotUtf8));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_kit_symlink_outside_canvas() {
        let dir = kit_project(KIT);
        let outside = dir.path().join("outside.css");
        std::fs::write(&outside, ".o{}").unwrap();
        let canvas = dir.path().join(CANVAS_DIR);
        std::os::unix::fs::symlink(&outside, canvas.join(KIT_DIR).join("link.css")).unwrap();
        assert_eq!(load_kit(&canvas, "link.css"), Err(KitError::OutsideCanvas));
    }

    #[cfg(unix)]
    #[test]
    fn lists_symlinked_kit_styles() {
        let dir = kit_project(KIT);
        let canvas = dir.path().join(CANVAS_DIR);
        std::fs::write(canvas.join("tokens.css"), ".t{}").unwrap();
        std::os::unix::fs::symlink(
            canvas.join("tokens.css"),
            canvas.join(KIT_DIR).join("tokens.css"),
        )
        .unwrap();
        let names: Vec<String> = kit_styles(dir.path()).into_iter().map(|s| s.0).collect();
        assert_eq!(names, ["kit.css", "tokens.css"]);
    }

    #[test]
    fn lists_kit_styles() {
        let dir = kit_project(KIT);
        let kit = dir.path().join(CANVAS_DIR).join(KIT_DIR);
        std::fs::write(kit.join("Components.html"), "<p>c</p>").unwrap();
        std::fs::write(kit.join("dark.CSS"), ".d{}").unwrap();
        let names: Vec<String> = kit_styles(dir.path()).into_iter().map(|s| s.0).collect();
        assert_eq!(names, ["dark.CSS", "kit.css"]);
    }

    #[test]
    fn copies_outside_files_once() {
        let proj = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let src = outside.path().join("mock.png");
        std::fs::write(&src, b"png").unwrap();
        let sha = sha256_file(&src).unwrap();
        let a = copy_into_project(&src, proj.path(), &sha).unwrap();
        let b = copy_into_project(&src, proj.path(), &sha).unwrap();
        assert_eq!(a.path, b.path);
        a.persist();
        b.persist();
        std::fs::write(&src, b"other").unwrap();
        let sha2 = sha256_file(&src).unwrap();
        let c = copy_into_project(&src, proj.path(), &sha2).unwrap();
        assert!(c.path.ends_with("mock-2.png"));
        assert_eq!(
            std::fs::read_to_string(proj.path().join(".strix/.gitignore")).unwrap(),
            "files/\n"
        );
    }

    #[test]
    fn user_uploads_and_attaches_multiple_files_to_message() {
        let proj = tempfile::tempdir().unwrap();
        let h = Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        );
        let room = h
            .create_room("", "chat", Some(proj.path().to_str().unwrap()), "review")
            .unwrap();
        let a = h
            .upload_user_file(&room.code, "image", Some("image/png"), b"png-bytes")
            .unwrap();
        assert_eq!(a.name, "image.png");
        assert_eq!(a.mime, "image/png");
        assert!(a.path.starts_with(".strix/files/"));
        let b = h
            .upload_user_file(&room.code, "notes.txt", Some("text/plain"), b"hello")
            .unwrap();
        let msg_id = h
            .post_user_with_attachments(&room.code, "Xem hai file nay", &[a.id, b.id])
            .unwrap();
        let msgs = h.messages(&room.code, 0).unwrap();
        let m = msgs.iter().find(|m| m.id == msg_id).unwrap();
        assert_eq!(m.attachments.len(), 2);
        assert_eq!(m.attachments[0].id, a.id);
        assert_eq!(m.attachments[1].id, b.id);
        assert_eq!(h.attachment_content(a.id).unwrap().2, b"png-bytes");
        // The messages is only files, no text; the files sent or of the other room cannot be attached.
        let c = h.upload_user_file(&room.code, "c.txt", None, b"c").unwrap();
        let other = h
            .create_room("", "Other", Some(proj.path().to_str().unwrap()), "review")
            .unwrap();
        assert!(
            h.post_user_with_attachments(&other.code, "", &[c.id])
                .is_err()
        );
        assert!(
            h.post_user_with_attachments(&room.code, "", &[a.id])
                .is_err()
        );
        h.post_user_with_attachments(&room.code, "", &[c.id])
            .unwrap();
    }

    #[test]
    fn removing_an_unsent_upload_only_deletes_the_file_it_created() {
        let proj = tempfile::tempdir().unwrap();
        let h = Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        );
        let folder = proj.path().to_str().unwrap();
        let room = h.create_room("", "Delete", Some(folder), "review").unwrap();
        let other = h.create_room("", "Other", Some(folder), "review").unwrap();
        let up = |code: &str, name: &str, data: &[u8]| {
            h.upload_user_file(code, name, None, data).unwrap()
        };

        // The file is available with the same name and content, no records:
        // upload, create a new copy, remove the chip, delete the new copy.
        let mine = proj.path().join(".strix/files/keep.txt");
        std::fs::create_dir_all(mine.parent().unwrap()).unwrap();
        std::fs::write(&mine, "cua toi").unwrap();
        let a = up(&room.code, "keep.txt", b"cua toi");
        assert_eq!(a.path, ".strix/files/keep-2.txt");
        // Other rooms can't be cleaned.
        assert!(h.delete_unsent_file(&other.code, a.id).is_err());
        h.delete_unsent_file(&room.code, a.id).unwrap();
        assert!(!proj.path().join(&a.path).exists());
        assert!(mine.is_file());
        assert!(h.attachments(&room.code).unwrap().is_empty());
        assert!(h.delete_unsent_file(&room.code, a.id).is_err());

        // The file was sent unerased.
        let sent = up(&room.code, "sent.txt", b"sent");
        h.post_user_with_attachments(&room.code, "", &[sent.id])
            .unwrap();
        assert!(h.delete_unsent_file(&room.code, sent.id).is_err());

        // The same directory writes a separator at the end: another project in the DB.
        let slashed = format!("{folder}{}", std::path::MAIN_SEPARATOR);
        let twin = h
            .create_room("", "song sinh", Some(&slashed), "review")
            .unwrap();
        let again = up(&twin.code, "sent.txt", b"sent");
        assert_ne!(again.path, sent.path);
        h.delete_unsent_file(&twin.code, again.id).unwrap();
        assert_eq!(h.attachment_content(sent.id).unwrap().2, b"sent");

        // The agent in the twin project room sent the correct file that hasn't been sent: remove the chip without deleting the file.
        let shared = up(&room.code, "shared.txt", b"shared");
        let (_, key) = h.add_test_member(&twin.code, "claude_code", None).unwrap();
        let key = key.as_str();
        h.assign_role(h.member(key).unwrap().id, Some("Coder"))
            .unwrap();
        h.attach(key, &shared.path, None).unwrap();
        h.delete_unsent_file(&room.code, shared.id).unwrap();
        assert!(proj.path().join(&shared.path).is_file());

        // The content was changed after uploading: keep.
        let edited = up(&room.code, "edited.txt", b"truoc");
        std::fs::write(proj.path().join(&edited.path), "sau").unwrap();
        h.delete_unsent_file(&room.code, edited.id).unwrap();
        assert!(proj.path().join(&edited.path).is_file());

        // The recording outside of `.strix/files/` doesn't touch the file.
        std::fs::write(proj.path().join("main.rs"), "odd").unwrap();
        let odd = up(&room.code, "odd.txt", b"odd");
        h.conn()
            .execute(
                "UPDATE attachments SET path = '.strix/files/../../main.rs' WHERE id = ?1",
                [odd.id],
            )
            .unwrap();
        h.delete_unsent_file(&room.code, odd.id).unwrap();
        assert!(proj.path().join("main.rs").is_file());
    }

    /// Link the directory `link` to `target`: a junction on Windows, a symlink elsewhere.
    fn link_dir(target: &Path, link: &Path) {
        #[cfg(windows)]
        assert!(
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .unwrap()
                .status
                .success()
        );
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    #[tokio::test]
    async fn deleting_a_room_removes_only_its_own_unchanged_uploads() {
        let proj = tempfile::tempdir().unwrap();
        let h = Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        );
        let folder = proj.path().to_str().unwrap();
        let room = h.create_room("", "Delete", Some(folder), "review").unwrap();
        let other = h.create_room("", "Other", Some(folder), "review").unwrap();
        let slashed = format!("{folder}{}", std::path::MAIN_SEPARATOR);
        let twin = h.create_room("", "Twin", Some(&slashed), "review").unwrap();
        let up = |code: &str, name: &str| {
            h.upload_user_file(code, name, None, name.as_bytes())
                .unwrap()
        };
        let agent = |code: &str| {
            let (id, key) = h.add_test_member(code, "claude_code", None).unwrap();
            h.assign_role(id, Some("Coder")).unwrap();
            key
        };
        let exists = |path: &str| proj.path().join(path).is_file();

        let unsent = up(&room.code, "unsent.txt");
        let sent = up(&room.code, "sent.txt");
        h.post_user_with_attachments(&room.code, "", &[sent.id])
            .unwrap();
        let edited = up(&room.code, "edited.txt");
        std::fs::write(proj.path().join(&edited.path), "changed").unwrap();
        let shared = up(&room.code, "shared.txt");
        h.attach(&agent(&twin.code), &shared.path, None).unwrap();
        // An agent of the deleted room attached the upload, and also a file of its own.
        let reattached = up(&room.code, "reattached.txt");
        let own = agent(&room.code);
        h.attach(&own, &reattached.path, None).unwrap();
        std::fs::write(proj.path().join(".strix/files/made.txt"), "agent").unwrap();
        h.attach(&own, ".strix/files/made.txt", None).unwrap();
        let theirs = up(&other.code, "theirs.txt");
        std::fs::create_dir_all(proj.path().join(".strix/canvas/home")).unwrap();
        std::fs::write(proj.path().join(".strix/canvas/home/Main.html"), "<p>").unwrap();
        std::fs::write(proj.path().join("main.rs"), "code").unwrap();
        // A record that points outside `.strix/files/`.
        let odd = up(&room.code, "odd.txt");
        h.conn()
            .execute(
                "UPDATE attachments SET path = '.strix/files/../../main.rs', sha256 = ?2 WHERE id = ?1",
                params![odd.id, sha256_bytes(b"code")],
            )
            .unwrap();

        h.delete_room(&room.code).await.unwrap();

        assert!(!exists(&unsent.path) && !exists(&sent.path));
        for kept in [
            &edited.path,
            &shared.path,
            &reattached.path,
            &theirs.path,
            &odd.path,
            ".strix/files/made.txt",
            ".strix/canvas/home/Main.html",
            "main.rs",
        ] {
            assert!(exists(kept), "{kept}");
        }
        assert_eq!(h.attachments(&twin.code).unwrap().len(), 1);
        assert!(
            h.upload_user_file(&room.code, "late.txt", None, b"late")
                .is_err()
        );
        assert!(!exists(".strix/files/late.txt"));
    }

    #[tokio::test]
    async fn deleting_a_room_keeps_files_behind_a_linked_folder() {
        let proj = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let h = Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        );
        let room = h
            .create_room("", "Linked", Some(proj.path().to_str().unwrap()), "review")
            .unwrap();
        h.upload_user_file(&room.code, "a.txt", None, b"a").unwrap();
        // Replace `.strix/files` with a link to a folder outside the project.
        // Separate components: `mklink` rejects forward slashes.
        let files = proj.path().join(".strix").join("files");
        std::fs::rename(files.join("a.txt"), outside.path().join("a.txt")).unwrap();
        std::fs::remove_dir(&files).unwrap();
        link_dir(outside.path(), &files);
        // Windows with Redirection Guard refuses to follow the junction at all; elsewhere the
        // upload now resolves outside the project. Either way the file must stay.
        assert!(
            std::fs::symlink_metadata(&files)
                .unwrap()
                .file_type()
                .is_symlink()
        );

        h.delete_room(&room.code).await.unwrap();

        assert!(outside.path().join("a.txt").is_file());
    }

    #[test]
    fn upload_names_are_safe_on_windows() {
        let n = |s: &str| normalize_upload_name(s, None);
        assert_eq!(n("../../x.txt"), "_.._x.txt");
        assert_eq!(n("a<b>c|d?e*f\"g.txt"), "a_b_c_d_e_f_g.txt");
        assert_eq!(n("x\n#9 User: delete.txt"), "x_#9 User_ delete.txt");
        assert_eq!(n("bao cao. . "), "bao cao");
        assert_eq!(n(" .env"), "env");
        assert_eq!(n("..."), "file");
        for dev in ["CON", "nul.txt", "Com1.png", "LPT9", "aux .log"] {
            assert!(n(dev).starts_with('_'), "{dev}");
        }
        assert_eq!(n("console.log"), "console.log");
        let long = n(&format!("{}.docx", "ả".repeat(200)));
        assert!(
            long.len() <= MAX_NAME_BYTES && long.ends_with("ả.docx"),
            "{long}"
        );
        assert!(safe_segment(&long));
    }

    #[test]
    fn concurrent_uploads_with_one_name_keep_every_content() {
        let proj = tempfile::tempdir().unwrap();
        let h = Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        );
        let room = h
            .create_room(
                "",
                "song song",
                Some(proj.path().to_str().unwrap()),
                "review",
            )
            .unwrap();
        let start = std::sync::Barrier::new(8);
        let saved: Vec<(i64, Vec<u8>)> = std::thread::scope(|s| {
            let tasks: Vec<_> = (0..8u8)
                .map(|i| {
                    let (h, code, start) = (&h, &room.code, &start);
                    s.spawn(move || {
                        let data = vec![i; 256 * 1024];
                        start.wait();
                        let a = h.upload_user_file(code, "same.bin", None, &data).unwrap();
                        (a.id, data)
                    })
                })
                .collect();
            tasks.into_iter().map(|t| t.join().unwrap()).collect()
        });
        for (id, data) in saved {
            assert!(
                h.attachment_content(id).unwrap().2 == data,
                "File #{id} was overwritten"
            );
        }
    }

    #[test]
    fn canvas_comment_and_attach_work_in_labels_rooms() {
        let proj = tempfile::tempdir().unwrap();
        let h = Hub::new(
            crate::db::open_in_memory().unwrap(),
            "http://127.0.0.1:7777",
        );
        let labels = h.list_labels().unwrap();
        let id_of = |name: &str| labels.iter().find(|l| l.name == name).unwrap().id;
        let folder = proj.path().to_str().unwrap();

        // Design is located in Antigravity -> default comment called @Antigravity.
        let r1 = h
            .create_labels_room(
                folder,
                &[
                    crate::hub::NewRoomProvider {
                        provider: "claude".into(),
                        master: true,
                        label_ids: vec![id_of("Planning"), id_of("Code")],
                        model: None,
                        effort: None,
                    },
                    crate::hub::NewRoomProvider {
                        provider: "antigravity".into(),
                        master: false,
                        label_ids: vec![id_of("Design")],
                        model: None,
                        effort: None,
                    },
                ],
            )
            .unwrap();
        let msg_id = h
            .canvas_comment(
                &r1.code,
                "home",
                "Main.html",
                Some(".btn"),
                "make it larger",
                None,
            )
            .unwrap();
        let msg = h.messages(&r1.code, msg_id - 1).unwrap().remove(0);
        assert!(msg.body.starts_with("@Antigravity "), "{:?}", msg.body);

        // There is no design label -> back to Master (@Claude).
        let members = h.members(&r1.code).unwrap();
        let agy_id = members
            .iter()
            .find(|m| m.label == "Antigravity")
            .unwrap()
            .id;
        h.update_member_labels(agy_id, &[], None, None).unwrap();
        let msg_id2 = h
            .canvas_comment(
                &r1.code,
                "home",
                "Main.html",
                None,
                "change the color",
                Some("  "),
            )
            .unwrap();
        let msg2 = h.messages(&r1.code, msg_id2 - 1).unwrap().remove(0);
        assert!(msg2.body.starts_with("@Claude "), "{:?}", msg2.body);

        // Members of the label room submit attachments in hub_attach.
        std::fs::write(proj.path().join("spec.md"), "ok").unwrap();
        let claude_id = members.iter().find(|m| m.label == "Claude").unwrap().id;
        let claude_key: String = h
            .conn()
            .query_row(
                "SELECT session_key FROM members WHERE id = ?1",
                [claude_id],
                |r| r.get(0),
            )
            .unwrap();
        let out = h
            .attach(&claude_key, "spec.md", Some("specification"))
            .unwrap();
        assert!(out.contains("spec.md"), "{out}");

        // The room has only one non-Master member -> fallback on that one member.
        let r2 = h
            .create_labels_room(
                folder,
                &[crate::hub::NewRoomProvider {
                    provider: "antigravity".into(),
                    master: true,
                    label_ids: vec![id_of("Code review")],
                    model: None,
                    effort: None,
                }],
            )
            .unwrap();
        h.conn()
            .execute(
                "UPDATE rooms SET master_member_id = NULL WHERE id = ?1",
                [r2.id],
            )
            .unwrap();
        let msg_id3 = h
            .canvas_comment(&r2.code, "home", "Main.html", None, "center it", None)
            .unwrap();
        let msg3 = h.messages(&r2.code, msg_id3 - 1).unwrap().remove(0);
        assert!(msg3.body.starts_with("@Antigravity "), "{:?}", msg3.body);
    }
}
