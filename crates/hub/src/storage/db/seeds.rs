use super::*;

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
