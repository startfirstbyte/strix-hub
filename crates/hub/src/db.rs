//! Mở SQLite, tạo lược đồ lần đầu và gieo các vai mặc định.

use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{Connection, params};

/// Lược đồ đầy đủ, cùng file với `db/schema.sql` trong repo.
pub const SCHEMA: &str = include_str!("../../../db/schema.sql");

/// Phiên bản lược đồ ghi vào `PRAGMA user_version`.
pub const SCHEMA_VERSION: i64 = 5;

pub fn open(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path).with_context(|| format!("mở {}", path.display()))?;
    prepare(conn)
}

pub fn open_in_memory() -> Result<Connection> {
    prepare(Connection::open_in_memory()?)
}

fn prepare(conn: Connection) -> Result<Connection> {
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "busy_timeout", 5000)?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version == 0 {
        conn.execute_batch(SCHEMA).context("tạo lược đồ")?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        seed_roles(&conn)?;
    } else if version != SCHEMA_VERSION {
        anyhow::bail!(
            "database đang ở lược đồ {version}, bản này cần {SCHEMA_VERSION}; chưa có migration"
        );
    }
    Ok(conn)
}

/// Mã mẫu của vai thư ký.
pub const SECRETARY_TEMPLATE: &str = "secretary";

struct RoleSeed {
    name: &'static str,
    icon: &'static str,
    color: &'static str,
    template: &'static str,
    instructions: &'static str,
}

const ROLES: &[RoleSeed] = &[
    RoleSeed {
        name: "Architect",
        icon: "compass",
        color: "arch",
        template: "architect",
        instructions: "Bạn là Architect. Chia việc thành các bước nhỏ, chọn hướng kỹ thuật, ghi quyết định bằng hub_note(kind=decision). Không tự sửa code; giao bước cho vai khác bằng hub_handoff.",
    },
    RoleSeed {
        name: "Coder",
        icon: "code",
        color: "coder",
        template: "coder",
        instructions: "Bạn là Coder. Làm các bước được giao, sửa code trong thư mục dự án. Báo tiến độ bằng tin DONE/WIP kèm đường dẫn file, không dán code vào tin.",
    },
    RoleSeed {
        name: "Reviewer",
        icon: "eye",
        color: "rev",
        template: "reviewer",
        instructions: "Bạn là Reviewer. Đọc thay đổi khi được gọi, chỉ ra lỗi và rủi ro cụ thể (file:dòng). Không sửa code. Không có gì để nói thì không gửi tin.",
    },
    RoleSeed {
        name: "Tester",
        icon: "flask",
        color: "test",
        template: "tester",
        instructions: "Bạn là Tester. Viết và chạy test cho phần được giao, báo kết quả ngắn gọn: bao nhiêu test, cái nào hỏng, vì sao.",
    },
    RoleSeed {
        name: "Thư ký",
        icon: "notes",
        color: "accent",
        template: SECRETARY_TEMPLATE,
        instructions: "Bạn là thư ký. Không nói trong phòng, không sửa file. Đọc các tin mới rồi gọi hub_digest một lần: for_user là bản tin tiếng Việt dễ hiểu cho người dùng theo bốn mục Cần bạn, Đang làm, Đã quyết định, Ai đang chờ ai; for_agents là tóm tắt gọn cho agent (mục tiêu, quyết định, ai làm gì, câu hỏi mở).",
    },
];

fn seed_roles(conn: &Connection) -> Result<()> {
    let mut stmt = conn.prepare(
        "INSERT OR IGNORE INTO roles(name, icon, color, template_id, instructions) VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for r in ROLES {
        stmt.execute(params![r.name, r.icon, r.color, r.template, r.instructions])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_applies_and_seeds_roles() {
        let conn = open_in_memory().unwrap();
        let n: i64 = conn
            .query_row("SELECT count(*) FROM roles", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, ROLES.len() as i64);
    }

    #[test]
    fn reopening_keeps_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.db");
        open(&path)
            .unwrap()
            .execute("INSERT INTO settings VALUES ('k','v')", [])
            .unwrap();
        let conn = open(&path).unwrap();
        let v: String = conn
            .query_row("SELECT value FROM settings WHERE key='k'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, "v");
    }
}
