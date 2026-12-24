use std::hash::{DefaultHasher, Hash, Hasher};

use super::*;

/// Current canvas directory of the project: `.strix/canvas`, or old `canvas` if only that directory.
pub(crate) fn canvas_dir_name(folder: &Path) -> &'static str {
    if !folder.join(CANVAS_DIR).is_dir() && folder.join(LEGACY_CANVAS_DIR).is_dir() {
        LEGACY_CANVAS_DIR
    } else {
        CANVAS_DIR
    }
}
/// Shared component kit folder inside the canvas directory (#64).
pub(crate) const KIT_DIR: &str = "_kit";
/// Maximum size of a kit stylesheet injected into an artboard.
pub(crate) const MAX_KIT_BYTES: u64 = 1024 * 1024;
/// Meta name an artboard uses to declare its kit stylesheet.
pub(super) const KIT_META: &str = "strix:kit";
/// Longest topic group name, in characters.
pub(super) const MAX_GROUP_CHARS: usize = 60;

#[derive(Debug, Clone, Serialize)]
pub(crate) struct CanvasFile {
    pub(crate) file: String,
    pub(crate) bytes: u64,
    /// It's been around since ancient times.
    pub(crate) modified: i64,
    /// The size of the artboard (px) is declared in `<meta name="strix:size" content="1440x1140">`; if not,
    /// to `None` and a self-dimensional interface by file name.
    pub(crate) width: Option<u32>,
    pub(crate) height: Option<u32>,
    /// Topic group declared in `<meta name="strix:group" content="Header">`.
    pub(crate) group: Option<String>,
}

/// The first byte number of the artboard file is scanned for `<meta name="strix:size">`.
pub(super) const SIZE_SCAN_BYTES: usize = 16 * 1024;
pub(super) const MIN_BOARD_PX: u32 = 120;
pub(super) const MAX_BOARD_PX: u32 = 8000;

/// Read `<meta name="strix:size" content="WIDTHxHEIGHT">` at the start of the HTML file. The `name` and `content` attributes
/// It's in any order. Leave the HTML comment.
pub(crate) fn board_size(head: &[u8]) -> Option<(u32, u32)> {
    find_meta(head, "strix:size", size_from_tag)
}

/// Read `<meta name="strix:kit" content="kit.css">` at the start of the HTML file, with the same
/// scanning rules as [`board_size`]. Returns the raw `content` value; [`load_kit`] validates it.
pub(crate) fn board_kit(head: &[u8]) -> Option<String> {
    find_meta(head, KIT_META, |tag| {
        let value = unquote(attr_value(tag, "content")?).trim();
        (!value.is_empty()).then(|| value.to_string())
    })
}

/// Read `<meta name="strix:group" content="Header">` with the same scanning rules as
/// [`board_size`]. Names longer than [`MAX_GROUP_CHARS`] are cut on a character boundary.
pub(crate) fn board_group(head: &[u8]) -> Option<String> {
    find_meta(head, "strix:group", |tag| {
        let value = unquote(attr_value(tag, "content")?).trim();
        let name: String = value.chars().take(MAX_GROUP_CHARS).collect();
        (!name.is_empty()).then(|| name.trim_end().to_string())
    })
}

/// The first `<meta name="{name}">` tag (outside HTML comments) that `parse` accepts.
/// Other tags or attributes that merely mention `name` are ignored.
pub(super) fn find_meta<T>(
    head: &[u8],
    name: &str,
    parse: impl Fn(&str) -> Option<T>,
) -> Option<T> {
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
pub(super) fn size_from_tag(tag: &str) -> Option<(u32, u32)> {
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
pub(super) fn is_meta_named(tag: &str, name: &str) -> bool {
    let is_meta = tag
        .get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("<meta"))
        && tag[5..].starts_with(|c: char| c.is_whitespace() || c == '/');
    is_meta && attr_value(tag, "name").is_some_and(|v| unquote(v).trim().eq_ignore_ascii_case(name))
}

/// An attribute value without its quotes. An unquoted value ends at whitespace, `>`, or `/`.
pub(super) fn unquote(raw: &str) -> &str {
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
pub(super) fn attr_value<'a>(tag: &'a str, attr: &str) -> Option<&'a str> {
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

pub(super) fn read_head(path: &Path) -> Vec<u8> {
    use std::io::Read;
    let mut buf = vec![0u8; SIZE_SCAN_BYTES];
    let n = std::fs::File::open(path)
        .and_then(|mut f| f.read(&mut buf))
        .unwrap_or(0);
    buf.truncate(n);
    buf
}

/// Content type by file tail.
pub(crate) fn mime_for(name: &str) -> &'static str {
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
pub(crate) fn safe_segment(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('.') && !s.contains(['/', '\\', ':', '\0']) && s.len() <= 200
}

pub(super) fn modified_secs(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// The pages in the `.strix/canvas/` (subfolder) and artboard (file .html) of each page, by name.
pub(crate) fn canvas_pages(folder: &Path) -> Vec<(String, Vec<CanvasFile>)> {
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
                let head = read_head(&f.path());
                let size = board_size(&head);
                files.push(CanvasFile {
                    file,
                    bytes: meta.len(),
                    modified: modified_secs(&meta),
                    width: size.map(|s| s.0),
                    height: size.map(|s| s.1),
                    group: board_group(&head),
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
pub(crate) fn kit_styles(folder: &Path) -> Vec<(String, u64, i64)> {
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

#[derive(Serialize)]
pub(crate) struct CanvasPage {
    name: String,
    boards: Vec<ListedBoard>,
}

/// An artboard as the canvas lists it.
#[derive(Serialize)]
pub(crate) struct ListedBoard {
    #[serde(flatten)]
    file: CanvasFile,
    /// Changes when what the artboard shows does: its own file, or a kit stylesheet injected into
    /// it. The UI reloads only the frames whose version changed.
    version: String,
}

/// [`canvas_pages`] with the version of each artboard.
pub(crate) fn listed_pages(folder: &Path) -> Vec<CanvasPage> {
    let kit = kit_styles(folder);
    let listed = |file: CanvasFile| {
        let mut hasher = DefaultHasher::new();
        (file.bytes, file.modified, &kit).hash(&mut hasher);
        ListedBoard {
            version: format!("{:x}", hasher.finish()),
            file,
        }
    };
    canvas_pages(folder)
        .into_iter()
        .map(|(name, files)| CanvasPage {
            name,
            boards: files.into_iter().map(listed).collect(),
        })
        .collect()
}

/// Read an artboard, deny strangers and file too big.
pub(crate) fn read_canvas(folder: &Path, page: &str, file: &str) -> Result<Vec<u8>> {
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
pub(crate) enum KitError {
    InvalidName,
    Missing,
    OutsideCanvas,
    TooLarge,
    ClosesStyle,
    NotUtf8,
}

impl KitError {
    pub(crate) fn message(self) -> &'static str {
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
pub(crate) fn load_kit(canvas: &Path, name: &str) -> Result<String, KitError> {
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
pub(super) fn with_kit(canvas: &Path, html: Vec<u8>) -> Vec<u8> {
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
pub(super) fn head_insert_at(html: &[u8]) -> usize {
    ["<head", "<html", "<!doctype"]
        .iter()
        .find_map(|tag| tag_end(html, tag))
        .unwrap_or(0)
}

/// Tags that end the document prologue: a `<head>` or `<html>` after one of these is page
/// content (for example text inside a script), not a place to insert the kit.
pub(super) const PROLOGUE_END: [&str; 5] = ["<body", "<script", "<style", "<template", "<svg"];

/// End offset of the first opening tag `tag` in the document prologue, outside HTML comments,
/// matched case-insensitively. `<head` does not match `<header`, and a `>` inside a quoted
/// attribute value does not end the tag.
pub(super) fn tag_end(html: &[u8], tag: &str) -> Option<usize> {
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
pub(super) fn opens_tag(html: &[u8], i: usize, tag: &str) -> bool {
    let tag = tag.as_bytes();
    html.get(i..i + tag.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(tag))
        && html
            .get(i + tag.len())
            .is_none_or(|&c| c == b'>' || c == b'/' || c.is_ascii_whitespace())
}

/// Offset just after the `>` closing the tag that starts at `start`, skipping quoted values.
pub(super) fn close_of_tag(html: &[u8], start: usize) -> Option<usize> {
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
