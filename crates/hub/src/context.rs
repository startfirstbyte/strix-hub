//! Xuất trí nhớ dự án đã duyệt ra `.strix/context.md` trong thư mục dự án, để người và
//! công cụ ngoài Strix đọc được.
//!
//! Hub ghi lại file mỗi khi trí nhớ dự án đổi (duyệt, bỏ) và lúc khởi động. File do người
//! dùng sửa tay (nội dung khác lần Hub ghi gần nhất, lưu ở `projects.memory_file_hash`),
//! hoặc có sẵn từ trước mà không do Hub ghi, thì không bị ghi đè. Strix không tự thêm file
//! vào git hay `.gitignore`: người dùng tự chọn có commit hay không.

use std::path::{Path, PathBuf};

use anyhow::Result;
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::hub::Hub;
use crate::text;

/// Đường dẫn file, tính từ thư mục dự án.
pub const CONTEXT_FILE: &str = ".strix/context.md";

/// Kết quả một lần xuất.
#[derive(Debug, PartialEq, Eq)]
pub enum Export {
    /// Đã ghi file.
    Written(PathBuf),
    /// File đã đúng nội dung, không ghi.
    Unchanged,
    /// File có nội dung không do Hub ghi (người dùng sửa tay): không ghi đè.
    EditedByUser(PathBuf),
    /// Chưa có trí nhớ nào và chưa có file: không tạo file rỗng.
    Nothing,
    /// Dự án không có hoặc thư mục không còn.
    NoFolder,
}

/// Một lần xuất tại một thời điểm: hai lần duyệt song song không được chen nhau giữa lúc
/// đọc `memory_file_hash` và lúc ghi file.
static EXPORT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Hash nội dung, bỏ khác biệt CRLF/LF: git trên Windows (`core.autocrlf`) có thể đổi xuống
/// dòng của file đã commit, không phải người dùng sửa.
fn sha256(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes).replace("\r\n", "\n");
    hex::encode(Sha256::digest(text.as_bytes()))
}

/// Nội dung file: các mục đang dùng, nhóm theo loại, giữ mã `m<id>` như agent thấy.
fn render(project: &str, items: &[(i64, String, String)]) -> String {
    let mut out = String::from(
        "<!-- Strix tạo file này từ trí nhớ dự án đã duyệt. Sửa trí nhớ trong Strix. \
         Nếu sửa tay file này, Strix sẽ không ghi đè nữa; xoá file để Strix ghi lại. -->\n\n",
    );
    out.push_str(&format!("# Trí nhớ dự án: {project}\n"));
    if items.is_empty() {
        out.push_str("\n_Chưa có mục nào._\n");
        return out;
    }
    for (kind, title) in [
        ("decision", "Quyết định"),
        ("constraint", "Ràng buộc"),
        ("fact", "Sự thật"),
    ] {
        let lines: Vec<String> = items
            .iter()
            .filter(|(_, k, _)| k == kind)
            .map(|(id, _, body)| {
                // Mục nhiều dòng: dòng sau thụt vào để vẫn thuộc gạch đầu dòng.
                let body = body.trim().replace("\r\n", "\n").replace('\n', "\n  ");
                format!("- m{id} {body}")
            })
            .collect();
        if !lines.is_empty() {
            out.push_str(&format!("\n## {title}\n\n{}\n", lines.join("\n")));
        }
    }
    let others: Vec<String> = items
        .iter()
        .filter(|(_, k, _)| !matches!(k.as_str(), "decision" | "constraint" | "fact"))
        .map(|(id, k, body)| format!("- m{id} [{}] {}", text::kind_vi(k), body.trim()))
        .collect();
    if !others.is_empty() {
        out.push_str(&format!("\n## Khác\n\n{}\n", others.join("\n")));
    }
    out
}

/// Ghi qua file tạm rồi đổi tên, để công cụ khác không đọc phải file ghi dở.
fn write_atomic(path: &Path, content: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("md.strix-tmp");
    // File tạm sót lại từ lần Hub tắt giữa chừng bị ghi đè ở đây.
    std::fs::write(&tmp, content)?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

impl Hub {
    /// Xuất trí nhớ dự án ra `.strix/context.md`. Không giữ khoá DB lúc ghi file.
    pub fn export_project_context(&self, project_id: i64) -> Result<Export> {
        let _export = EXPORT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let found = {
            let conn = self.conn();
            let row: Option<(String, String, Option<String>)> = conn
                .query_row(
                    "SELECT name, folder, memory_file_hash FROM projects WHERE id=?1",
                    [project_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            match row {
                None => None,
                Some((name, folder, hash)) => {
                    let items: Vec<(i64, String, String)> = conn
                        .prepare(
                            "SELECT id, kind, text FROM project_memory
                             WHERE project_id=?1 AND status='active' ORDER BY id",
                        )?
                        .query_map([project_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                        .collect::<rusqlite::Result<_>>()?;
                    Some((name, folder, hash, items))
                }
            }
        };
        let Some((name, folder, stored_hash, items)) = found else {
            return Ok(Export::NoFolder);
        };
        let dir = Path::new(&folder);
        if !dir.is_dir() {
            return Ok(Export::NoFolder);
        }
        let path = dir.join(CONTEXT_FILE);
        let existing = std::fs::read(&path).ok();
        if existing.is_none() && items.is_empty() {
            return Ok(Export::Nothing);
        }
        if let Some(bytes) = &existing
            && stored_hash.as_deref() != Some(sha256(bytes).as_str())
        {
            return Ok(Export::EditedByUser(path));
        }
        let content = render(&name, &items);
        let hash = sha256(content.as_bytes());
        if existing.is_some() && stored_hash.as_deref() == Some(hash.as_str()) {
            return Ok(Export::Unchanged);
        }
        write_atomic(&path, &content)?;
        self.conn().execute(
            "UPDATE projects SET memory_file_hash=?2 WHERE id=?1",
            params![project_id, hash],
        )?;
        Ok(Export::Written(path))
    }

    /// Xuất cho một dự án và ghi log kết quả; lỗi không làm hỏng thao tác gọi nó.
    pub fn sync_project_context(&self, project_id: i64) {
        match self.export_project_context(project_id) {
            Ok(Export::Written(p)) => tracing::info!("đã ghi trí nhớ dự án ra {}", p.display()),
            Ok(Export::EditedByUser(p)) => tracing::warn!(
                "{} đã bị sửa tay hoặc không do Strix tạo: không ghi đè; xoá file để Strix ghi lại",
                p.display()
            ),
            Ok(_) => {}
            Err(e) => tracing::warn!("không ghi được trí nhớ dự án #{project_id}: {e}"),
        }
    }

    /// Lúc Hub khởi động: xuất cho mọi dự án (trí nhớ có thể đã đổi trước khi có tính năng này).
    pub fn sync_all_project_contexts(&self) {
        let ids: Vec<i64> = match self
            .conn()
            .prepare("SELECT id FROM projects ORDER BY id")
            .and_then(|mut s| s.query_map([], |r| r.get(0))?.collect())
        {
            Ok(ids) => ids,
            Err(e) => {
                tracing::warn!("không đọc được danh sách dự án: {e}");
                return;
            }
        };
        for id in ids {
            self.sync_project_context(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{db, hub::JoinArgs};

    fn setup(dir: &Path) -> (Hub, String, i64) {
        let h = Hub::new(db::open_in_memory().unwrap(), "http://127.0.0.1:7777");
        let room = h
            .create_room("Nhớ", "thử", Some(dir.to_str().unwrap()), "review")
            .unwrap();
        let out = h
            .join(JoinArgs {
                room: &room.code,
                app: "claude_code",
                label: None,
                model: None,
                folder: None,
                member_key: None,
            })
            .unwrap();
        let key = out.split("member_key = ").nth(1).unwrap().lines().next().unwrap().to_string();
        let project: i64 = h
            .conn()
            .query_row("SELECT project_id FROM rooms WHERE code=?1", [&room.code], |r| r.get(0))
            .unwrap();
        (h, key, project)
    }

    fn memory_id(out: &str) -> i64 {
        out.split(" m").nth(1).unwrap().split(';').next().unwrap().parse().unwrap()
    }

    #[test]
    fn writes_approved_memory_and_respects_manual_edits() {
        let dir = tempfile::tempdir().unwrap();
        let (h, key, project) = setup(dir.path());
        let path = dir.path().join(CONTEXT_FILE);
        // Chưa có trí nhớ nào: không tạo file.
        assert_eq!(h.export_project_context(project).unwrap(), Export::Nothing);
        assert!(!path.exists());

        // Đề xuất chưa duyệt không vào file; duyệt thì vào.
        let m1 = memory_id(&h.remember(&key, "decision", "Dùng SQLite\ncho Hub").unwrap());
        let m2 = memory_id(&h.remember(&key, "constraint", "Không gọi mạng").unwrap());
        assert!(!path.exists());
        h.decide_memory(m1, true).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(&format!("- m{m1} Dùng SQLite\n  cho Hub")), "{text}");
        assert!(text.contains("## Quyết định"), "{text}");
        assert!(!text.contains("Không gọi mạng"), "{text}");
        h.decide_memory(m2, true).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("## Ràng buộc") && text.contains(&format!("- m{m2} Không gọi mạng")), "{text}");
        assert_eq!(h.export_project_context(project).unwrap(), Export::Unchanged);
        // Git đổi xuống dòng sang CRLF (core.autocrlf): không phải sửa tay, vẫn ghi tiếp.
        let crlf = std::fs::read_to_string(&path).unwrap().replace('\n', "\r\n");
        std::fs::write(&path, crlf).unwrap();
        assert_eq!(h.export_project_context(project).unwrap(), Export::Unchanged);

        // Người dùng sửa tay: không ghi đè, kể cả khi trí nhớ đổi.
        std::fs::write(&path, "ghi chú của tôi").unwrap();
        h.forget(&key, m2, "hết đúng").unwrap();
        h.decide_memory(m2, true).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "ghi chú của tôi");
        assert!(matches!(h.export_project_context(project).unwrap(), Export::EditedByUser(_)));

        // Xoá file: Strix ghi lại, không còn mục đã bỏ.
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(h.export_project_context(project).unwrap(), Export::Written(_)));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(&format!("m{m1}")) && !text.contains(&format!("m{m2}")), "{text}");
    }

    #[test]
    fn does_not_overwrite_a_file_strix_did_not_write() {
        let dir = tempfile::tempdir().unwrap();
        let (h, key, _) = setup(dir.path());
        let path = dir.path().join(CONTEXT_FILE);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "file có sẵn").unwrap();
        let m = memory_id(&h.remember(&key, "fact", "Hub chạy cổng 7777").unwrap());
        h.decide_memory(m, true).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "file có sẵn");
    }
}
