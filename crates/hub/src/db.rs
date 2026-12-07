//! Mở SQLite, tạo lược đồ lần đầu và gieo các vai mặc định.

use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{Connection, params};

/// Lược đồ đầy đủ, cùng file với `db/schema.sql` trong repo.
pub const SCHEMA: &str = include_str!("../../../db/schema.sql");

/// Phiên bản lược đồ ghi vào `PRAGMA user_version`.
pub const SCHEMA_VERSION: i64 = 13;

/// Nâng từ v5 lên v6: tệp đính kèm, nhánh git và PR.
const MIGRATE_6: &str = include_str!("../../../db/migrations/006_git_files.sql");
/// Nâng từ v6 lên v7: agent do Strix tự mở.
const MIGRATE_7: &str = include_str!("../../../db/migrations/007_launched_agents.sql");
/// Nâng từ v7 lên v8: duyệt cấp quyền cho agent.
const MIGRATE_8: &str = include_str!("../../../db/migrations/008_permissions.sql");
/// Nâng từ v8 lên v9: thu hồi quy tắc quyền trần (PowerShell...).
const MIGRATE_9: &str = include_str!("../../../db/migrations/009_revoke_bare_tool_rules.sql");
/// Nâng từ v9 lên v10: thu hồi quy tắc Always khớp tiền tố nguy hiểm (phần xoá nằm trong Rust).
const MIGRATE_10: &str = include_str!("../../../db/migrations/010_revoke_risky_prefix_rules.sql");
/// Nâng từ v10 lên v11: quy tắc Always theo vai.
const MIGRATE_11: &str = include_str!("../../../db/migrations/011_role_scoped_rules.sql");
/// Nâng từ v11 lên v12: lỗi đánh thức của agent tách khỏi trạng thái mất kết nối.
const MIGRATE_12: &str = include_str!("../../../db/migrations/012_wake_error.sql");
/// Nâng từ v12 lên v13: phiên cửa sổ ngủ khi nghe quá lâu không có việc.
const MIGRATE_13: &str = include_str!("../../../db/migrations/013_idle_window.sql");

pub fn open(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path).with_context(|| format!("mở {}", path.display()))?;
    prepare(conn)
}

pub fn open_in_memory() -> Result<Connection> {
    prepare(Connection::open_in_memory()?)
}

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
        params![table, column],
        |r| r.get(0),
    )?)
}

fn prepare(conn: Connection) -> Result<Connection> {
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "busy_timeout", 5000)?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version == 0 {
        conn.execute_batch(SCHEMA).context("tạo lược đồ")?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        seed_roles(&conn)?;
    } else if (5..SCHEMA_VERSION).contains(&version) {
        if version <= 5 {
            conn.execute_batch(&format!("BEGIN;{MIGRATE_6};COMMIT;"))
                .context("nâng lược đồ lên v6")?;
        }
        if version <= 6 {
            conn.execute_batch(&format!("BEGIN;{MIGRATE_7};COMMIT;"))
                .context("nâng lược đồ lên v7")?;
        }
        if version <= 7 {
            conn.execute_batch(&format!("BEGIN;{MIGRATE_8};COMMIT;"))
                .context("nâng lược đồ lên v8")?;
        }
        if version <= 8 {
            conn.execute_batch(&format!("BEGIN;{MIGRATE_9};COMMIT;"))
                .context("nâng lược đồ lên v9")?;
        }
        if version <= 9 {
            conn.execute_batch(&format!("BEGIN;{MIGRATE_10};COMMIT;"))
                .context("nâng lược đồ lên v10")?;
            crate::permissions::revoke_risky_prefix_rules(&conn)
                .context("thu hồi quy tắc khớp tiền tố nguy hiểm")?;
        }
        // Test dựng lược đồ cũ từ schema.sql hiện tại nên cột có thể đã có sẵn.
        if !has_column(&conn, "permission_rules", "role_id")? {
            conn.execute_batch(&format!("BEGIN;{MIGRATE_11};COMMIT;"))
                .context("nâng lược đồ lên v11")?;
        }
        if !has_column(&conn, "members", "wake_error")? {
            conn.execute_batch(&format!("BEGIN;{MIGRATE_12};COMMIT;"))
                .context("nâng lược đồ lên v12")?;
        }
        if !has_column(&conn, "members", "slept_at")? {
            conn.execute_batch(&format!("BEGIN;{MIGRATE_13};COMMIT;"))
                .context("nâng lược đồ lên v13")?;
        }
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
        name: "Designer",
        icon: "pen",
        color: "rev",
        template: "designer",
        instructions: "Bạn là Designer. Thiết kế giao diện bằng file HTML tự chứa trong .strix/canvas/<page>/<Tên>.html của thư mục dự án (mỗi thư mục con là một page, mỗi file là một artboard). Không tải script hay font từ mạng ngoài. Báo DONE kèm đường dẫn file. Comment của người dùng trên canvas đến dưới dạng tin có vị trí file và selector.",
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
    // Vai Designer mẫu của bản cũ trỏ tới canvas/ ở gốc dự án: chuyển sang .strix/canvas/
    // nếu người dùng chưa sửa hướng dẫn.
    if let Some(designer) = ROLES.iter().find(|r| r.name == "Designer") {
        let old = designer.instructions.replace(".strix/canvas/", "canvas/");
        conn.execute(
            "UPDATE roles SET instructions = ?1 WHERE name = 'Designer' AND instructions = ?2",
            params![designer.instructions, old],
        )?;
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
    fn migrates_v5_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v5.db");
        {
            let conn = Connection::open(&path).unwrap();
            // Lược đồ v5 = lược đồ hiện tại trừ phần thêm ở v6.
            // Git trên Windows (core.autocrlf) có thể checkout schema.sql với CRLF.
            let v5 = SCHEMA
                .replace("\r\n", "\n")
                .replace("  git_branch  TEXT,                         -- nhánh trong thư mục của phiên (worktree), Hub tự đọc\n", "")
                .replace("  effort      TEXT,                         -- mức effort đã chọn khi Strix mở agent\n", "");
            let cut = v5.find("-- File agent gửi").unwrap();
            let end = v5.find("-- Token cục bộ Hub").unwrap();
            let v5 = format!("{}{}", &v5[..cut], &v5[end..]);
            conn.execute_batch(&v5).unwrap();
            conn.pragma_update(None, "user_version", 5).unwrap();
        }
        let conn = open(&path).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        conn.execute("UPDATE members SET git_branch = 'x'", [])
            .unwrap();
        conn.query_row("SELECT count(*) FROM permission_rules", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap();
        let n: i64 = conn
            .query_row(
                "SELECT count(*) FROM roles WHERE name = 'Designer'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn migrates_v7_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v7.db");
        {
            let conn = Connection::open(&path).unwrap();
            // Lược đồ v7 = lược đồ hiện tại trừ hai bảng quyền thêm ở v8.
            let v7 = SCHEMA.replace("\r\n", "\n");
            let cut = v7.find("-- Yêu cầu cấp quyền của agent").unwrap();
            let end = v7.find("-- Token cục bộ Hub").unwrap();
            let v7 = format!("{}{}", &v7[..cut], &v7[end..]);
            conn.execute_batch(&v7).unwrap();
            conn.pragma_update(None, "user_version", 7).unwrap();
            assert!(
                conn.prepare("SELECT 1 FROM permission_requests").is_err(),
                "lược đồ v7 giả lập không được có bảng quyền"
            );
        }
        let conn = open(&path).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        for t in ["permission_requests", "permission_rules"] {
            conn.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap();
        }
    }

    #[test]
    fn migrates_v8_database_revokes_bare_tool_rules() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v8.db");
        {
            let conn = open(&path).unwrap();
            conn.pragma_update(None, "user_version", 8).unwrap();
            conn.execute_batch(
                "INSERT INTO projects(id, name, folder) VALUES (1, 'p', 'C:/p'), (2, 'q', 'C:/q'), (3, 'r', 'C:/r');
                 INSERT INTO rooms(id, code, project_id, name) VALUES (1, 'aaa', 1, 'mở'), (2, 'bbb', 2, 'khác'), (3, 'ccc', 3, 'đã đóng');
                 INSERT INTO permission_rules(project_id, provider, rule, scope) VALUES
                   (1, 'claude_code', 'PowerShell', 'always'),
                   (1, 'claude_code', 'PowerShell', 'once'),
                   (1, 'claude_code', 'PowerShell(git status:*)', 'always'),
                   (1, 'claude_code', 'WebFetch', 'always'),
                   (1, 'antigravity', 'command(git)', 'always'),
                   (3, 'claude_code', 'PowerShell', 'always');",
            )
            .unwrap();
            conn.execute("UPDATE rooms SET status='closed' WHERE id=3", [])
                .unwrap();
        }
        let conn = open(&path).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        let rules: Vec<String> = conn
            .prepare("SELECT rule FROM permission_rules ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            rules,
            ["PowerShell(git status:*)", "WebFetch", "command(git)"]
        );
        // Phòng mở của dự án bị ảnh hưởng được báo; dự án chỉ còn phòng đóng thì báo phòng đó.
        let events: Vec<(i64, String)> = conn
            .prepare("SELECT room_id, body FROM messages WHERE kind='event'")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let mut rooms: Vec<i64> = events.iter().map(|e| e.0).collect();
        rooms.sort();
        assert_eq!(rooms, [1, 3], "{events:?}");
        assert!(events.iter().all(|e| e.1.contains("PowerShell")), "{events:?}");
    }

    #[test]
    fn upgrades_stock_designer_instructions_only() {
        let conn = open_in_memory().unwrap();
        let new: String = conn
            .query_row(
                "SELECT instructions FROM roles WHERE name='Designer'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(new.contains(".strix/canvas/"));
        let old = new.replace(".strix/canvas/", "canvas/");
        conn.execute(
            "UPDATE roles SET instructions=?1 WHERE name='Designer'",
            [&old],
        )
        .unwrap();
        seed_roles(&conn).unwrap();
        let after: String = conn
            .query_row(
                "SELECT instructions FROM roles WHERE name='Designer'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(after, new);
        // Hướng dẫn người dùng đã sửa thì giữ nguyên.
        conn.execute(
            "UPDATE roles SET instructions='tuỳ chỉnh' WHERE name='Designer'",
            [],
        )
        .unwrap();
        seed_roles(&conn).unwrap();
        let kept: String = conn
            .query_row(
                "SELECT instructions FROM roles WHERE name='Designer'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kept, "tuỳ chỉnh");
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
    #[test]
    fn migrates_v11_database_adds_wake_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v11.db");
        {
            let conn = open(&path).unwrap();
            conn.execute_batch(
                "ALTER TABLE members DROP COLUMN wake_error;
                 ALTER TABLE members DROP COLUMN wake_error_at;",
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 11).unwrap();
        }
        let conn = open(&path).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        assert!(has_column(&conn, "members", "wake_error").unwrap());
        assert!(has_column(&conn, "members", "wake_error_at").unwrap());
    }

    #[test]
    fn migrates_v12_database_adds_idle_columns() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v12.db");
        {
            let conn = open(&path).unwrap();
            conn.execute_batch(
                "ALTER TABLE members DROP COLUMN idle_since;
                 ALTER TABLE members DROP COLUMN slept_at;",
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 12).unwrap();
        }
        let conn = open(&path).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        assert!(has_column(&conn, "members", "idle_since").unwrap());
        assert!(has_column(&conn, "members", "slept_at").unwrap());
    }

    #[test]
    fn migrates_v10_database_adds_role_scope() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v10.db");
        {
            let conn = open(&path).unwrap();
            conn.execute_batch(
                "ALTER TABLE permission_rules DROP COLUMN role_id;
                 INSERT INTO projects(id, name, folder) VALUES (1, 'p', 'C:/p');
                 INSERT INTO permission_rules(project_id, provider, rule, scope)
                   VALUES (1, 'claude_code', 'Bash(cargo test:*)', 'always');",
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 10).unwrap();
        }
        let conn = open(&path).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        // Quy tắc cũ giữ nguyên và là quy tắc cả dự án.
        let role: Option<i64> = conn
            .query_row("SELECT role_id FROM permission_rules", [], |r| r.get(0))
            .unwrap();
        assert_eq!(role, None);
        // Xoá vai thì quy tắc của vai đi theo, không thành quy tắc cả dự án.
        conn.execute_batch(
            "INSERT INTO roles(id, name, icon, instructions) VALUES (99, 'Tạm', 'x', '');
             INSERT INTO permission_rules(project_id, provider, rule, scope, role_id)
               VALUES (1, 'claude_code', 'Bash(npm test:*)', 'always', 99);
             DELETE FROM roles WHERE id = 99;",
        )
        .unwrap();
        let n: i64 = conn
            .query_row("SELECT count(*) FROM permission_rules", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn migrates_v9_database_revokes_risky_prefix_rules() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v9.db");
        {
            let conn = open(&path).unwrap();
            conn.pragma_update(None, "user_version", 9).unwrap();
            conn.execute_batch(
                "INSERT INTO projects(id, name, folder) VALUES (1, 'p', 'C:/p'), (2, 'q', 'C:/q');
                 INSERT INTO rooms(id, code, project_id, name) VALUES (1, 'aaa', 1, 'mở'), (2, 'bbb', 2, 'đã đóng');
                 INSERT INTO permission_rules(project_id, provider, rule, scope) VALUES
                   (1, 'claude_code', 'Bash(git push:*)', 'always'),
                   (1, 'claude_code', 'Bash(git status:*)', 'always'),
                   (1, 'claude_code', 'Bash(git push origin main)', 'always'),
                   (1, 'claude_code', 'PowerShell(Remove-Item:*)', 'always'),
                   (1, 'claude_code', 'Bash(git:*)', 'once'),
                   (1, 'antigravity', 'command(git)', 'always'),
                   (2, 'claude_code', 'Bash(rm:*)', 'always');",
            )
            .unwrap();
            conn.execute("UPDATE rooms SET status='closed' WHERE id=2", [])
                .unwrap();
        }
        let conn = open(&path).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        let rules: Vec<String> = conn
            .prepare("SELECT rule FROM permission_rules ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            rules,
            [
                "Bash(git status:*)",
                "Bash(git push origin main)",
                "Bash(git:*)",
                "command(git)"
            ]
        );
        let events = |room: i64| -> Vec<String> {
            conn.prepare("SELECT body FROM messages WHERE room_id = ?1 AND kind = 'event'")
                .unwrap()
                .query_map([room], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let e1 = events(1);
        assert_eq!(e1.len(), 1, "{e1:?}");
        assert!(e1[0].contains("Bash(git push:*)") && e1[0].contains("PowerShell(Remove-Item:*)"));
        assert!(!e1[0].contains("git status"));
        // Dự án không còn phòng mở: báo vào phòng mới nhất.
        let e2 = events(2);
        assert_eq!(e2.len(), 1, "{e2:?}");
        assert!(e2[0].contains("Bash(rm:*)"));
    }
}
