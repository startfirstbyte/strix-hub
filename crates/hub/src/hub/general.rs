//! General rooms own a disposable directory outside the Hub's private data directory.
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension};

use super::{
    Hub,
    labels::{ParsedProvider, insert_labels_room},
    random_code,
};

pub(super) fn general_root_for(data: &Path) -> PathBuf {
    let mut name = data.file_name().unwrap_or_default().to_owned();
    name.push("-general");
    data.with_file_name(name)
}

pub(crate) fn is_general(conn: &Connection, room: i64) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM rooms WHERE id = ?1 AND project_id IS NULL AND folder IS NOT NULL)",
        [room], |r| r.get(0),
    )?)
}

fn check_directory(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir() && !meta.is_symlink(),
        "Unsafe General directory {}",
        path.display()
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        ensure!(
            meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "General directories cannot be junctions"
        );
    }
    Ok(())
}

impl Hub {
    fn scratch_path(&self, code: &str) -> Result<PathBuf> {
        ensure!(
            code.len() == 4 && code.bytes().all(|c| c.is_ascii_alphanumeric()),
            "Invalid General room code"
        );
        Ok(self.general_root.join(code))
    }

    pub(super) fn insert_general_room(
        &self,
        conn: &Connection,
        team: &[ParsedProvider],
    ) -> Result<String> {
        fs::create_dir_all(&self.general_root)?;
        check_directory(&self.general_root)?;
        let tx = conn.unchecked_transaction()?;
        let (code, dir) = loop {
            let code = random_code(4);
            if tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM rooms WHERE code=?1)",
                [&code],
                |r| r.get::<_, bool>(0),
            )? {
                continue;
            }
            let dir = self.scratch_path(&code)?;
            match fs::create_dir(&dir) {
                Ok(()) => break (code, dir),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        };
        let save = || -> Result<()> {
            let folder = dir.to_str().context("General room path is not UTF-8")?;
            insert_labels_room(&tx, &code, None, folder, team)?;
            tx.commit()?;
            Ok(())
        };
        if let Err(error) = save() {
            if let Err(e) = fs::remove_dir(&dir) {
                tracing::warn!(%code, "Could not roll back General room directory: {e}");
            }
            return Err(error);
        }
        Ok(code)
    }

    /// Keep the connection locked through creation so deletion cannot leave an orphan.
    pub(crate) fn ensure_room_scratch(&self, conn: &Connection, room: i64) -> Result<()> {
        let Some((code, folder, open)) = conn
            .query_row(
                "SELECT code, folder, status = 'open' FROM rooms
             WHERE id = ?1 AND project_id IS NULL AND folder IS NOT NULL",
                [room],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, bool>(2)?,
                    ))
                },
            )
            .optional()?
        else {
            return Ok(());
        };
        let dir = self.scratch_path(&code)?;
        ensure!(
            open && dir == Path::new(&folder),
            "Invalid or closed General room"
        );
        fs::create_dir_all(&self.general_root)?;
        check_directory(&self.general_root)?;
        if let Err(error) = fs::create_dir(&dir)
            && error.kind() != ErrorKind::AlreadyExists
        {
            return Err(error.into());
        }
        check_directory(&dir)
    }

    pub(super) fn remove_scratch(&self, code: &str, dir: &Path) -> Result<()> {
        self.detach_scratch(code, dir)?.close()?;
        Ok(())
    }

    /// Move the checked directory out of the room namespace before releasing both locks.
    /// Recursive cleanup can then take its time without blocking other rooms or deleting
    /// a new directory at the original path.
    fn detach_scratch(&self, code: &str, dir: &Path) -> Result<tempfile::TempDir> {
        let _files = crate::lock_or_recover(&self.files, "files");
        let conn = self.conn();
        ensure!(
            dir == self.scratch_path(code)?,
            "Unexpected General room directory"
        );
        check_directory(&self.general_root)?;
        check_directory(dir)?;
        let canonical = dir.canonicalize()?;
        ensure!(
            canonical.parent() == Some(self.general_root.canonicalize()?.as_path()),
            "General directory outside its root"
        );
        ensure!(
            !super::worktree::folder_in_use(&conn, dir)?,
            "General directory still in use"
        );
        let trash = tempfile::Builder::new()
            .prefix(".deleting-")
            .tempdir_in(&self.general_root)?;
        fs::rename(dir, trash.path().join(code))?;
        Ok(trash)
    }
}

#[cfg(test)]
impl Hub {
    pub(crate) fn with_test_general_root(base: &Path) -> Self {
        let mut h = Self::new(crate::db::open_in_memory().unwrap());
        h.general_root = base.join("general");
        h
    }

    pub(crate) fn create_test_general_room(&self) -> super::RoomInfo {
        self.create_labels_room(
            "",
            &[super::NewRoomProvider {
                provider: "claude".into(),
                master: true,
                label_ids: vec![],
                model: None,
                effort: None,
            }],
        )
        .unwrap()
    }
}

#[cfg(test)]
mod tests;
