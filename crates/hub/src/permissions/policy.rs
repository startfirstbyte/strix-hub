use super::rules::str_field;
use crate::hub::Hub;
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

// -------------------------------------------------------------------- the proposed rule

pub(super) fn is_edit_tool(tool: &str) -> bool {
    matches!(tool, "Edit" | "Write" | "MultiEdit" | "NotebookEdit")
}

/// The file path that a file editing tool targets.
pub(super) fn edit_path(input: &Value) -> &str {
    str_field(input, &["file_path", "path", "notebook_path"])
}

/// The `path` path is calculated from the `folder` folder, if it is in that folder.
/// counterpart from `folder`; if there is a `..` it does not count; omit the `.` segments.
pub(super) fn rel_to_folder(folder: Option<&str>, path: &str) -> Option<String> {
    let norm = |s: &str| {
        let s = s.trim().replace('\\', "/");
        let s = if cfg!(windows) { s.to_lowercase() } else { s };
        let parts: Vec<&str> = s.split('/').filter(|c| *c != ".").collect();
        parts.join("/")
    };
    let path = norm(path);
    if path.is_empty() || path.split('/').any(|c| c == "..") {
        return None;
    }
    let absolute = path.starts_with('/') || path.get(1..2) == Some(":");
    match folder.map(norm).filter(|f| !f.is_empty()) {
        Some(f) => {
            let f = f.trim_end_matches('/').to_string();
            match path.strip_prefix(&format!("{f}/")) {
                Some(r) => Some(r.to_string()),
                None if absolute => None,
                None => Some(path),
            }
        }
        None if absolute => None,
        None => Some(path),
    }
}

/// `path` is located within `.strix/` of the `folder` folder (canvas, attachment): agent not
/// The writer is still written here.
pub(super) fn in_strix_dir(folder: Option<&str>, path: &str) -> bool {
    rel_to_folder(folder, path).is_some_and(|r| r.starts_with(".strix/"))
}

/// The right to record an agent's file in the room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WritePolicy {
    Full,
    StrixOnly { reason: String },
}

/// Member's work directory.
pub(super) fn member_folder(conn: &Connection, member_id: i64) -> Result<Option<String>> {
    Ok(
        conn.query_row("SELECT folder FROM members WHERE id=?1", [member_id], |r| {
            r.get(0)
        })?,
    )
}

/// Whether a label member is allowed to modify the project code (`writes_code = 1`).
fn has_writes_code_label(conn: &Connection, member_id: i64) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(
            SELECT 1 FROM member_labels ml
            JOIN labels l ON l.id = ml.label_id
            WHERE ml.member_id = ?1 AND l.writes_code = 1
        )",
        [member_id],
        |r| r.get(0),
    )?)
}

impl Hub {
    pub(crate) fn exec_task(&self, member: i64) -> Option<i64> {
        self.active_turns
            .lock()
            .expect("active_turns")
            .get(&member)
            .and_then(|turn| turn.exec_task_id)
    }

    pub(crate) fn task_writer(conn: &Connection, member: i64, task: Option<i64>) -> Result<bool> {
        let Some(id) = task else { return Ok(false) };
        Ok(conn.query_row("SELECT EXISTS(SELECT 1 FROM tasks t JOIN labels l ON l.id=t.label_id
            WHERE t.id=?1 AND t.member_id=?2 AND l.writes_code=1 AND t.status IN ('queued','running','failed'))",
            params![id,member], |row| row.get(0))?)
    }

    /// Inside a turn the task is already `running`; waiting on someone ends the grant.
    pub(crate) fn active_task_writer(&self, conn: &Connection, member: i64) -> Result<bool> {
        let Some(id) = self.exec_task(member) else {
            return Ok(false);
        };
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks t JOIN labels l ON l.id=t.label_id
             WHERE t.id=?1 AND t.member_id=?2 AND l.writes_code=1
               AND t.status='running' AND t.waiting_on IS NULL)",
            params![id, member],
            |row| row.get(0),
        )?)
    }

    fn label_writer(&self, conn: &Connection, member: i64) -> Result<bool> {
        Ok(has_writes_code_label(conn, member)? || self.active_task_writer(conn, member)?)
    }

    /// Label rooms include temporary grants. Role rooms use the selected writer.
    pub(crate) fn write_policy(
        &self,
        conn: &Connection,
        room_id: i64,
        member_id: i64,
    ) -> Result<WritePolicy> {
        let flow: String =
            conn.query_row("SELECT flow FROM rooms WHERE id = ?1", [room_id], |r| {
                r.get(0)
            })?;
        if flow == "labels" {
            Ok(if self.label_writer(conn, member_id)? {
                WritePolicy::Full
            } else {
                WritePolicy::StrixOnly {
                    reason: not_code_label_message(),
                }
            })
        } else {
            Ok(match other_writer(conn, room_id, member_id)? {
                Some(w) => WritePolicy::StrixOnly {
                    reason: not_writer_message(&w),
                },
                None => WritePolicy::Full,
            })
        }
    }
}
/// The writer of the room when selected and not `member_id`: pay the writer label.
fn other_writer(conn: &Connection, room_id: i64, member_id: i64) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT w.label FROM rooms r JOIN members w ON w.id = r.writer_member_id
             WHERE r.id = ?1 AND r.writer_member_id != ?2",
            params![room_id, member_id],
            |r| r.get(0),
        )
        .optional()?)
}

impl Hub {
    pub(super) fn is_review_writer(
        &self,
        conn: &Connection,
        room_id: i64,
        member_id: i64,
    ) -> Result<bool> {
        let (flow, mode, writer_id): (String, String, Option<i64>) = conn.query_row(
            "SELECT flow, mode, writer_member_id FROM rooms WHERE id = ?1",
            [room_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if mode == "auto" {
            return Ok(false);
        }
        if flow == "labels" {
            self.label_writer(conn, member_id)
        } else {
            Ok(writer_id == Some(member_id))
        }
    }
}
/// Refusal when the non-writer agent intends to edit a file other than `.strix/`.
fn not_writer_message(writer: &str) -> String {
    format!(
        "Only {writer} can edit project files in this room. Mention their @role and describe the changes needed. You can still write canvas files and attachments in .strix/."
    )
}

/// Refusal when the agent in the labeling room intends to edit a file other than `.strix/`.
pub(super) fn not_code_label_message() -> String {
    "You may write project files during a turn for a Code task assigned to you, or if you hold the Code label. You can still write canvas files and attachments in .strix/.".to_string()
}
