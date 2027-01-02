//! The folder a room works in: its own work folder, or else its project folder.

use std::path::PathBuf;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};

use super::Hub;

/// The folder of `room`, or `None` for a room without a project. A query that covers many rooms
/// joins `projects p` and selects `COALESCE(r.folder, p.folder)` instead.
pub(super) fn room_project_folder_in(conn: &Connection, room: i64) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT COALESCE(r.folder, p.folder)
             FROM rooms r JOIN projects p ON p.id = r.project_id WHERE r.id = ?1",
            [room],
            |r| r.get(0),
        )
        .optional()?)
}

impl Hub {
    pub(crate) fn room_storage_folder(&self, room: i64) -> Result<Option<PathBuf>> {
        let conn = self.conn();
        self.ensure_room_scratch(&conn, room)?;
        Ok(conn
            .query_row(
                "SELECT COALESCE(r.folder, p.folder)
             FROM rooms r LEFT JOIN projects p ON p.id = r.project_id WHERE r.id = ?1",
                [room],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten()
            .map(PathBuf::from))
    }

    pub(crate) fn room_project_folder(&self, room: i64) -> Result<Option<PathBuf>> {
        Ok(room_project_folder_in(&self.conn(), room)?.map(PathBuf::from))
    }
}

#[cfg(test)]
mod tests;
