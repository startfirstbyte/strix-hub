//! Built-in role templates (#25). Users add templates from the Roles screen via `/api`.
//! Users can edit the resulting role like any other role.

use anyhow::{Result, bail};
use rusqlite::{Connection, params};
use serde::Serialize;

use crate::hub::Hub;
use crate::text;

struct LibraryRole {
    /// Type `roles.template_id` when you add it.
    id: &'static str,
    /// An unmarked word, to call by @Name.
    name: &'static str,
    icon: &'static str,
    color: &'static str,
    /// A short description appears on the interface.
    summary: &'static str,
    instructions: &'static str,
}

const LIBRARY: &[LibraryRole] = &[
    LibraryRole {
        id: "debugger",
        name: "Debugger",
        icon: "bug",
        color: "test",
        summary: "Reproduces bugs, finds the root cause and applies a small fix.",
        instructions: "You are the Debugger. Reproduce the assigned issue, identify the root cause by file and line, and make the smallest sufficient fix. Report DONE with the cause, changed paths, and verification. If you cannot reproduce the issue, report BLOCKED and explain what you tried.",
    },
    LibraryRole {
        id: "security",
        name: "Security",
        icon: "shield",
        color: "rev",
        summary: "Looks for vulnerabilities and leaked secrets. Does not edit code.",
        instructions: "You are the Security reviewer. When asked, look for exposed secrets, missing validation, authorization flaws, and risky dependencies. Report each issue with its file and line, severity, and impact. Keep secret values out of room messages. Leave repairs to the responsible role and mention it in your final response if it should act. If you find no issues, say so briefly without mentioning anyone.",
    },
    LibraryRole {
        id: "devops",
        name: "DevOps",
        icon: "server",
        color: "arch",
        summary: "Owns build, CI, packaging and deployment scripts.",
        instructions: "You are the DevOps agent. Handle builds, CI, packaging, and deployment scripts in the project folder. Deploy, release, or change live infrastructure only when the user requests it. Report DONE or WIP with file paths and the commands you ran.",
    },
    LibraryRole {
        id: "writer",
        name: "Writer",
        icon: "book",
        color: "coder",
        summary: "Writes and updates docs, guides and release notes.",
        instructions: "You are the Writer. Write documentation, user guides, and release notes in the project's existing language and style. Verify the content against the code. Leave code edits to the designated role. Report DONE with file paths.",
    },
    LibraryRole {
        id: "researcher",
        name: "Researcher",
        icon: "search",
        color: "arch",
        summary: "Investigates the codebase and options, then reports findings.",
        instructions: "You are the Researcher. Investigate the assigned question in the code and documentation, compare options, and distinguish verified facts from assumptions. Leave code edits to the designated role. Save longer findings to a file and report its path with a brief conclusion.",
    },
];

#[derive(Debug, Clone, Serialize)]
pub(crate) struct LibraryRoleView {
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) summary: &'static str,
    pub(crate) instructions: &'static str,
    /// There is already a homonym role (not distinguishing flowers normally, such as when calling @Name).
    pub(crate) added: bool,
}

fn role_names(conn: &Connection) -> Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT name FROM roles")?;
    let names = stmt
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(names)
}

fn taken(names: &[String], name: &str) -> bool {
    names.iter().any(|n| text::same_name(n, name))
}

/// Sample instructions of previous copies (library role ID, contents): mention `hub_note` has been omitted, or
/// Tell the agent to "message" the reply posted twice.
const OLD_INSTRUCTIONS: &[(&str, &str)] = &[
    (
        "debugger",
        "Bạn là Debugger. Tái hiện lỗi được giao, tìm nguyên nhân gốc (file:dòng) rồi mới sửa, sửa nhỏ nhất đủ dùng. Báo DONE kèm nguyên nhân, đường dẫn file đã sửa và cách kiểm chứng. Không tái hiện được thì báo BLOCKED, nêu đã thử gì.",
    ),
    (
        "security",
        "Bạn là Security. Rà soát thay đổi khi được gọi: lộ bí mật, thiếu kiểm tra đầu vào, phân quyền, thư viện rủi ro. Nêu từng lỗi kèm file:dòng, mức độ và cách khai thác; không chép giá trị bí mật vào tin. Không sửa code. Khi cần giao việc sửa, gọi @vai phụ trách trong câu trả lời cuối. Không thấy vấn đề thì nói ngắn như vậy, không @ ai.",
    ),
    (
        "devops",
        "Bạn là DevOps. Lo build, CI, đóng gói và script triển khai trong thư mục dự án. Không tự triển khai, phát hành hay đổi hạ tầng thật khi người dùng chưa yêu cầu. Báo DONE/WIP kèm đường dẫn file và lệnh đã chạy.",
    ),
    (
        "writer",
        "Bạn là Writer. Viết và cập nhật tài liệu, hướng dẫn dùng, ghi chú phát hành theo giọng văn và ngôn ngữ sẵn có của dự án. Đối chiếu với code trước khi viết; không sửa code. Báo DONE kèm đường dẫn file.",
    ),
    (
        "researcher",
        "Bạn là Researcher. Tìm hiểu câu hỏi được giao trong code và tài liệu, so sánh phương án, nêu rõ điều đã kiểm chứng và điều còn đoán. Không sửa code. Ghi kết quả dài vào file; báo lại đường dẫn và kết luận ngắn gọn.",
    ),
    (
        "researcher",
        "Bạn là Researcher. Tìm hiểu câu hỏi được giao trong code và tài liệu, so sánh phương án, nêu rõ điều đã kiểm chứng và điều còn đoán. Không sửa code. Ghi kết quả dài vào file rồi gửi đường dẫn; kết luận cần giữ thì ghi bằng hub_note.",
    ),
    (
        "researcher",
        "Bạn là Researcher. Tìm hiểu câu hỏi được giao trong code và tài liệu, so sánh phương án, nêu rõ điều đã kiểm chứng và điều còn đoán. Không sửa code. Ghi kết quả dài vào file rồi gửi đường dẫn; kết luận cần giữ thì nêu ngắn gọn trong tin.",
    ),
    (
        "security",
        "Bạn là Security. Rà soát thay đổi khi được gọi: lộ bí mật, thiếu kiểm tra đầu vào, phân quyền, thư viện rủi ro. Nêu từng lỗi kèm file:dòng, mức độ và cách khai thác; không chép giá trị bí mật vào tin. Không sửa code; giao việc sửa bằng hub_handoff. Không có gì để nói thì không gửi tin.",
    ),
    (
        "security",
        "Bạn là Security. Rà soát thay đổi khi được gọi: lộ bí mật, thiếu kiểm tra đầu vào, phân quyền, thư viện rủi ro. Nêu từng lỗi kèm file:dòng, mức độ và cách khai thác; không chép giá trị bí mật vào tin. Không sửa code; giao việc sửa bằng hub_handoff. Không thấy vấn đề thì nói ngắn như vậy, không @ ai.",
    ),
];

/// The library role has been added from the old version: update the manual if the user hasn't edited it yet.
pub(crate) fn refresh_stock_instructions(conn: &Connection) -> Result<()> {
    for (id, old) in OLD_INSTRUCTIONS {
        if let Some(r) = LIBRARY.iter().find(|r| r.id == *id) {
            conn.execute(
                "UPDATE roles SET instructions = ?1
                 WHERE template_id = ?2 AND instructions = ?3 AND edited = 0",
                params![r.instructions, id, old],
            )?;
        }
    }
    Ok(())
}

impl Hub {
    /// Roles in the library, whether they're added or not.
    pub(crate) fn role_library(&self) -> Result<Vec<LibraryRoleView>> {
        let names = role_names(&self.conn())?;
        Ok(LIBRARY
            .iter()
            .map(|r| LibraryRoleView {
                id: r.id,
                name: r.name,
                summary: r.summary,
                instructions: r.instructions,
                added: taken(&names, r.name),
            })
            .collect())
    }

    /// Add a role from the library; decline if there's a role that matches the name.
    pub(crate) fn add_library_role(&self, id: &str) -> Result<i64> {
        let Some(r) = LIBRARY.iter().find(|r| r.id == id) else {
            bail!("Role {id} does not exist in the library");
        };
        let conn = self.conn();
        if taken(&role_names(&conn)?, r.name) {
            bail!("Role {} already exists", r.name);
        }
        conn.execute(
            "INSERT INTO roles(name, icon, color, template_id, instructions) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![r.name, r.icon, r.color, r.id, r.instructions],
        )?;
        Ok(conn.last_insert_rowid())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn hub() -> Hub {
        Hub::new(db::open_in_memory().unwrap(), "http://127.0.0.1:7777")
    }

    #[test]
    fn library_names_work_with_mentions_and_are_not_seeded() {
        let h = hub();
        for r in h.role_library().unwrap() {
            assert_eq!(
                text::mentions(&format!("@{} please start", r.name)),
                [r.name]
            );
            assert!(r.name.chars().count() <= 30);
            assert!(!r.added, "{} is already present", r.name);
        }
    }

    #[test]
    fn adds_library_role_once_then_editable() {
        let h = hub();
        let id = h.add_library_role("debugger").unwrap();
        let role = h.roles().unwrap().into_iter().find(|r| r.id == id).unwrap();
        assert_eq!(role.name, "Debugger");
        assert_eq!(role.template.as_deref(), Some("debugger"));
        assert!(!role.edited);
        assert!(h.add_library_role("debugger").is_err());
        let lib = h.role_library().unwrap();
        assert!(lib.iter().all(|r| r.added == (r.id == "debugger")));

        h.update_role(id, "New instructions").unwrap();
        let role = h.roles().unwrap().into_iter().find(|r| r.id == id).unwrap();
        assert!(role.edited);
        assert_eq!(role.instructions, "New instructions");
    }

    #[test]
    fn custom_role_with_same_name_blocks_library_role() {
        let h = hub();
        h.create_role("devops", "custom instructions").unwrap();
        assert!(h.add_library_role("devops").is_err());
        assert!(
            h.role_library()
                .unwrap()
                .iter()
                .any(|r| r.id == "devops" && r.added)
        );
        assert!(h.add_library_role("khong-co").is_err());
    }
}
