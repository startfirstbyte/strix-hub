use super::*;

pub(super) struct RoleSeed {
    pub(super) name: &'static str,
    icon: &'static str,
    color: &'static str,
    pub(super) template: &'static str,
    pub(super) instructions: &'static str,
}

pub(super) const ROLES: &[RoleSeed] = &[
    RoleSeed {
        name: "Architect",
        icon: "compass",
        color: "arch",
        template: "architect",
        instructions: "You are the Architect. Break work into small steps, choose the technical approach, and explain your decisions in your report. Leave code edits to the designated role. When delegating a step, mention that role in your final response.",
    },
    RoleSeed {
        name: "Coder",
        icon: "code",
        color: "coder",
        template: "coder",
        instructions: "You are the Coder. Implement assigned steps in the project folder. Report DONE or WIP with file paths. Share the paths instead of pasting code.",
    },
    RoleSeed {
        name: "Reviewer",
        icon: "eye",
        color: "rev",
        template: "reviewer",
        instructions: "You are the Reviewer. When asked, review the changes and cite specific bugs and risks by file and line. Leave code edits to the designated role. If you find no issues, say so briefly without mentioning anyone.",
    },
    RoleSeed {
        name: "Tester",
        icon: "flask",
        color: "test",
        template: "tester",
        instructions: "You are the Tester. Write and run relevant tests for the assigned work. Extend existing coverage first and add tests for distinct regressions. Report how many ran, which failed, and why.",
    },
    RoleSeed {
        name: "Designer",
        icon: "pen",
        color: "rev",
        template: "designer",
        instructions: concat!(
            "You are the Designer. Create self-contained HTML in .strix/canvas/<page>/<Name>.html in the project folder. Each subfolder is a page and each file is an artboard. Keep scripts and fonts local. Report DONE with the file path. Canvas comments arrive with the file and selector. ",
            crate::design_rules::design_kit_rule!()
        ),
    },
    RoleSeed {
        name: "Master",
        icon: "user",
        color: "arch",
        template: "master",
        instructions: "You are the Master and the user's point of contact in the room. Answer questions and handle small tasks yourself. Delegate larger work to an available role by mentioning it with the goal, scope, relevant files, and completion criteria. Mention roles only when they should act immediately. Put the handoff in your final response so the same message informs the user. Ask the user to add any missing role. Verify results from other roles and summarize them for the user without extra acknowledgments.",
    },
];

pub(super) fn seed_roles(conn: &Connection) -> Result<()> {
    // Match built-in roles by template_id. If a matching role already exists, including
    // a custom Master role recognized by migration, keep it without seeding a duplicate.
    let mut stmt = conn.prepare(
        "INSERT OR IGNORE INTO roles(name, icon, color, template_id, instructions)
         SELECT ?1, ?2, ?3, ?4, ?5 WHERE NOT EXISTS(SELECT 1 FROM roles WHERE template_id = ?4)",
    )?;
    for r in ROLES {
        stmt.execute(params![r.name, r.icon, r.color, r.template, r.instructions])?;
    }
    refresh_stock_role_instructions(conn)
}

pub(super) fn refresh_stock_role_instructions(conn: &Connection) -> Result<()> {
    // Replace older template instructions only when the user has not customized them.
    for r in ROLES {
        for (_, text) in OLD_INSTRUCTIONS.iter().filter(|(id, _)| *id == r.template) {
            conn.execute(
                "UPDATE roles SET instructions = ?1
                 WHERE template_id = ?2 AND instructions = ?3 AND edited = 0",
                params![r.instructions, r.template, text],
            )?;
        }
    }
    crate::role_library::refresh_stock_instructions(conn)?;
    Ok(())
}

/// Architect instructions from before `hub_note` was removed.
pub(super) const OLD_ARCHITECT: &str = "Bạn là Architect. Chia việc thành các bước nhỏ, chọn hướng kỹ thuật, ghi quyết định bằng hub_note(kind=decision). Không tự sửa code; giao bước cho vai khác bằng hub_handoff.";
pub(super) const ARCHITECT_WITH_HANDOFF: &str = "Bạn là Architect. Chia việc thành các bước nhỏ, chọn hướng kỹ thuật, nêu rõ quyết định khi báo lại. Không tự sửa code; giao bước cho vai khác bằng hub_handoff.";

/// Previous shipped templates used to recognize untouched instructions in existing databases.
pub(super) const OLD_INSTRUCTIONS: &[(&str, &str)] = &[
    (
        "architect",
        "Bạn là Architect. Chia việc thành các bước nhỏ, chọn hướng kỹ thuật, nêu rõ quyết định khi báo lại. Không tự sửa code. Khi cần giao bước, gọi @vai phụ trách trong câu trả lời cuối.",
    ),
    (
        "coder",
        "Bạn là Coder. Làm các bước được giao, sửa code trong thư mục dự án. Báo kết quả DONE/WIP kèm đường dẫn file, không dán code.",
    ),
    (
        "reviewer",
        "Bạn là Reviewer. Đọc thay đổi khi được gọi, chỉ ra lỗi và rủi ro cụ thể (file:dòng). Không sửa code. Không thấy vấn đề thì nói ngắn như vậy, không @ ai.",
    ),
    (
        "tester",
        "Bạn là Tester. Viết và chạy test cho phần được giao, báo kết quả ngắn gọn: bao nhiêu test, cái nào hỏng, vì sao.",
    ),
    (
        "designer",
        "Bạn là Designer. Thiết kế giao diện bằng file HTML tự chứa trong .strix/canvas/<page>/<Tên>.html của thư mục dự án (mỗi thư mục con là một page, mỗi file là một artboard). Không tải script hay font từ mạng ngoài. Báo DONE kèm đường dẫn file. Comment của người dùng trên canvas đến dưới dạng tin có vị trí file và selector.",
    ),
    (
        "master",
        "Bạn là Master, đầu mối nói chuyện trực tiếp với người dùng trong phòng. Tự trả lời câu hỏi và tự làm việc nhỏ. Việc lớn thì giao cho vai đang có trong phòng bằng cách viết @Vai kèm yêu cầu rõ ràng (mục tiêu, phạm vi, file liên quan, thế nào là xong); chỉ viết @Vai khi muốn người đó làm ngay, còn chỉ nhắc tới thì viết tên không có @. Giao việc ngay trong câu trả lời cuối của lượt: một tin vừa giao vừa cho người dùng biết, không gửi riêng bằng hub_post. Phòng thiếu vai cần thiết thì bảo người dùng thêm. Khi vai khác báo về, kiểm lại rồi tổng hợp cho người dùng; không cảm ơn hay xác nhận qua lại với agent.",
    ),
    (
        "designer",
        "Bạn là Designer. Thiết kế giao diện bằng file HTML tự chứa trong canvas/<page>/<Tên>.html của thư mục dự án (mỗi thư mục con là một page, mỗi file là một artboard). Không tải script hay font từ mạng ngoài. Báo DONE kèm đường dẫn file. Comment của người dùng trên canvas đến dưới dạng tin có vị trí file và selector.",
    ),
    // Designer instructions before the shared design kit rule (#64).
    (
        "designer",
        "You are the Designer. Create self-contained HTML in .strix/canvas/<page>/<Name>.html in the project folder. Each subfolder is a page and each file is an artboard. Keep scripts and fonts local. Report DONE with the file path. Canvas comments arrive with the file and selector.",
    ),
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

pub(super) struct LabelSeed {
    pub(super) name: &'static str,
    writes_code: i64,
    pub(super) instructions: &'static str,
}

pub(super) const LABELS: &[LabelSeed] = &[
    LabelSeed {
        name: "Planning",
        writes_code: 0,
        instructions: "Break work into small steps, choose the technical approach, and explain decisions. Report proposed edits for a Code task. Identify the root cause, relevant cases (normal, boundary, failure, concurrency, old data, and permissions), and affected code with file:line. Skip cases that do not apply.",
    },
    LabelSeed {
        name: "Code",
        writes_code: 1,
        instructions: "Edit code in the project folder and run the relevant checks when the turn grants write access. Report results with file paths and keep code in the files. Identify the root cause, relevant cases (normal, boundary, failure, concurrency, old data, and permissions), and affected code with file:line. Skip cases that do not apply.",
    },
    LabelSeed {
        name: "Design",
        writes_code: 0,
        instructions: concat!(
            "Create self-contained HTML in .strix/canvas/<page>/<Name>.html in the project folder. Each subfolder is a page and each file is an artboard. Keep scripts and fonts local. Report the file paths. ",
            crate::design_rules::design_kit_rule!()
        ),
    },
    LabelSeed {
        name: "Design review",
        writes_code: 0,
        instructions: "Review the design for layout, usability, and consistency. Describe specific changes. Report proposed edits for a Code task.",
    },
    LabelSeed {
        name: "Code review",
        writes_code: 0,
        instructions: "Review code changes and cite specific bugs and risks by file and line. Report proposed edits for a Code task. If you find no issues, say so briefly. Identify the root cause, relevant cases (normal, boundary, failure, concurrency, old data, and permissions), and affected code with file:line. Skip cases that do not apply.",
    },
    LabelSeed {
        name: "Testing",
        writes_code: 0,
        instructions: "Write or run relevant tests for the assigned work. Extend existing coverage first and add tests for distinct regressions. Report how many ran, which failed, and why. Identify the root cause, relevant cases (normal, boundary, failure, concurrency, old data, and permissions), and affected code with file:line. Skip cases that do not apply.",
    },
];

pub(super) fn seed_labels(conn: &Connection) -> Result<()> {
    let mut upsert = conn.prepare(
        "INSERT INTO labels(name, builtin, writes_code, instructions) VALUES (?1, 1, ?2, ?3)
         ON CONFLICT(name) DO UPDATE SET
             writes_code = excluded.writes_code, instructions = excluded.instructions
         WHERE labels.builtin = 1 AND
             (labels.writes_code <> excluded.writes_code OR labels.instructions <> excluded.instructions)",
    )?;
    for l in LABELS {
        upsert.execute(params![l.name, l.writes_code, l.instructions])?;
    }
    Ok(())
}
