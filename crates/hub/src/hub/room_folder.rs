//! The folder a room works in: its own work folder, or else its project folder.

use std::path::PathBuf;

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension};

use super::Hub;

/// The folder of `room`, or `None` for a room without a project. A query that covers many rooms
/// joins `projects p` and selects `COALESCE(r.folder, p.folder)` instead.
pub(super) fn room_folder_in(conn: &Connection, room: i64) -> Result<Option<String>> {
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
    /// Where the Hub reads and writes the files of `room`.
    pub(crate) fn room_folder(&self, room: i64) -> Result<Option<PathBuf>> {
        Ok(room_folder_in(&self.conn(), room)?.map(PathBuf::from))
    }
}

#[cfg(test)]
mod tests;
