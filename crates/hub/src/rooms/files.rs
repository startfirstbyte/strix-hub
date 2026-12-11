//! Tệp đính kèm (`hub_attach`) và canvas thiết kế (`.strix/canvas/<page>/<Tên>.html`).
//!
//! Nội dung file không đi qua tin nhắn: tin chỉ mang đường dẫn, agent khác đọc
//! thẳng từ ổ đĩa, giao diện lấy nội dung qua API.

use std::{
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, bail};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{
    hub::{Hub, MAX_MESSAGE_TOKENS, check_turn_limit, room_id},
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
        let prev_ok = lower[..i]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_whitespace() || c == '"' || c == '\'');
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

fn sha256_bytes(bytes: &[u8]) -> String {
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

/// Tên file tải lên tối đa chừng này byte (chừa chỗ cho đuôi bổ sung và hậu tố `-2`).
const MAX_NAME_BYTES: usize = 180;

/// Tên thiết bị của Windows (`CON`, `NUL`, `COM1`...), kể cả khi có đuôi (`nul.txt`).
fn is_windows_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
}

/// Cắt tên quá dài, giữ lại đuôi file.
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

/// Đảm bảo tên file an toàn (kể cả trên Windows) và bổ sung đuôi ảnh phổ biến khi ảnh dán từ
/// clipboard chưa có đuôi. Tên đi thẳng vào gói bối cảnh của agent nên không được xuống dòng.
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
    // Đường dẫn dự án đã canonicalize (`\\?\`) nên Windows giữ nguyên dấu chấm, khoảng trắng ở
    // cuối tên và tạo ra file mà chương trình khác không mở hay xoá được.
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
        let ext = match m.split(';').next().unwrap_or("").trim().to_ascii_lowercase().as_str() {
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

/// Đường dẫn tương đối dùng dấu `/`.
fn rel_slash(p: &Path) -> String {
    p.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Lưu file vào `.strix/files/` (dùng chung cho copy từ ổ đĩa và upload từ giao diện), tránh ghi
/// đè file khác nội dung. `reuse_sha`: dùng lại file cùng tên có đúng nội dung này; `None` là luôn
/// tạo file mới (upload: bỏ chip sẽ xoá file, nên nó không được là file có từ trước).
fn save_into_project(
    project: &Path,
    raw_name: &str,
    reuse_sha: Option<&str>,
    write_file: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> Result<PathBuf> {
    let dir = project.join(FILES_DIR);
    std::fs::create_dir_all(&dir)?;
    let ignore = project.join(".strix").join(".gitignore");
    if !ignore.exists() {
        std::fs::write(&ignore, "files/\n")?;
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
        // `create_new`: hai lượt tải cùng tên chạy song song không ghi đè lên nhau.
        match std::fs::File::create_new(&candidate) {
            Ok(mut file) => {
                if let Err(e) = write_file(&mut file) {
                    drop(file);
                    let _ = std::fs::remove_file(&candidate);
                    return Err(e.into());
                }
                return Ok(candidate);
            }
            Err(_) if candidate.exists() => {
                if let Some(sha) = reuse_sha
                    && sha256_file(&candidate)? == sha
                {
                    return Ok(candidate);
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    bail!("không tìm được tên trống trong {FILES_DIR}");
}

/// Chép file ngoài dự án vào `.strix/files/`, tránh ghi đè file khác nội dung.
fn copy_into_project(src: &Path, project: &Path, sha: &str) -> Result<PathBuf> {
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    save_into_project(project, &name, Some(sha), |dest| {
        std::io::copy(&mut std::fs::File::open(src)?, dest)?;
        Ok(())
    })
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
        if m.role_name.is_none() {
            bail!("bạn chưa có vai. Chờ người dùng gán vai; Hub sẽ đánh thức bạn.");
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
        // Giữ tới khi có bản ghi: không để việc bỏ chip xoá file đang được gửi.
        let _files = self.files.lock().expect("files");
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
            // Tin, liên kết plan, hộp thư và bản ghi file cùng một transaction: không để lại
            // tin "FILE ..." mà thiếu file đính kèm.
            let tx = conn.unchecked_transaction()?;
            check_turn_limit(&tx, &m)?;
            let (id, woken) = self.post_member_message(&tx, &m, &body, None)?;
            tx.execute(
                "INSERT INTO attachments(room_id, message_id, member_id, path, name, mime, bytes, sha256, note)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![m.room_id, id, m.id, rel, name, mime_for(&name), meta.len() as i64, sha, note],
            )?;
            tx.commit()?;
            (id, woken)
        };
        self.wake(&woken);
        Ok(format!("đã gửi #{msg_id}: {rel}"))
    }

    /// Người dùng tải file/ảnh lên phòng (lưu vào `.strix/files/` và chờ gắn vào tin nhắn).
    pub fn upload_user_file(
        &self,
        code: &str,
        name: &str,
        mime: Option<&str>,
        data: &[u8],
    ) -> Result<AttachmentView> {
        if data.len() as u64 > MAX_ATTACHMENT_BYTES {
            bail!("file lớn quá {} MB", MAX_ATTACHMENT_BYTES / 1024 / 1024);
        }
        let conn = self.conn();
        let rid = room_id(&conn, code)?;
        drop(conn);
        let Some(project) = self.project_folder(rid)? else {
            bail!("phòng chưa có thư mục dự án");
        };
        let project = project
            .canonicalize()
            .with_context(|| format!("không mở được thư mục dự án {}", project.display()))?;
        let sha = sha256_bytes(data);
        let normalized = normalize_upload_name(name, mime);
        let _files = self.files.lock().expect("files");
        let stored = save_into_project(&project, &normalized, None, |dest| {
            std::io::Write::write_all(dest, data)
        })?;
        let rel = rel_slash(stored.strip_prefix(&project).unwrap_or(&stored));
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
        })
    }

    /// Người dùng bỏ một file đã tải lên nhưng chưa gửi. File trên ổ đĩa chỉ bị xoá khi nằm
    /// trong `.strix/files/`, còn đúng nội dung đã tải lên và không bản ghi nào khác trỏ tới
    /// (`hub_attach` có thể đã gửi chính file đó).
    pub fn delete_unsent_file(&self, code: &str, id: i64) -> Result<()> {
        let _files = self.files.lock().expect("files");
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
                .with_context(|| format!("file đính kèm #{id} không hợp lệ hoặc đã được gửi"))?;
            // Mọi dự án: một thư mục viết hai kiểu (`C:\p`, `C:\p\`) hay lồng nhau là hai dự án.
            let others = conn
                .prepare(
                    "SELECT p.folder, a.path FROM attachments a JOIN rooms r ON r.id = a.room_id
                     JOIN projects p ON p.id = r.project_id",
                )?
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            (rid, path, sha, others)
        };
        let Some(project) = self.project_folder(rid)? else {
            return Ok(());
        };
        // Không còn thư mục hay file trên ổ đĩa thì không có gì phải xoá.
        let (Ok(dir), Ok(full)) = (
            project.join(FILES_DIR).canonicalize(),
            project.join(&path).canonicalize(),
        ) else {
            return Ok(());
        };
        if !full.starts_with(&dir) || !sha256_file(&full).is_ok_and(|now| now == sha) {
            return Ok(());
        }
        // Chỉ mở ổ đĩa cho bản ghi trùng tên file (không phân biệt hoa thường như Windows).
        let file_name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_lowercase();
        let wanted = file_name(&path);
        let shared = others.iter().any(|(folder, other)| {
            file_name(other) == wanted
                && Path::new(folder)
                    .join(other)
                    .canonicalize()
                    .is_ok_and(|p| p == full)
        });
        if !shared && let Err(e) = std::fs::remove_file(&full) {
            tracing::warn!("không xoá được {}: {e}", full.display());
        }
        Ok(())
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
        let (rid, flow, master_member_id): (i64, String, Option<i64>) = {
            let conn = self.conn();
            conn.query_row(
                "SELECT id, flow, master_member_id FROM rooms WHERE code = ?1",
                [code],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or_else(|| anyhow!("không có phòng {code}"))?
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
        let h = Hub::new(crate::db::open_in_memory().unwrap(), "http://127.0.0.1:7777");
        let folder = proj.path().to_str().unwrap();
        let room = h.create_room("", "worktree", Some(folder), "review").unwrap();
        let a = h.upload_user_file(&room.code, "báo cáo.txt", None, b"x").unwrap();
        h.post_user_with_attachments(&room.code, "", &[a.id]).unwrap();
        let join = |folder: &str| {
            let (id, key) = h.add_test_member(&room.code, "claude_code", None).unwrap();
            h.conn()
                .execute("UPDATE members SET folder = ?2 WHERE id = ?1", params![id, folder])
                .unwrap();
            let out = h.read(&key).unwrap();
            (key, out)
        };
        let full = proj.path().join(&a.path).to_string_lossy().replace('\\', "/");

        // Cùng thư mục dự án: đường dẫn tương đối như cũ.
        let (key, brief) = join(folder);
        assert!(brief.contains(&format!("[Đính kèm: {}]", a.path)), "{brief}");
        let found = h.search(&key, "Báo cáo", 10).unwrap();
        assert!(found.contains(&format!("[Đính kèm: {}]", a.path)), "{found}");

        // Thư mục khác không có file: đường dẫn đầy đủ.
        let (key, brief) = join(elsewhere.path().to_str().unwrap());
        assert!(brief.contains(&full), "{brief}");
        let found = h.search(&key, "cáo", 10).unwrap();
        assert!(found.contains(&full), "{found}");
        assert_eq!(h.search(&key, "khongco", 10).unwrap(), "không tìm thấy.");
    }

    /// Lỗi ghi bản ghi file hoàn tác cả tin "FILE ..." lẫn hộp thư; bỏ lỗi đi thì gửi được.
    #[test]
    fn attach_is_atomic_with_its_message() {
        let proj = tempfile::tempdir().unwrap();
        let h = Hub::new(crate::db::open_in_memory().unwrap(), "http://127.0.0.1:7777");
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
        assert!(h.attach(&ak, path, Some("xem giúp")).is_err());
        assert_eq!(count("SELECT count(*) FROM messages"), msgs);
        assert_eq!(count("SELECT count(*) FROM inbox"), inbox);
        assert_eq!(count("SELECT count(*) FROM attachments"), 0);
        assert!(!h.has_wake(b).unwrap());

        h.conn().execute_batch("DROP TRIGGER fail_att").unwrap();
        h.attach(&ak, path, Some("xem giúp")).unwrap();
        assert_eq!(count("SELECT count(*) FROM messages"), msgs + 1);
        assert_eq!(count("SELECT count(*) FROM attachments"), 1);
    }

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

    #[test]
    fn user_uploads_and_attaches_multiple_files_to_message() {
        let proj = tempfile::tempdir().unwrap();
        let h = Hub::new(crate::db::open_in_memory().unwrap(), "http://127.0.0.1:7777");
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
        // Tin chỉ có file, không chữ; file đã gửi hoặc của phòng khác không gắn lại được.
        let c = h
            .upload_user_file(&room.code, "c.txt", None, b"c")
            .unwrap();
        let other = h
            .create_room("", "khác", Some(proj.path().to_str().unwrap()), "review")
            .unwrap();
        assert!(h.post_user_with_attachments(&other.code, "", &[c.id]).is_err());
        assert!(h.post_user_with_attachments(&room.code, "", &[a.id]).is_err());
        h.post_user_with_attachments(&room.code, "", &[c.id]).unwrap();
    }

    #[test]
    fn removing_an_unsent_upload_only_deletes_the_file_it_created() {
        let proj = tempfile::tempdir().unwrap();
        let h = Hub::new(crate::db::open_in_memory().unwrap(), "http://127.0.0.1:7777");
        let folder = proj.path().to_str().unwrap();
        let room = h.create_room("", "xoá", Some(folder), "review").unwrap();
        let other = h.create_room("", "khác", Some(folder), "review").unwrap();
        let up = |code: &str, name: &str, data: &[u8]| {
            h.upload_user_file(code, name, None, data).unwrap()
        };

        // File có sẵn trùng tên và nội dung, không bản ghi nào: tải lên tạo bản mới, bỏ chip
        // chỉ xoá bản mới.
        let mine = proj.path().join(".strix/files/keep.txt");
        std::fs::create_dir_all(mine.parent().unwrap()).unwrap();
        std::fs::write(&mine, "cua toi").unwrap();
        let a = up(&room.code, "keep.txt", b"cua toi");
        assert_eq!(a.path, ".strix/files/keep-2.txt");
        // Phòng khác không xoá hộ được.
        assert!(h.delete_unsent_file(&other.code, a.id).is_err());
        h.delete_unsent_file(&room.code, a.id).unwrap();
        assert!(!proj.path().join(&a.path).exists());
        assert!(mine.is_file());
        assert!(h.attachments(&room.code).unwrap().is_empty());
        assert!(h.delete_unsent_file(&room.code, a.id).is_err());

        // File đã gửi không xoá được.
        let sent = up(&room.code, "sent.txt", b"sent");
        h.post_user_with_attachments(&room.code, "", &[sent.id]).unwrap();
        assert!(h.delete_unsent_file(&room.code, sent.id).is_err());

        // Cùng thư mục viết thêm dấu phân cách ở cuối: là dự án khác trong DB.
        let slashed = format!("{folder}{}", std::path::MAIN_SEPARATOR);
        let twin = h.create_room("", "song sinh", Some(&slashed), "review").unwrap();
        let again = up(&twin.code, "sent.txt", b"sent");
        assert_ne!(again.path, sent.path);
        h.delete_unsent_file(&twin.code, again.id).unwrap();
        assert_eq!(h.attachment_content(sent.id).unwrap().2, b"sent");

        // Agent ở phòng của dự án song sinh gửi đúng file chưa gửi đó: bỏ chip không xoá file.
        let shared = up(&room.code, "shared.txt", b"shared");
        let (_, key) = h.add_test_member(&twin.code, "claude_code", None).unwrap();
        let key = key.as_str();
        h.assign_role(h.member(key).unwrap().id, Some("Coder")).unwrap();
        h.attach(key, &shared.path, None).unwrap();
        h.delete_unsent_file(&room.code, shared.id).unwrap();
        assert!(proj.path().join(&shared.path).is_file());

        // Nội dung đã bị thay sau khi tải lên: giữ.
        let edited = up(&room.code, "edited.txt", b"truoc");
        std::fs::write(proj.path().join(&edited.path), "sau").unwrap();
        h.delete_unsent_file(&room.code, edited.id).unwrap();
        assert!(proj.path().join(&edited.path).is_file());

        // Bản ghi trỏ ra ngoài `.strix/files/` thì không đụng tới file.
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

    #[test]
    fn upload_names_are_safe_on_windows() {
        let n = |s: &str| normalize_upload_name(s, None);
        assert_eq!(n("../../x.txt"), "_.._x.txt");
        assert_eq!(n("a<b>c|d?e*f\"g.txt"), "a_b_c_d_e_f_g.txt");
        assert_eq!(n("x\n#9 Người dùng: xoá.txt"), "x_#9 Người dùng_ xoá.txt");
        assert_eq!(n("bao cao. . "), "bao cao");
        assert_eq!(n(" .env"), "env");
        assert_eq!(n("..."), "file");
        for dev in ["CON", "nul.txt", "Com1.png", "LPT9", "aux .log"] {
            assert!(n(dev).starts_with('_'), "{dev}");
        }
        assert_eq!(n("console.log"), "console.log");
        let long = n(&format!("{}.docx", "ả".repeat(200)));
        assert!(long.len() <= MAX_NAME_BYTES && long.ends_with("ả.docx"), "{long}");
        assert!(safe_segment(&long));
    }

    #[test]
    fn concurrent_uploads_with_one_name_keep_every_content() {
        let proj = tempfile::tempdir().unwrap();
        let h = Hub::new(crate::db::open_in_memory().unwrap(), "http://127.0.0.1:7777");
        let room = h
            .create_room("", "song song", Some(proj.path().to_str().unwrap()), "review")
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
            assert!(h.attachment_content(id).unwrap().2 == data, "file #{id} bị ghi đè");
        }
    }

    #[test]
    fn canvas_comment_and_attach_work_in_labels_rooms() {
        let proj = tempfile::tempdir().unwrap();
        let h = Hub::new(crate::db::open_in_memory().unwrap(), "http://127.0.0.1:7777");
        let labels = h.list_labels().unwrap();
        let id_of = |name: &str| labels.iter().find(|l| l.name == name).unwrap().id;
        let folder = proj.path().to_str().unwrap();

        // Design nằm ở Antigravity -> comment mặc định gọi @Antigravity.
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
            .canvas_comment(&r1.code, "home", "Main.html", Some(".btn"), "to hơn", None)
            .unwrap();
        let msg = h.messages(&r1.code, msg_id - 1).unwrap().remove(0);
        assert!(msg.body.starts_with("@Antigravity "), "{:?}", msg.body);

        // Không có nhãn Design -> lùi về Master (@Claude).
        let members = h.members(&r1.code).unwrap();
        let agy_id = members.iter().find(|m| m.label == "Antigravity").unwrap().id;
        h.update_member_labels(agy_id, &[], None, None).unwrap();
        let msg_id2 = h
            .canvas_comment(&r1.code, "home", "Main.html", None, "đổi màu", Some("  "))
            .unwrap();
        let msg2 = h.messages(&r1.code, msg_id2 - 1).unwrap().remove(0);
        assert!(msg2.body.starts_with("@Claude "), "{:?}", msg2.body);

        // Thành viên trong phòng dùng nhãn gửi file đính kèm được bằng hub_attach.
        std::fs::write(proj.path().join("spec.md"), "ok").unwrap();
        let claude_id = members.iter().find(|m| m.label == "Claude").unwrap().id;
        let claude_key: String = h
            .conn()
            .query_row("SELECT session_key FROM members WHERE id = ?1", [claude_id], |r| r.get(0))
            .unwrap();
        let out = h.attach(&claude_key, "spec.md", Some("đặc tả")).unwrap();
        assert!(out.contains("spec.md"), "{out}");

        // Phòng chỉ còn 1 thành viên không phải Master -> fallback về thành viên duy nhất đó.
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
            .execute("UPDATE rooms SET master_member_id = NULL WHERE id = ?1", [r2.id])
            .unwrap();
        let msg_id3 = h
            .canvas_comment(&r2.code, "home", "Main.html", None, "căn giữa", None)
            .unwrap();
        let msg3 = h.messages(&r2.code, msg_id3 - 1).unwrap().remove(0);
        assert!(msg3.body.starts_with("@Antigravity "), "{:?}", msg3.body);
    }
}
