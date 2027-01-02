use super::*;

impl Hub {
    /// Just for testing: create a room without agents. Rooms with agents come from
    /// `create_labels_room`.
    #[cfg(any(test, feature = "test-util"))]
    #[doc(hidden)]
    pub fn create_room(
        &self,
        name: &str,
        goal: &str,
        folder: Option<&str>,
        mode: &str,
    ) -> Result<RoomInfo> {
        if !matches!(mode, "review" | "auto") {
            bail!("Mode must be review or auto");
        }
        let name = match name.trim() {
            "" => text::title_from_goal(goal),
            n => n.to_string(),
        };
        if name.is_empty() {
            bail!("Enter a goal or a room name");
        }
        let conn = self.conn();
        let project_id = match folder {
            Some(f) if !f.trim().is_empty() => Some(upsert_project(&conn, f.trim())?),
            _ => None,
        };
        let code = loop {
            let c = random_code(4);
            let taken: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM rooms WHERE code=?1)",
                [&c],
                |r| r.get(0),
            )?;
            if !taken {
                break c;
            }
        };
        conn.execute(
            "INSERT INTO rooms(id, code, project_id, name, goal, mode, permission_mode, last_opened_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'auto', unixepoch())",
            params![next_id(&conn, "rooms")?, code, project_id, name, goal, mode],
        )?;
        drop(conn);
        self.room_info(&code)
    }

    pub(crate) fn room_info(&self, code: &str) -> Result<RoomInfo> {
        let mut info = {
            let conn = self.conn();
            Self::room_info_in(&conn, code)?
        };
        info.check_folder_missing();
        Ok(info)
    }

    pub(crate) fn room_info_in(conn: &Connection, code: &str) -> Result<RoomInfo> {
        let sql = RoomInfo::select_sql() + " WHERE r.code = :code";
        conn.query_row(
            &sql,
            named_params! {":code": code, ":request_ttl": REQUEST_TTL_SECS},
            RoomInfo::from_row,
        )
        .optional()?
        .ok_or_else(|| anyhow!("Room {code} does not exist"))
    }

    /// Snapshot for `GET /rooms/{code}` read under a single database connection lock.
    pub(crate) fn room_detail(&self, code: &str) -> Result<serde_json::Value> {
        let (mut room, access, outdated, full_access_turn, mut members, queued) = {
            let conn = self.conn();
            let (room, access) = self.room_full_access_state_in(&conn, code)?;
            let outdated = self
                .outdated_mode_member(&conn, room.id, access.mode_of(&room))?
                .map(|member| (member, self.active_permission_mode(member)));
            let members = self.members_in(&conn, code)?;
            let full_access_turn = members
                .iter()
                .any(|member| self.holds_full_access(room.id, member.id));
            let queued = self.queued_requests_in(&conn, code)?;
            (room, access, outdated, full_access_turn, members, queued)
        };
        room.check_folder_missing();
        let base_permission_mode = room.permission_mode;
        room.permission_mode = access.mode_of(&room);
        for member in &mut members {
            member.activity = self.activity_view(member.id);
        }
        Ok(serde_json::json!({
            "room": room,
            "base_permission_mode": base_permission_mode,
            "full_access_session": access.active,
            "full_access_eligible_member_ids": access.eligible_member_ids,
            // The member whose write turn still runs in an earlier mode, and that mode. A null mode
            // with a member is a turn from before the room had a stored mode.
            "outdated_mode_member_id": outdated.map(|(member, _)| member),
            "outdated_mode": outdated.and_then(|(_, mode)| mode),
            // Whether ending Full access stops a turn.
            "full_access_turn": full_access_turn,
            "members": members,
            "queued": queued,
            // null = enough RAM; the value is that Strix is pausing to open the new turn.
            "memory_pause": self.memory_pause(),
        }))
    }

    /// The user renames a room. The code, and so every link to the room, stays the same.
    pub(crate) fn rename_room(&self, code: &str, name: &str) -> Result<RoomInfo> {
        let name = name.trim();
        if !(1..=MAX_ROOM_NAME_CHARS).contains(&name.chars().count()) {
            bail!("A room name needs 1 to {MAX_ROOM_NAME_CHARS} characters");
        }
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let changed = tx.execute(
            "UPDATE rooms SET name = ?2 WHERE code = ?1",
            params![code, name],
        )?;
        if changed == 0 {
            return Err(RoomNotFound(code.into()).into());
        }
        // An explicitly chosen placeholder must survive automatic first-message naming.
        if name == "New room" {
            tx.execute(
                "INSERT OR IGNORE INTO settings(key, value)
                 SELECT 'manual_title:' || id, '1' FROM rooms WHERE code = ?1",
                [code],
            )?;
        }
        tx.commit()?;
        drop(conn);
        self.room_info(code)
    }

    /// The user deletes a room: delete its rows, stop its agents, then remove the uploads that
    /// only this room used. Project files, designs, and agent attachments stay on disk.
    pub(crate) async fn delete_room(self: &Arc<Self>, code: &str) -> Result<()> {
        let purge_code = code.to_owned();
        let purged = self
            .run_blocking(move |h| h.purge_room(&purge_code))
            .await?;
        let stopped = wait_for_turn_exits(code, &purged.exits).await;
        let cleanup_code = code.to_owned();
        let PurgedRoom {
            general_dir,
            agy_rules,
            uploads,
            worktree,
            ..
        } = purged;
        self.run_blocking(move |h| {
            h.cleanup_purged_room(agy_rules, uploads, stopped && general_dir.is_none());
            if stopped
                && let Some(dir) = general_dir
                && let Err(error) = h.remove_scratch(&cleanup_code, &dir)
            {
                tracing::warn!(room = %cleanup_code, "Could not remove General directory: {error}");
            }
            Ok(())
        })
        .await?;
        // After the uploads are gone, or they would keep the worktree.
        if let Some(worktree) = worktree.filter(|_| stopped) {
            self.remove_unused_worktree(worktree).await;
        }
        Ok(())
    }

    fn cleanup_purged_room(
        &self,
        agy_rules: Vec<String>,
        uploads: crate::files::RoomUploads,
        stopped: bool,
    ) {
        for rule in &agy_rules {
            if let Err(e) = crate::agents::remove_agy_rule(rule) {
                tracing::warn!(target: super::LOG_TARGET, "Could not remove rule {rule} from the Antigravity configuration: {e}"
                );
            }
        }
        if stopped {
            self.remove_room_uploads(uploads);
        }
    }

    /// Delete the room's rows and stop its turns while holding the database connection, so no
    /// turn, message, or upload can start for the room in between. Work that was already running
    /// fails its later writes: the rows are gone, and their ids are never issued again.
    fn purge_room(&self, code: &str) -> Result<PurgedRoom> {
        // Uploads and `hub_attach` hold this lock from their room lookup to their insert.
        let _files = crate::lock_or_recover(&self.files, "files");
        let conn = self.conn();
        let room: i64 = conn
            .query_row("SELECT id FROM rooms WHERE code = ?1", [code], |r| r.get(0))
            .optional()?
            .ok_or_else(|| RoomNotFound(code.into()))?;
        let ids = |sql: &str| -> Result<Vec<i64>> {
            Ok(conn
                .prepare(sql)?
                .query_map([room], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?)
        };
        let members = ids("SELECT id FROM members WHERE room_id = ?1")?;
        let requests = ids("SELECT id FROM permission_requests WHERE room_id = ?1")?;

        let tx = conn.unchecked_transaction()?;
        let general_dir = tx
            .query_row(
                "SELECT folder FROM rooms WHERE id = ?1 AND project_id IS NULL
             AND worktree IS NULL AND folder IS NOT NULL",
                [room],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .map(PathBuf::from);
        let uploads = crate::files::RoomUploads::of_room(&tx, room)?;
        let worktree = super::worktree::RoomWorktree::of_room(&tx, room)?;
        // Ids stay in memory and in running tasks after the rows are gone: never reuse them.
        for table in ["rooms", "members", "permission_requests"] {
            let floor = next_id(&tx, table)? - 1;
            tx.execute(
                "INSERT INTO settings(key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![format!("id_floor:{table}"), floor],
            )?;
        }
        // Project "always" rules stay. "Once" rules belong to the agent that asked.
        let once_rules = "FROM permission_rules WHERE scope = 'once'
             AND (member_id IN (SELECT id FROM members WHERE room_id = ?1)
               OR created_from_request IN (SELECT id FROM permission_requests WHERE room_id = ?1))";
        let agy_rules = tx
            .prepare(&format!(
                "SELECT rule {once_rules} AND provider = 'antigravity' AND written = 1 AND preexisting = 0"
            ))?
            .query_map([room], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        tx.execute(&format!("DELETE {once_rules}"), [room])?;
        tx.execute(
            "DELETE FROM temp.pending_results
             WHERE member_id IN (SELECT id FROM members WHERE room_id = ?1)",
            [room],
        )?;
        crate::tasks::forget_room_questions(&tx, room)?;
        // Every other table with room or member rows cascades from the room.
        tx.execute(
            "DELETE FROM settings WHERE key = 'manual_title:' || ?1",
            [room],
        )?;
        tx.execute("DELETE FROM rooms WHERE id = ?1", [room])?;
        tx.commit()?;

        // Cancellation cannot be rolled back if the transaction fails.
        let mut exits = Vec::new();
        for &member in &members {
            if general_dir.is_some()
                && let Some(run) =
                    crate::lock_or_recover(&self.answer_runs, "answer_runs").get(&member)
            {
                exits.push(run.exited.clone());
            }
            self.stop_agent(member);
            self.prompt_waits.drop_member(member);
            exits.extend(crate::lock_or_recover(&self.turn_exits, "turn_exits").remove(&member));
        }
        drop(conn);

        for member in &members {
            crate::lock_or_recover(&self.wake_now, "wake_now").remove(member);
            crate::lock_or_recover(&self.resumed_at, "resumed_at").remove(member);
            crate::lock_or_recover(&self.codex_rollouts, "codex_rollouts").remove(member);
            crate::lock_or_recover(&self.task_updated_in_turn, "task_updated_in_turn")
                .remove(member);
        }
        crate::lock_or_recover(&self.answered_in_turn, "answered_in_turn")
            .retain(|id| !requests.contains(id));
        crate::lock_or_recover(&self.canvas, "canvas").remove(&room);
        crate::lock_or_recover(&self.canvas_files, "canvas_files").remove(&room);
        crate::lock_or_recover(&self.git_kicked, "git_kicked").remove(&room);
        Ok(PurgedRoom {
            general_dir,
            exits,
            uploads,
            agy_rules,
            worktree,
        })
    }

    /// List open rooms, with pinned rooms first and each group ordered by recency.
    pub(crate) fn list_rooms(&self) -> Result<Vec<RoomInfo>> {
        let sql = RoomInfo::select_sql()
            + " WHERE r.status = 'open'
                ORDER BY r.pinned DESC,
                    MAX(COALESCE(r.last_opened_at, r.created_at),
                        COALESCE((SELECT created_at FROM messages
                                  WHERE room_id = r.id ORDER BY id DESC LIMIT 1), 0)) DESC,
                    r.id DESC";
        let mut rooms = {
            let conn = self.conn();
            let mut stmt = conn.prepare(&sql)?;
            stmt.query_map(
                named_params! {":request_ttl": REQUEST_TTL_SECS},
                RoomInfo::from_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for room in &mut rooms {
            room.check_folder_missing();
        }
        Ok(rooms)
    }

    /// It's the user-only API, the agent doesn't have this tool.
    pub(crate) fn set_pinned(&self, code: &str, pinned: bool) -> Result<()> {
        let n = self.conn().execute(
            "UPDATE rooms SET pinned = ?2 WHERE code = ?1 AND status = 'open'",
            params![code, pinned],
        )?;
        if n == 0 {
            bail!("Room {code} is not open");
        }
        Ok(())
    }

    pub(crate) fn set_room_permission_mode(
        &self,
        code: &str,
        mode: RoomPermissionMode,
    ) -> Result<()> {
        if mode == RoomPermissionMode::FullAccess {
            bail!("Full access requires confirmation");
        }
        let conn = self.conn();
        let room = Self::save_room_permission_mode(&conn, code, mode)?;
        self.revoke_room_full_access(room);
        Ok(())
    }

    /// Store the room's mode and return the room ID. The caller ends the Full access grant under
    /// the same connection lock.
    pub(crate) fn save_room_permission_mode(
        conn: &Connection,
        code: &str,
        mode: RoomPermissionMode,
    ) -> Result<i64> {
        let tx = conn.unchecked_transaction()?;
        Self::change_room_permission_mode(&tx, code, mode)?;
        let room = room_id(&tx, code)?;
        tx.commit()?;
        Ok(room)
    }

    fn change_room_permission_mode(
        conn: &Connection,
        code: &str,
        mode: RoomPermissionMode,
    ) -> Result<()> {
        let id = room_id(conn, code)?;
        let previous: Option<RoomPermissionMode> = conn.query_row(
            "SELECT permission_mode FROM rooms WHERE id = ?1",
            [id],
            |row| row.get(0),
        )?;
        let changed = conn.execute(
            "UPDATE rooms SET permission_mode = ?2
             WHERE id = ?1 AND status = 'open'",
            params![id, mode.as_str()],
        )?;
        if changed == 0 {
            bail!("Room {code} is not open");
        }
        if previous != Some(mode) {
            conn.execute(
                "UPDATE permission_rules SET used = 1
                 WHERE scope = 'once' AND used = 0
                   AND member_id IN (SELECT id FROM members WHERE room_id = ?1)",
                [id],
            )?;
        }
        Ok(())
    }
}

async fn wait_for_turn_exits(code: &str, exits: &[tokio_util::sync::CancellationToken]) -> bool {
    // A stopping agent may still be writing files: wait before comparing their content.
    let deadline = tokio::time::Instant::now() + TURN_EXIT_WAIT;
    for exit in exits {
        if tokio::time::timeout_at(deadline, exit.cancelled())
            .await
            .is_err()
        {
            tracing::warn!(target: super::LOG_TARGET, "Room {code}: an agent turn did not stop in time, keeping uploads");
            return false;
        }
    }
    true
}

pub(super) fn upsert_project(conn: &Connection, folder: &str) -> Result<i64> {
    let folder = super::projects::normalize_folder(folder);
    if let Some((id, _)) = super::projects::project_by_folder(conn, folder)? {
        return Ok(id);
    }
    let name = super::projects::folder_name(folder);
    conn.execute(
        "INSERT INTO projects(name, folder) VALUES (?1, ?2)",
        params![name, folder],
    )?;
    Ok(conn.last_insert_rowid())
}
