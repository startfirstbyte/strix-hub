//! Tệp đính kèm (`hub_attach`) và canvas thiết kế (`.strix/canvas/<page>/<Tên>.html`).
//!
//! Nội dung file không đi qua tin nhắn: tin chỉ mang đường dẫn, agent khác đọc
//! thẳng từ ổ đĩa, giao diện lấy nội dung qua API.

use std::{
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{
    hub::{Hub, MAX_MESSAGE_TOKENS, SecretaryCall, check_turn_limit, post_inner, room_id},
    text,
};

/// File đính kèm tối đa chừng này byte.
pub const MAX_ATTACHMENT_BYTES: u64 = 25 * 1024 * 1024;
/// Một artboard canvas tối đa chừng này byte.
pub const MAX_CANVAS_BYTES: u64 = 5 * 1024 * 1024;
/// Thư mục trong dự án chứa file chép từ ngoài vào.
pub const FILES_DIR: &str = ".strix/files";
/// Thư mục canvas trong dự án.
pub const CANVAS_DIR: &str = ".strix/canvas";
/// Thư mục canvas của bản cũ (ở gốc dự án), vẫn đọc nếu dự án chưa có `.strix/canvas`.
pub const LEGACY_CANVAS_DIR: &str = "canvas";

/// Thư mục canvas đang dùng của dự án: `.strix/canvas`, hoặc `canvas` cũ nếu chỉ có thư mục đó.
pub fn canvas_dir_name(folder: &Path) -> &'static str {
    if !folder.join(CANVAS_DIR).is_dir() && folder.join(LEGACY_CANVAS_DIR).is_dir() {
        LEGACY_CANVAS_DIR
    } else {
        CANVAS_DIR
    }
}
/// Vai nhận comment trên canvas khi người dùng không chọn vai.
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
}

#[derive(Debug, Clone, Serialize)]
pub struct CanvasFile {
    pub file: String,
    pub bytes: u64,
    /// Giây kể từ epoch.
    pub modified: i64,
    /// Cỡ artboard (px) khai báo bằng `<meta name="strix:size" content="1440x1140">`; không có thì
    /// để `None` và giao diện tự đoán cỡ theo tên file.
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Số byte đầu của file artboard được quét tìm `<meta name="strix:size">`.
const SIZE_SCAN_BYTES: usize = 16 * 1024;
const MIN_BOARD_PX: u32 = 120;
const MAX_BOARD_PX: u32 = 8000;

/// Đọc `<meta name="strix:size" content="RỘNGxCAO">` ở đầu file HTML; `name` và `content` đứng
/// thứ tự nào cũng được. Bỏ qua comment HTML.
pub fn board_size(head: &[u8]) -> Option<(u32, u32)> {
    let text = strip_html_comments(&String::from_utf8_lossy(head));
    let mut from = 0;
    while let Some(i) = text[from..].find("strix:size") {
        let at = from + i;
        from = at + "strix:size".len();
        // Thẻ chứa vị trí này: từ `<` gần nhất phía trước tới `>` gần nhất phía sau.
        let (Some(start), Some(len)) = (text[..at].rfind('<'), text[at..].find('>')) else {
            continue;
        };
        if let Some(size) = size_from_tag(&text[start..at + len]) {
            return Some(size);
        }
    }
    None
}

fn strip_html_comments(s: &str) -> String {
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

/// Giá trị thuộc tính `content` (đúng tên, không khớp `data-content`), không phân biệt hoa thường.
fn size_from_tag(tag: &str) -> Option<(u32, u32)> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    let after = loop {
        let i = from + lower[from..].find("content")?;
        from = i + "content".len();
        let prev_ok = lower[..i].chars().next_back().is_some_and(|c| c.is_whitespace() || c == '"' || c == '\'');
        if prev_ok && lower[from..].trim_start().starts_with('=') {
            break &tag[from..];
        }
    };
    let value = after.trim_start().strip_prefix('=')?.trim_start();
    let value = value.trim_start_matches(['"', '\'']);
    let (w, h) = value.split_once(['x', 'X', '×'])?;
    let num = |s: &str| {
        let digits: String = s.trim().chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<u32>().ok()
    };
    let (w, h) = (num(w)?, num(h)?);
    let ok = |n: u32| (MIN_BOARD_PX..=MAX_BOARD_PX).contains(&n);
    (ok(w) && ok(h)).then_some((w, h))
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

/// Loại nội dung theo đuôi file.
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

/// Tên một đoạn đường dẫn an toàn: không rỗng, không có dấu phân cách, không bắt đầu bằng dấu chấm.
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

/// Các page trong `.strix/canvas/` (thư mục con) và artboard (file .html) của từng page, theo tên.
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
    pages.sort_by(|a, b| a.0.cmp(&b.0));
    pages
}

/// Đọc một artboard. Từ chối tên lạ và file quá lớn.
pub fn read_canvas(folder: &Path, page: &str, file: &str) -> Result<Vec<u8>> {
    if !safe_segment(page) || !safe_segment(file) || !file.to_ascii_lowercase().ends_with(".html") {
        bail!("tên page hoặc file canvas không hợp lệ");
    }
    let dir = canvas_dir_name(folder);
    let path = folder.join(dir).join(page).join(file);
    let meta = std::fs::metadata(&path).with_context(|| format!("không có {dir}/{page}/{file}"))?;
    if meta.len() > MAX_CANVAS_BYTES {
        bail!("artboard lớn quá {} MB", MAX_CANVAS_BYTES / 1024 / 1024);
    }
    Ok(std::fs::read(path)?)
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

/// Đường dẫn tương đối dùng dấu `/`.
fn rel_slash(p: &Path) -> String {
    p.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Chép file ngoài dự án vào `.strix/files/`, tránh ghi đè file khác nội dung.
fn copy_into_project(src: &Path, project: &Path, sha: &str) -> Result<PathBuf> {
    let dir = project.join(FILES_DIR);
    std::fs::create_dir_all(&dir)?;
    let ignore = project.join(".strix").join(".gitignore");
    if !ignore.exists() {
        std::fs::write(&ignore, "files/\n")?;
    }
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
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
        if !candidate.exists() {
            std::fs::copy(src, &candidate)?;
            return Ok(candidate);
        }
        if sha256_file(&candidate)? == sha {
            return Ok(candidate);
        }
    }
    bail!("không tìm được tên trống trong {FILES_DIR}");
}

impl Hub {
    fn project_folder(&self, room: i64) -> Result<Option<PathBuf>> {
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

    /// `hub_attach`: gửi một file vào phòng. File trong dự án giữ nguyên chỗ; file
    /// ngoài dự án được chép vào `.strix/files/`.
    pub fn attach(&self, key: &str, path: &str, note: Option<&str>) -> Result<String> {
        let m = self.member(key)?;
        if m.observer {
            bail!("thành viên chỉ quan sát không gửi file vào phòng");
        }
        if m.role_id.is_none() {
            bail!("bạn chưa có vai. Gọi hub_wait để chờ người dùng gán vai.");
        }
        let Some(project) = self.project_folder(m.room_id)? else {
            bail!("phòng chưa có thư mục dự án");
        };
        let project = project
            .canonicalize()
            .with_context(|| format!("không mở được thư mục dự án {}", project.display()))?;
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
            .with_context(|| format!("không thấy file {}", candidate.display()))?;
        let meta = std::fs::metadata(&src)?;
        if !meta.is_file() {
            bail!("{} không phải file", src.display());
        }
        if meta.len() > MAX_ATTACHMENT_BYTES {
            bail!("file lớn quá {} MB", MAX_ATTACHMENT_BYTES / 1024 / 1024);
        }
        let sha = sha256_file(&src)?;
        let stored = if src.starts_with(&project) {
            src.clone()
        } else {
            copy_into_project(&src, &project, &sha)?
        };
        let rel = rel_slash(stored.strip_prefix(&project).unwrap_or(&stored));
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
            bail!("ghi chú quá dài");
        }
        let (msg_id, woken) = {
            let conn = self.conn();
            check_turn_limit(&conn, &m)?;
            let (id, woken) = post_inner(&conn, m.room_id, Some(&m), "chat", &body, None)?;
            conn.execute(
                "INSERT INTO attachments(room_id, message_id, member_id, path, name, mime, bytes, sha256, note)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![m.room_id, id, m.id, rel, name, mime_for(&name), meta.len() as i64, sha, note],
            )?;
            (id, woken)
        };
        self.wake(&woken);
        self.call_secretary(SecretaryCall::Later(m.room_id));
        Ok(format!("đã gửi #{msg_id}: {rel}"))
    }

    pub fn attachments(&self, code: &str) -> Result<Vec<AttachmentView>> {
        let conn = self.conn();
        let rid = room_id(&conn, code)?;
        let mut stmt = conn.prepare(
            "SELECT a.id, a.message_id, m.label, a.path, a.name, a.mime, a.bytes, a.note, a.created_at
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
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// Nội dung một file đính kèm: (tên, loại, byte). File phải còn nằm trong thư mục dự án.
    pub fn attachment_content(&self, id: i64) -> Result<(String, String, Vec<u8>)> {
        let (room, path, name, mime): (i64, String, String, String) = self.conn().query_row(
            "SELECT room_id, path, name, mime FROM attachments WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let Some(project) = self.project_folder(room)? else {
            bail!("phòng không còn thư mục dự án");
        };
        let project = project.canonicalize()?;
        let full = project
            .join(&path)
            .canonicalize()
            .context("file đính kèm không còn trên ổ đĩa")?;
        if !full.starts_with(&project) {
            bail!("file đính kèm nằm ngoài thư mục dự án");
        }
        if std::fs::metadata(&full)?.len() > MAX_ATTACHMENT_BYTES {
            bail!("file lớn quá {} MB", MAX_ATTACHMENT_BYTES / 1024 / 1024);
        }
        Ok((name, mime, std::fs::read(full)?))
    }

    /// Page và artboard trong `.strix/canvas/` của phòng.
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
            bail!("phòng chưa có thư mục dự án");
        };
        read_canvas(&f, page, file)
    }

    /// Comment của người dùng trên canvas: thành tin gửi `@vai`, kèm vị trí.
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
            bail!("tên page hoặc file canvas không hợp lệ");
        }
        let comment = comment.trim();
        if comment.is_empty() {
            bail!("comment trống");
        }
        let role = role
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .unwrap_or(DEFAULT_CANVAS_ROLE);
        let rid = room_id(&self.conn(), code)?;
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
            &format!("@{} [{place}] {comment}", role.replace(' ', "")),
        )
    }

    /// Bật hoặc tắt thư ký của riêng phòng.
    pub fn set_secretary(&self, code: &str, on: bool) -> Result<()> {
        let conn = self.conn();
        let rid = room_id(&conn, code)?;
        let sec: Option<i64> = conn.query_row(
            "SELECT secretary_member_id FROM rooms WHERE id = ?1",
            [rid],
            |r| r.get(0),
        )?;
        match (on, sec) {
            (true, None) => {
                crate::hub::add_secretary(&conn, rid)?;
                crate::hub::insert_event(&conn, rid, "Đã bật thư ký cho phòng.")?;
            }
            (false, Some(id)) => {
                let m = crate::hub::member_by_id(&conn, id)?;
                crate::hub::remove_inner(&conn, &m)?;
                crate::hub::insert_event(&conn, rid, "Đã tắt thư ký của phòng.")?;
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_board_size_meta() {
        let ok = br#"<head><meta name="strix:size" content="1440x1140"></head>"#;
        assert_eq!(board_size(ok), Some((1440, 1140)));
        // content đứng trước name vẫn nhận.
        let swapped = b"<meta content='800 X 600' name='strix:size'>";
        assert_eq!(board_size(swapped), Some((800, 600)));
        // meta nằm sau khối <style> dài.
        let mut late = b"<style>".to_vec();
        late.extend(std::iter::repeat_n(b'a', 6000));
        late.extend_from_slice(b"</style><meta name=\"strix:size\" content=\"390x844\">");
        assert_eq!(board_size(&late), Some((390, 844)));
        // meta trong comment không tính; data-content không phải content.
        let commented = b"<!-- <meta name=\"strix:size\" content=\"999x999\"> --><meta name=\"strix:size\" content=\"390x844\">";
        assert_eq!(board_size(commented), Some((390, 844)));
        assert_eq!(board_size(b"<meta data-content=\"800x600\" name=\"strix:size\">"), None);
        assert_eq!(board_size(b"<meta name=\"strix:size\" content=\"50x50\">"), None);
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
        // Có .strix/canvas thì dùng thư mục mới, bỏ qua canvas/ cũ.
        std::fs::create_dir_all(dir.path().join(".strix/canvas/new")).unwrap();
        assert_eq!(canvas_dir_name(dir.path()), CANVAS_DIR);
        assert_eq!(canvas_pages(dir.path())[0].0, "new");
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
        assert_eq!(a, b);
        std::fs::write(&src, b"other").unwrap();
        let sha2 = sha256_file(&src).unwrap();
        let c = copy_into_project(&src, proj.path(), &sha2).unwrap();
        assert!(c.ends_with("mock-2.png"));
        assert_eq!(
            std::fs::read_to_string(proj.path().join(".strix/.gitignore")).unwrap(),
            "files/\n"
        );
    }
}
