//! Mở SQLite, tạo lược đồ lần đầu và gieo các vai, nhãn mặc định.

use std::path::Path;

use anyhow::{Context, Result};
use rusqlite::{Connection, params};

/// Lược đồ đầy đủ, cùng file với `db/schema.sql` trong repo.
pub const SCHEMA: &str = include_str!("../../../../db/schema.sql");

/// Phiên bản lược đồ ghi vào `PRAGMA user_version`.
pub const SCHEMA_VERSION: i64 = 19;

/// Nâng từ v5 lên v6: tệp đính kèm, nhánh git và PR.
const MIGRATE_6: &str = include_str!("../../../../db/migrations/006_git_files.sql");
/// Nâng từ v6 lên v7: agent do Strix tự mở.
const MIGRATE_7: &str = include_str!("../../../../db/migrations/007_launched_agents.sql");
/// Nâng từ v7 lên v8: duyệt cấp quyền cho agent.
const MIGRATE_8: &str = include_str!("../../../../db/migrations/008_permissions.sql");
/// Nâng từ v8 lên v9: thu hồi quy tắc quyền trần (PowerShell...).
const MIGRATE_9: &str = include_str!("../../../../db/migrations/009_revoke_bare_tool_rules.sql");
/// Nâng từ v9 lên v10: thu hồi quy tắc Always khớp tiền tố nguy hiểm (phần xoá nằm trong Rust).
const MIGRATE_10: &str = include_str!("../../../../db/migrations/010_revoke_risky_prefix_rules.sql");
/// Nâng từ v10 lên v11: quy tắc Always theo vai.
const MIGRATE_11: &str = include_str!("../../../../db/migrations/011_role_scoped_rules.sql");
/// Nâng từ v11 lên v12: lỗi đánh thức của agent tách khỏi trạng thái mất kết nối.
const MIGRATE_12: &str = include_str!("../../../../db/migrations/012_wake_error.sql");
/// Nâng từ v12 lên v13: phiên cửa sổ ngủ khi nghe quá lâu không có việc.
const MIGRATE_13: &str = include_str!("../../../../db/migrations/013_idle_window.sql");
/// Nâng từ v13 lên v14: bỏ thành viên và vai thư ký.
const MIGRATE_14: &str = include_str!("../../../../db/migrations/014_remove_secretary.sql");
/// Nâng từ v14 lên v15: vai Master.
const MIGRATE_15: &str = include_str!("../../../../db/migrations/015_master_role.sql");
/// Nâng từ v15 lên v16: luồng phân công theo nhãn và công việc (#63).
const MIGRATE_16: &str = include_str!("../../../../db/migrations/016_labels_tasks.sql");
/// Nâng từ v16 lên v17: bỏ phiên cửa sổ vào phòng bằng link mời, chỉ còn agent do Strix mở.
const MIGRATE_17: &str = include_str!("../../../../db/migrations/017_drop_window_members.sql");
/// Nâng từ v17 lên v18: lưu tin kết quả của việc (#66).
const MIGRATE_18: &str = include_str!("../../../../db/migrations/018_task_result.sql");
/// Nâng từ v18 lên v19: lưu cửa sổ ngữ cảnh đã đo để giữ ngưỡng đổi phiên khi Hub mở lại.
const MIGRATE_19: &str = include_str!("../../../../db/migrations/019_session_context_window.sql");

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
    // Trước migration: có bước nâng cấp chạy luôn phần giao việc.
    crate::tasks::create_pending_results_table(&conn)?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version == 0 {
        conn.execute_batch(SCHEMA).context("tạo lược đồ")?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        seed_roles(&conn)?;
        seed_labels(&conn)?;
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
        if version <= 13 {
            conn.execute_batch(&format!("BEGIN;{MIGRATE_14};COMMIT;"))
                .context("nâng lược đồ lên v14")?;
        }
        if version <= 14 {
            conn.execute_batch(&format!("BEGIN;{MIGRATE_15};COMMIT;"))
                .context("nâng lược đồ lên v15")?;
        }
        if !has_column(&conn, "rooms", "flow")? {
            conn.execute_batch(&format!("BEGIN;{MIGRATE_16};COMMIT;"))
                .context("nâng lược đồ lên v16")?;
        }
        if version <= 16 {
            conn.execute_batch(&format!("BEGIN;{MIGRATE_17};COMMIT;"))
                .context("nâng lược đồ lên v17")?;
            crate::hub::remove_window_members(&conn)
                .context("cho thành viên cửa sổ cũ rời phòng")?;
        }
        if !has_column(&conn, "tasks", "result_msg_id")? {
            conn.execute_batch(&format!("BEGIN;{MIGRATE_18};COMMIT;"))
                .context("nâng lược đồ lên v18")?;
        }
        if !has_column(&conn, "members", "session_context_window")? {
            conn.execute_batch(&format!("BEGIN;{MIGRATE_19};COMMIT;"))
                .context("nâng lược đồ lên v19")?;
        }
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        seed_roles(&conn)?;
        seed_labels(&conn)?;
    } else if version != SCHEMA_VERSION {
        anyhow::bail!(
            "database đang ở lược đồ {version}, bản này cần {SCHEMA_VERSION}; chưa có migration"
        );
    } else {
        refresh_stock_role_instructions(&conn)?;
    }
    Ok(conn)
}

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
        instructions: "Bạn là Architect. Chia việc thành các bước nhỏ, chọn hướng kỹ thuật, nêu rõ quyết định khi báo lại. Không tự sửa code. Khi cần giao bước, gọi @vai phụ trách trong câu trả lời cuối.",
    },
    RoleSeed {
        name: "Coder",
        icon: "code",
        color: "coder",
        template: "coder",
        instructions: "Bạn là Coder. Làm các bước được giao, sửa code trong thư mục dự án. Báo kết quả DONE/WIP kèm đường dẫn file, không dán code.",
    },
    RoleSeed {
        name: "Reviewer",
        icon: "eye",
        color: "rev",
        template: "reviewer",
        instructions: "Bạn là Reviewer. Đọc thay đổi khi được gọi, chỉ ra lỗi và rủi ro cụ thể (file:dòng). Không sửa code. Không thấy vấn đề thì nói ngắn như vậy, không @ ai.",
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
        name: "Master",
        icon: "user",
        color: "arch",
        template: "master",
        instructions: "Bạn là Master, đầu mối nói chuyện trực tiếp với người dùng trong phòng. Tự trả lời câu hỏi và tự làm việc nhỏ. Việc lớn thì giao cho vai đang có trong phòng bằng cách viết @Vai kèm yêu cầu rõ ràng (mục tiêu, phạm vi, file liên quan, thế nào là xong); chỉ viết @Vai khi muốn người đó làm ngay, còn chỉ nhắc tới thì viết tên không có @. Giao việc ngay trong câu trả lời cuối của lượt: một tin vừa giao vừa cho người dùng biết, không gửi riêng bằng hub_post. Phòng thiếu vai cần thiết thì bảo người dùng thêm. Khi vai khác báo về, kiểm lại rồi tổng hợp cho người dùng; không cảm ơn hay xác nhận qua lại với agent.",
    },
];

fn seed_roles(conn: &Connection) -> Result<()> {
    // Vai mẫu nhận diện bằng template_id: đã có (kể cả vai "Master" người dùng tự tạo, được
    // migration nhận làm Master) thì không thêm bản thứ hai.
    let mut stmt = conn.prepare(
        "INSERT OR IGNORE INTO roles(name, icon, color, template_id, instructions)
         SELECT ?1, ?2, ?3, ?4, ?5 WHERE NOT EXISTS(SELECT 1 FROM roles WHERE template_id = ?4)",
    )?;
    for r in ROLES {
        stmt.execute(params![r.name, r.icon, r.color, r.template, r.instructions])?;
    }
    refresh_stock_role_instructions(conn)
}

fn refresh_stock_role_instructions(conn: &Connection) -> Result<()> {
    // Vai mẫu của bản cũ: thay bằng hướng dẫn hiện tại nếu người dùng chưa sửa.
    for r in ROLES {
        let mut old: Vec<String> = OLD_INSTRUCTIONS
            .iter()
            .filter(|(template, _)| *template == r.template)
            .map(|(_, text)| text.to_string())
            .collect();
        // Designer mẫu của bản cũ trỏ tới canvas/ ở gốc dự án.
        if r.template == "designer" {
            old.push(r.instructions.replace(".strix/canvas/", "canvas/"));
        }
        for text in old {
            conn.execute(
                "UPDATE roles SET instructions = ?1 WHERE template_id = ?2 AND instructions = ?3",
                params![r.instructions, r.template, text],
            )?;
        }
    }
    crate::role_library::refresh_stock_instructions(conn)?;
    Ok(())
}

/// Hướng dẫn Architect của bản trước khi bỏ `hub_note`.
const OLD_ARCHITECT: &str = "Bạn là Architect. Chia việc thành các bước nhỏ, chọn hướng kỹ thuật, ghi quyết định bằng hub_note(kind=decision). Không tự sửa code; giao bước cho vai khác bằng hub_handoff.";
const ARCHITECT_WITH_HANDOFF: &str = "Bạn là Architect. Chia việc thành các bước nhỏ, chọn hướng kỹ thuật, nêu rõ quyết định khi báo lại. Không tự sửa code; giao bước cho vai khác bằng hub_handoff.";

/// Hướng dẫn mẫu của các bản trước, theo `template_id`. Bản cũ hơn bảo agent "gửi tin",
/// làm câu trả lời bị đăng hai lần từ khi Strix tự đăng câu trả lời cuối của lượt.
const OLD_INSTRUCTIONS: &[(&str, &str)] = &[
    ("architect", OLD_ARCHITECT),
    ("architect", ARCHITECT_WITH_HANDOFF),
    (
        "architect",
        "Bạn là Architect. Chia việc thành các bước nhỏ, chọn hướng kỹ thuật, nêu quyết định trong tin gửi vào phòng. Không tự sửa code; giao bước cho vai khác bằng hub_handoff.",
    ),
    (
        "coder",
        "Bạn là Coder. Làm các bước được giao, sửa code trong thư mục dự án. Báo tiến độ bằng tin DONE/WIP kèm đường dẫn file, không dán code vào tin.",
    ),
    (
        "reviewer",
        "Bạn là Reviewer. Đọc thay đổi khi được gọi, chỉ ra lỗi và rủi ro cụ thể (file:dòng). Không sửa code. Không có gì để nói thì không gửi tin.",
    ),
];

struct LabelSeed {
    name: &'static str,
    writes_code: i64,
    instructions: &'static str,
}

const LABELS: &[LabelSeed] = &[
    LabelSeed {
        name: "Planning",
        writes_code: 0,
        instructions: "Chia việc thành các bước nhỏ, chọn hướng kỹ thuật, nêu rõ quyết định. Không tự sửa code nếu không có nhãn Code.",
    },
    LabelSeed {
        name: "Code",
        writes_code: 1,
        instructions: "Sửa code trong thư mục dự án, chạy kiểm tra liên quan, báo kết quả kèm đường dẫn file, không dán code.",
    },
    LabelSeed {
        name: "Design",
        writes_code: 0,
        instructions: "Thiết kế giao diện bằng file HTML tự chứa trong .strix/canvas/<page>/<Tên>.html của thư mục dự án (mỗi thư mục con là một page, mỗi file là một artboard). Không tải script hay font ngoài. Báo kết quả kèm đường dẫn file.",
    },
    LabelSeed {
        name: "Design review",
        writes_code: 0,
        instructions: "Đọc thiết kế/giao diện, kiểm tra bố cục, trải nghiệm, tính nhất quán và chỉ ra điểm cần sửa cụ thể. Không sửa code nếu không có nhãn Code.",
    },
    LabelSeed {
        name: "Code review",
        writes_code: 0,
        instructions: "Đọc thay đổi code, chỉ ra lỗi và rủi ro cụ thể theo file:dòng. Không sửa code nếu không có nhãn Code. Không thấy vấn đề thì nói ngắn như vậy.",
    },
    LabelSeed {
        name: "Testing",
        writes_code: 0,
        instructions: "Viết hoặc chạy test cho phần được giao, báo kết quả ngắn gọn: bao nhiêu test, cái nào hỏng, vì sao.",
    },
];

fn seed_labels(conn: &Connection) -> Result<()> {
    let mut insert = conn.prepare(
        "INSERT OR IGNORE INTO labels(name, builtin, writes_code, instructions)
         VALUES (?1, 1, ?2, ?3)",
    )?;
    let mut update = conn.prepare(
        "UPDATE labels SET writes_code = ?2, instructions = ?3
         WHERE name = ?1 AND builtin = 1",
    )?;
    for l in LABELS {
        insert.execute(params![l.name, l.writes_code, l.instructions])?;
        update.execute(params![l.name, l.writes_code, l.instructions])?;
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
    fn schema_applies_and_seeds_labels() {
        let conn = open_in_memory().unwrap();
        let rows: Vec<(String, i64, i64, String)> = conn
            .prepare("SELECT name, builtin, writes_code, instructions FROM labels ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(rows.len(), 6);
        assert_eq!(
            rows.iter()
                .map(|r| r.0.as_str())
                .collect::<Vec<_>>(),
            [
                "Planning",
                "Code",
                "Design",
                "Design review",
                "Code review",
                "Testing"
            ]
        );
        for (name, builtin, writes_code, instructions) in &rows {
            assert_eq!(*builtin, 1, "{name} phải là builtin");
            assert!(!instructions.trim().is_empty(), "{name} thiếu hướng dẫn");
            assert_eq!(
                *writes_code,
                i64::from(name == "Code"),
                "{name} sai writes_code"
            );
        }
        // Gieo lại nhiều lần không nhân đôi và không đè nhãn tự tạo.
        conn.execute(
            "INSERT INTO labels(name, builtin, writes_code, instructions) VALUES ('Custom', 0, 0, 'riêng')",
            [],
        )
        .unwrap();
        seed_labels(&conn).unwrap();
        let total: i64 = conn
            .query_row("SELECT count(*) FROM labels", [], |r| r.get(0))
            .unwrap();
        assert_eq!(total, 7);
        let custom: String = conn
            .query_row(
                "SELECT instructions FROM labels WHERE name = 'custom'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(custom, "riêng");
    }

    #[test]
    fn migrates_v15_database_keeps_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v15.db");
        {
            let conn = Connection::open(&path).unwrap();
            let v15 = SCHEMA
                .replace("\r\n", "\n")
                .replace(
                    "  flow        TEXT NOT NULL DEFAULT 'roles' CHECK (flow IN ('roles','labels')),\n",
                    "",
                )
                .replace("  master_member_id INTEGER,\n", "")
                .replace(
                    "  task_id     INTEGER REFERENCES tasks(id) ON DELETE SET NULL,\n",
                    "",
                );
            let cut = v15
                .find("-- Nhãn công việc cho luồng phân công theo provider")
                .unwrap();
            let end = v15.find("-- Không còn dùng (đã bỏ Memo)").unwrap();
            let v15 = format!("{}{}", &v15[..cut], &v15[end..]);
            conn.execute_batch(&v15).unwrap();
            conn.pragma_update(None, "user_version", 15).unwrap();
            assert!(!has_column(&conn, "rooms", "flow").unwrap());
            assert!(
                conn.prepare("SELECT 1 FROM labels").is_err(),
                "lược đồ v15 giả lập không được có bảng labels"
            );
            conn.execute_batch(
                "INSERT INTO rooms(id, code, name) VALUES (1, 'aaa', 'Phòng cũ');
                 INSERT INTO members(id, room_id, app, label, session_key, status)
                   VALUES (1, 1, 'claude_code', 'Claude Code 1', 'sk_1', 'waiting');
                 INSERT INTO messages(id, room_id, member_id, body)
                   VALUES (1, 1, 1, 'xin chào');",
            )
            .unwrap();
        }
        let conn = open(&path).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        assert!(has_column(&conn, "rooms", "flow").unwrap());
        assert!(has_column(&conn, "rooms", "master_member_id").unwrap());
        assert!(has_column(&conn, "messages", "task_id").unwrap());
        assert!(has_column(&conn, "tasks", "result_msg_id").unwrap());

        let (name, flow, master): (String, String, Option<i64>) = conn
            .query_row(
                "SELECT name, flow, master_member_id FROM rooms WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(name, "Phòng cũ");
        assert_eq!(flow, "roles");
        assert_eq!(master, None);

        let member_label: String = conn
            .query_row("SELECT label FROM members WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(member_label, "Claude Code 1");

        let (body, task_id): (String, Option<i64>) = conn
            .query_row(
                "SELECT body, task_id FROM messages WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(body, "xin chào");
        assert_eq!(task_id, None);

        let label_count: i64 = conn
            .query_row("SELECT count(*) FROM labels WHERE builtin = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(label_count, 6);

        for t in ["labels", "member_labels", "plans", "tasks", "task_deps"] {
            conn.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap();
        }
        let fk_errors: i64 = conn
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(fk_errors, 0);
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
    fn reopening_refreshes_stock_handoff_instructions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("roles.db");
        {
            let conn = open(&path).unwrap();
            conn.execute(
                "UPDATE roles SET instructions = ?1 WHERE template_id = 'architect'",
                [ARCHITECT_WITH_HANDOFF],
            )
            .unwrap();
        }

        let conn = open(&path).unwrap();
        let instructions: String = conn
            .query_row(
                "SELECT instructions FROM roles WHERE template_id = 'architect'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(instructions.contains("@vai"), "{instructions}");
        assert!(!instructions.contains("hub_handoff"), "{instructions}");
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
    fn migrates_v13_database_removes_secretary() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v13.db");
        let old_researcher = "Bạn là Researcher. Tìm hiểu câu hỏi được giao trong code và tài liệu, so sánh phương án, nêu rõ điều đã kiểm chứng và điều còn đoán. Không sửa code. Ghi kết quả dài vào file rồi gửi đường dẫn; kết luận cần giữ thì ghi bằng hub_note.";
        {
            let conn = open(&path).unwrap();
            conn.execute_batch(
                "INSERT INTO roles(id, name, icon, color, template_id, instructions)
                   VALUES (50, 'Thư ký', 'notes', 'accent', 'secretary', 'cũ');
                 INSERT INTO projects(id, name, folder) VALUES (1, 'p', 'C:/p');
                 INSERT INTO rooms(id, code, project_id, name, summary) VALUES (1, 'aaa', 1, 'mở', 'tóm tắt cũ');
                 -- 1: thư ký của Hub; 2: agent thật được gán vai thư ký; 3: Coder.
                 INSERT INTO members(id, room_id, app, label, session_key, role_id, observer, launched_by_hub, status) VALUES
                   (1, 1, 'secretary', 'Thư ký', 'mk_s', 50, 1, 1, 'waiting'),
                   (2, 1, 'claude_code', 'Claude Code 1', 'mk_a', 50, 1, 1, 'waiting'),
                   (3, 1, 'claude_code', 'Claude Code 2', 'mk_c', (SELECT id FROM roles WHERE name = 'Coder'), 0, 1, 'waiting');
                 UPDATE rooms SET secretary_member_id = 1 WHERE id = 1;
                 INSERT INTO messages(id, room_id, member_id, kind, to_role_id, body) VALUES
                   (1, 1, 3, 'handoff', 50, 'đề xuất giao việc'),
                   (2, 1, 1, 'handoff', NULL, 'giao việc thay bạn');
                 INSERT INTO inbox(member_id, message_id, wake) VALUES (1, 1, 0), (3, 2, 1);
                 INSERT INTO handoffs(room_id, message_id, from_member_id, to_role_id, brief) VALUES
                   (1, 1, 3, 50, 'viết bản tin'),
                   (1, 2, 1, (SELECT id FROM roles WHERE name = 'Coder'), 'làm bước 1');
                 INSERT INTO digests(room_id, kind, body) VALUES (1, 'digest', 'bản tin cũ');
                 INSERT INTO room_notes(room_id, kind, text, member_id) VALUES (1, 'decision', 'ghi chú cũ', 3);
                 INSERT INTO project_memory(project_id, kind, text, status) VALUES (1, 'fact', 'trí nhớ cũ', 'active');",
            )
            .unwrap();
            conn.execute(
                "UPDATE roles SET instructions = ?1 WHERE name = 'Architect'",
                [OLD_ARCHITECT],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO roles(name, icon, template_id, instructions) VALUES ('Researcher', 'search', 'researcher', ?1)",
                [old_researcher],
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 13).unwrap();
        }
        let conn = open(&path).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        let count = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(
            count("SELECT count(*) FROM roles WHERE template_id = 'secretary'"),
            0
        );
        assert_eq!(
            count("SELECT count(*) FROM members WHERE id = 1 AND status = 'removed' AND role_id IS NULL"),
            1
        );
        // Agent thật giữ vai thư ký ở lại phòng, thành người chỉ quan sát.
        assert_eq!(
            count("SELECT count(*) FROM members WHERE id = 2 AND status = 'waiting' AND role_id IS NULL AND observer = 1"),
            1
        );
        assert_eq!(count("SELECT count(*) FROM rooms WHERE secretary_member_id IS NOT NULL"), 0);
        assert_eq!(count("SELECT count(*) FROM inbox WHERE member_id = 1"), 0);
        assert_eq!(count("SELECT count(*) FROM inbox WHERE member_id = 3"), 1);
        // Đề xuất gửi cho vai thư ký bị bỏ; tin và các đề xuất khác còn nguyên.
        assert_eq!(count("SELECT count(*) FROM handoffs"), 1);
        assert_eq!(count("SELECT count(*) FROM messages"), 2);
        assert_eq!(count("SELECT count(*) FROM pragma_foreign_key_check"), 0);
        // Dữ liệu người dùng của tính năng đã bỏ được giữ lại.
        for t in ["digests", "room_notes", "project_memory"] {
            assert_eq!(count(&format!("SELECT count(*) FROM {t}")), 1, "{t}");
        }
        assert_eq!(
            count("SELECT count(*) FROM roles WHERE instructions LIKE '%hub_note%'"),
            0
        );
    }

    #[test]
    fn keeps_role_instructions_the_user_edited() {
        let conn = open_in_memory().unwrap();
        conn.execute(
            "UPDATE roles SET instructions = 'dùng hub_note nhé' WHERE name = 'Architect'",
            [],
        )
        .unwrap();
        seed_roles(&conn).unwrap();
        let kept: String = conn
            .query_row(
                "SELECT instructions FROM roles WHERE name = 'Architect'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(kept, "dùng hub_note nhé");
    }

    #[test]
    fn upgrade_adds_master_role_and_refreshes_unedited_instructions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v14.db");
        {
            let conn = open(&path).unwrap();
            conn.execute("DELETE FROM roles WHERE template_id = 'master'", [])
                .unwrap();
            for (template, text) in OLD_INSTRUCTIONS {
                if *template == "coder" || *template == "reviewer" {
                    conn.execute(
                        "UPDATE roles SET instructions = ?2 WHERE template_id = ?1",
                        [template, text],
                    )
                    .unwrap();
                }
            }
            conn.pragma_update(None, "user_version", 14).unwrap();
        }
        let conn = open(&path).unwrap();
        let text = |template: &str| -> String {
            conn.query_row(
                "SELECT instructions FROM roles WHERE template_id = ?1",
                [template],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert!(text("master").starts_with("Bạn là Master"));
        for template in ["coder", "reviewer"] {
            let want = ROLES.iter().find(|r| r.template == template).unwrap();
            assert_eq!(text(template), want.instructions);
        }
    }

    #[test]
    fn custom_role_named_master_becomes_the_master_role() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v14.db");
        {
            let conn = open(&path).unwrap();
            conn.execute_batch(
                "DELETE FROM roles WHERE template_id = 'master';
                 INSERT INTO roles(name, icon, instructions, edited) VALUES ('master', 'user', 'của tôi', 1);",
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 14).unwrap();
        }
        let conn = open(&path).unwrap();
        let rows: Vec<(String, Option<String>, String)> = conn
            .prepare("SELECT name, template_id, instructions FROM roles WHERE lower(name) = 'master'")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            rows,
            [("master".to_string(), Some("master".to_string()), "của tôi".to_string())]
        );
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

    #[test]
    fn migrates_v18_without_resetting_session_size() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v18.db");
        {
            let conn = open(&path).unwrap();
            conn.execute_batch(
                "ALTER TABLE members DROP COLUMN session_context_window;
                 PRAGMA user_version = 18;
                 INSERT INTO rooms(id, code, name) VALUES (1, 'aaa', 'Phòng cũ');
                 INSERT INTO members(id, room_id, app, label, session_key, status, cli_session_id, session_tokens)
                   VALUES (1, 1, 'claude_code', 'Claude', 'sk_1', 'waiting', 'phiên cũ', 178000);",
            )
            .unwrap();
        }
        let conn = open(&path).unwrap();
        let session: (String, i64, Option<i64>) = conn
            .query_row(
                "SELECT cli_session_id, session_tokens, session_context_window FROM members WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(session, ("phiên cũ".into(), 178_000, None));
    }

    #[test]
    fn migrates_v16_database_drops_window_members() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v16.db");
        {
            let conn = open(&path).unwrap();
            conn.execute_batch(
                "INSERT INTO rooms(id, code, name, flow) VALUES (1, 'aaa', 'Phòng cũ', 'labels');
                 INSERT INTO members(id, room_id, app, label, session_key, status, wake_mode, launched_by_hub)
                   VALUES (1, 1, 'claude_code', 'Claude', 'sk_1', 'waiting', 'listen', 0),
                          (2, 1, 'codex', 'Codex', 'sk_2', 'waiting', 'resume', 1),
                          (3, 1, 'antigravity', 'Antigravity', 'sk_3', 'waiting', 'resume', 1);
                 UPDATE rooms SET writer_member_id = 1, master_member_id = 1 WHERE id = 1;
                 UPDATE members SET summary_seen_version = 3 WHERE id IN (2, 3);
                 INSERT INTO plans(id, room_id) VALUES (1, 1);
                 INSERT INTO tasks(id, plan_id, member_id, label_id, title, status)
                   VALUES (1, 1, 1, 1, 'việc của cửa sổ', 'todo'),
                          (2, 1, 2, 1, 'việc phụ thuộc', 'todo');
                 INSERT INTO task_deps(task_id, depends_on) VALUES (2, 1);
                 INSERT INTO rooms(id, code, name, flow) VALUES (2, 'bbb', 'Phòng vai', 'roles');
                 INSERT INTO members(id, room_id, app, label, session_key, status, wake_mode, launched_by_hub)
                   VALUES (4, 2, 'claude_code', 'Cửa sổ', 'sk_4', 'waiting', 'listen', 0);
                 UPDATE rooms SET writer_member_id = 4 WHERE id = 2;
                 INSERT INTO messages(id, room_id, member_id, body) VALUES (1, 1, 1, 'xin chào');
                 INSERT INTO inbox(member_id, message_id, wake) VALUES (1, 1, 1);
                 INSERT INTO settings(key, value) VALUES ('replace:rk_abc', '1'), ('khac', 'giu');",
            )
            .unwrap();
            conn.pragma_update(None, "user_version", 16).unwrap();
        }
        let conn = open(&path).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        let status = |id: i64| -> String {
            conn.query_row("SELECT status FROM members WHERE id = ?1", [id], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(status(1), "removed");
        assert_eq!(status(2), "waiting");
        let (writer, master): (Option<i64>, Option<i64>) = conn
            .query_row(
                "SELECT writer_member_id, master_member_id FROM rooms WHERE id = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(writer, None);
        assert_eq!(master, Some(2));
        let pending: i64 = conn
            .query_row("SELECT count(*) FROM inbox WHERE member_id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(pending, 0);
        let settings: Vec<String> = conn
            .prepare("SELECT key FROM settings WHERE key LIKE 'replace:%' OR key = 'khac'")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(settings, ["khac"]);

        let seen: i64 = conn
            .query_row("SELECT summary_seen_version FROM members WHERE id = 2", [], |r| r.get(0))
            .unwrap();
        assert_eq!(seen, -1);
        let task_status = |id: i64| -> String {
            conn.query_row("SELECT status FROM tasks WHERE id = ?1", [id], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(task_status(1), "cancelled");
        assert_eq!(task_status(2), "cancelled");
        let reported: Option<i64> = conn
            .query_row("SELECT reported_at FROM plans WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert!(reported.is_some());
        let events = |room: i64| -> Vec<String> {
            conn.prepare("SELECT body FROM messages WHERE room_id = ?1 AND kind = 'event'")
                .unwrap()
                .query_map([room], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let e1 = events(1);
        assert!(e1.iter().any(|e| e == "Claude đã rời phòng."), "{e1:?}");
        assert!(e1.iter().any(|e| e == "Codex tự động làm Master."), "{e1:?}");
        // Phòng dùng vai: người ghi là thành viên cửa sổ nên bị bỏ trống và có sự kiện.
        let writer2: Option<i64> = conn
            .query_row("SELECT writer_member_id FROM rooms WHERE id = 2", [], |r| r.get(0))
            .unwrap();
        assert_eq!(writer2, None);
        let e2 = events(2);
        assert!(e2.iter().any(|e| e == "Cửa sổ đã rời phòng."), "{e2:?}");
        assert!(e2.iter().any(|e| e.contains("Người ghi duy nhất")), "{e2:?}");
    }
}
