//! The user renames, moves, or deletes a project. Rooms, "always" permission rules, and file
//! paths hang off the project row, so a move changes one folder plus the agents' copies of it.

use super::*;

/// The fields to change on a project. A field left out keeps its value.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct ProjectChange {
    pub name: Option<String>,
    pub folder: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ProjectInfo {
    pub id: i64,
    pub name: String,
    pub folder: String,
}

impl Hub {
    pub(crate) fn project_folder(&self, id: i64) -> Result<String> {
        Ok(project_in(&self.conn(), id)?.folder)
    }

    /// Rename the project or point it at the folder it moved to. A move is refused while an agent
    /// of the project runs or waits for a turn, because that turn already holds the old folder.
    pub(crate) fn update_project(&self, id: i64, change: &ProjectChange) -> Result<ProjectInfo> {
        let name = change.name.as_deref().map(str::trim);
        if let Some(name) = name
            && !(1..=MAX_ROOM_NAME_CHARS).contains(&name.chars().count())
        {
            bail!("A project name needs 1 to {MAX_ROOM_NAME_CHARS} characters");
        }
        let folder = change.folder.as_deref().map(normalize_folder);
        if let Some(folder) = folder
            && !Path::new(folder).is_dir()
        {
            bail!("Folder {folder} does not exist");
        }

        // Hold the connection from the running check to the commit: a turn reads its folder
        // through it, so none can start with the old folder in between.
        let conn = self.conn();
        let current = project_in(&conn, id)?;
        let moving = folder.filter(|f| *f != current.folder);
        let mut rooms = Vec::new();
        if let Some(folder) = moving {
            check_folder_free(&conn, folder, id)?;
            rooms = ids_of(&conn, "SELECT id FROM rooms WHERE project_id = ?1", id)?;
            self.check_no_running_turn(&conn, id, &current.name)?;
        }
        // A project still named after its old folder takes the name of the new one.
        let named_after_folder = current.name == folder_name(&current.folder);
        let name = name.map(str::to_string).unwrap_or_else(|| {
            moving
                .filter(|_| named_after_folder)
                .map_or_else(|| current.name.clone(), |f| folder_name(f).to_string())
        });
        let new_folder = moving.unwrap_or(&current.folder).to_string();

        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE projects SET name = ?2, folder = ?3 WHERE id = ?1",
            params![id, name, new_folder],
        )?;
        if moving.is_some() {
            crate::agents::move_project_agents(&tx, id, &current.folder, &new_folder)?;
            let notice = format!(
                "Project folder moved from {} to {new_folder}. Strix agents start a new session there.",
                current.folder
            );
            let moved_rooms = ids_of(
                &tx,
                "SELECT id FROM rooms WHERE project_id = ?1 AND folder IS NULL",
                id,
            )?;
            for room in moved_rooms {
                insert_event(&tx, room, &notice)?;
            }
        }
        tx.commit()?;
        drop(conn);

        for room in &rooms {
            crate::lock_or_recover(&self.canvas, "canvas").remove(room);
            crate::lock_or_recover(&self.canvas_files, "canvas_files").remove(room);
            crate::lock_or_recover(&self.git_kicked, "git_kicked").remove(room);
        }
        Ok(ProjectInfo {
            id,
            name,
            folder: new_folder,
        })
    }

    /// Delete every room of the project, open or closed, then the project with its "always"
    /// permission rules and always-allowed skill scripts. Returns the number of deleted rooms. The
    /// folder stays on disk.
    pub(crate) async fn delete_project(self: &Arc<Self>, id: i64) -> Result<usize> {
        let codes: Vec<String> = self
            .run_blocking(move |h| {
                let conn = h.conn();
                project_in(&conn, id)?;
                Ok(conn
                    .prepare("SELECT code FROM rooms WHERE project_id = ?1")?
                    .query_map([id], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?)
            })
            .await?;
        // Each deletion may wait for a stopping turn: wait for all rooms at once.
        let mut deletions = tokio::task::JoinSet::new();
        for code in codes.clone() {
            let hub = self.clone();
            deletions.spawn(async move { hub.delete_room(&code).await });
        }
        // Wait for every room before returning: dropping the set would abort a deletion
        // between its commit and its file cleanup.
        let mut failure = None;
        while let Some(deleted) = deletions.join_next().await {
            if let Err(error) = deleted.map_err(anyhow::Error::from).and_then(|d| d) {
                failure.get_or_insert(error);
            }
        }
        if let Some(error) = failure {
            return Err(error);
        }

        self.run_blocking(move |h| {
            let agy_rules = {
                let conn = h.conn();
                let tx = conn.unchecked_transaction()?;
                project_in(&tx, id)?;
                let added: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM rooms WHERE project_id = ?1)",
                    [id],
                    |r| r.get(0),
                )?;
                if added {
                    bail!(
                        "A room was added to this project during the deletion. Delete the project again"
                    );
                }
                let rules: Vec<String> = tx
                    .prepare(
                        "SELECT DISTINCT rule FROM permission_rules
                         WHERE project_id = ?1 AND provider = 'antigravity' AND written = 1 AND preexisting = 0",
                    )?
                    .query_map([id], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                tx.execute("DELETE FROM permission_rules WHERE project_id = ?1", [id])?;
                tx.execute(
                    "DELETE FROM skill_script_trusts WHERE project_id = ?1",
                    [id],
                )?;
                tx.execute("DELETE FROM projects WHERE id = ?1", [id])?;
                // Another project's rule of the same text still needs the line in the file.
                let mut unshared = Vec::new();
                for rule in rules {
                    let shared: bool = tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM permission_rules
                         WHERE provider = 'antigravity' AND rule = ?1 AND (written = 1 OR preexisting = 1))",
                        [&rule],
                        |r| r.get(0),
                    )?;
                    if !shared {
                        unshared.push(rule);
                    }
                }
                tx.commit()?;
                unshared
            };
            for rule in &agy_rules {
                if let Err(e) = crate::agents::remove_agy_rule(rule) {
                    tracing::warn!(target: super::LOG_TARGET, "Could not remove rule {rule} from the Antigravity configuration: {e}");
                }
            }
            Ok(())
        })
        .await?;
        Ok(codes.len())
    }

    fn check_no_running_turn(&self, conn: &Connection, project: i64, name: &str) -> Result<()> {
        let members = ids_of(
            conn,
            "SELECT m.id FROM members m JOIN rooms r ON r.id = m.room_id WHERE r.project_id = ?1",
            project,
        )?;
        let runs = crate::lock_or_recover(&self.agent_runs, "agent_runs");
        let active = crate::lock_or_recover(&self.active_turns, "active_turns");
        let answers = crate::lock_or_recover(&self.answer_runs, "answer_runs");
        if members
            .iter()
            .any(|m| runs.contains_key(m) || active.contains_key(m) || answers.contains_key(m))
        {
            bail!("Stop the running agents of {name} before changing its folder");
        }
        Ok(())
    }
}

fn project_in(conn: &Connection, id: i64) -> Result<ProjectInfo> {
    conn.query_row(
        "SELECT id, name, folder FROM projects WHERE id = ?1",
        [id],
        |r| {
            Ok(ProjectInfo {
                id: r.get(0)?,
                name: r.get(1)?,
                folder: r.get(2)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| ProjectNotFound(id).into())
}

/// `projects.folder` is unique: say which project holds it instead of a database error.
fn check_folder_free(conn: &Connection, folder: &str, project: i64) -> Result<()> {
    if let Some((holder, name)) = project_by_folder(conn, folder)?
        && holder != project
    {
        bail!("Project {name} already uses {folder}");
    }
    Ok(())
}

/// The project of a normalized folder, also when it was stored with a trailing separator
/// before folders were normalized.
pub(super) fn project_by_folder(conn: &Connection, folder: &str) -> Result<Option<(i64, String)>> {
    Ok(conn
        .query_row(
            "SELECT id, name FROM projects WHERE folder IN (?1, ?1 || '/', ?1 || '\\')
             ORDER BY folder = ?1 DESC, id LIMIT 1",
            [folder],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

fn ids_of(conn: &Connection, sql: &str, id: i64) -> Result<Vec<i64>> {
    Ok(conn
        .prepare(sql)?
        .query_map([id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Trim spaces and trailing separators so `/a/b/` and `/a/b` name the same project folder.
/// A root such as `/` or `C:\` keeps its separator.
pub(super) fn normalize_folder(folder: &str) -> &str {
    let folder = folder.trim();
    let stripped = folder.trim_end_matches(['/', '\\']);
    if stripped.is_empty() || stripped.ends_with(':') {
        folder
    } else {
        stripped
    }
}

/// The last component of a folder path, which names a new project.
pub(super) fn folder_name(folder: &str) -> &str {
    folder
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(folder)
}
