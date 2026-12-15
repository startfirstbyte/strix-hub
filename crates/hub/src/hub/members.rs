use super::*;

impl Hub {
    pub fn members(&self, code: &str) -> Result<Vec<MemberView>> {
        let mut rows = {
            let conn = self.conn();
            let mut stmt = conn.prepare(
                "SELECT m.id, m.label, m.app, ro.name, m.status, m.observer, m.launched_by_hub, m.model, m.effort, m.wake_error,
                        r.flow, r.master_member_id, r.writer_member_id, m.slept_at IS NOT NULL, ro.template_id, m.cli_session_id
                 FROM members m JOIN rooms r ON r.id = m.room_id
                 LEFT JOIN roles ro ON ro.id = m.role_id WHERE r.code = ?1 AND m.status != 'removed' ORDER BY m.id",
            )?;
            let raw: Vec<MemberRow> = stmt
                .query_map([code], |r| {
                    Ok((
                        MemberView {
                            isolated: r
                                .get::<_, Option<String>>(15)?
                                .as_deref()
                                .is_some_and(|session| session.starts_with("isolated:")),
                            id: r.get(0)?,
                            label: r.get(1)?,
                            app: r.get(2)?,
                            role: r.get(3)?,
                            status: r.get(4)?,
                            observer: r.get::<_, i64>(5)? != 0,
                            launched: r.get::<_, i64>(6)? != 0,
                            model: r.get(7)?,
                            effort: r.get(8)?,
                            wake_error: r.get(9)?,
                            writer: false,
                            asleep: r.get(13)?,
                            master: false,
                            labels: Vec::new(),
                            activity: None,
                        },
                        r.get::<_, String>(10)?,
                        r.get::<_, Option<i64>>(11)?,
                        r.get::<_, Option<i64>>(12)?,
                        r.get::<_, Option<String>>(14)?,
                    ))
                })?
                .collect::<Result<_, _>>()?;
            let mut label_stmt = conn.prepare(
                "SELECT l.id, l.name, l.writes_code
                 FROM member_labels ml JOIN labels l ON l.id = ml.label_id
                 WHERE ml.member_id = ?1 ORDER BY l.builtin DESC, l.id ASC",
            )?;
            let mut out = Vec::with_capacity(raw.len());
            for (mut view, flow, master_member_id, writer_member_id, template_id) in raw {
                let labels: Vec<MemberLabelView> = label_stmt
                    .query_map([view.id], |r| {
                        Ok(MemberLabelView {
                            id: r.get(0)?,
                            name: r.get(1)?,
                            writes_code: r.get::<_, i64>(2)? != 0,
                        })
                    })?
                    .collect::<Result<_, _>>()?;
                view.master = if flow == "labels" {
                    master_member_id == Some(view.id)
                } else {
                    template_id.as_deref() == Some(MASTER_TEMPLATE)
                };
                view.writer = if flow == "labels" {
                    labels.iter().any(|l| l.writes_code)
                        || self.active_task_writer(&conn, view.id)?
                } else {
                    writer_member_id == Some(view.id)
                };
                view.labels = labels;
                out.push(view);
            }
            out
        };
        // On the run, not on the `status`: the agent can self-declare done/waiting in between turns.
        for m in rows.iter_mut() {
            m.activity = self.activity_view(m.id);
        }
        Ok(rows)
    }

    /// Just for testing: adding members to the room as the new agent (not open by the Strix,
    /// `wake_mode = 'resume'` so the agent circle never opens its turn.
    /// Get back to the (id, member_key).
    #[cfg(any(test, feature = "test-util"))]
    #[doc(hidden)]
    pub fn add_test_member(
        &self,
        code: &str,
        app: &str,
        label: Option<&str>,
    ) -> Result<(i64, String)> {
        let conn = self.conn();
        let (rid, flow): (i64, String) = conn
            .query_row("SELECT id, flow FROM rooms WHERE code = ?1", [code], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?
            .ok_or_else(|| anyhow!("Room {code} does not exist"))?;
        let app = app.trim();
        if !matches!(app, "claude_code" | "antigravity" | "codex") {
            bail!("App must be claude_code, antigravity, or codex");
        }
        let label = if flow == "labels" {
            let label = provider_display(app).to_string();
            let dup: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM members WHERE room_id = ?1 AND app = ?2 AND status != 'removed')",
                params![rid, app],
                |r| r.get(0),
            )?;
            if dup {
                bail!("{label} is already in the room. Remove it before joining again.");
            }
            label
        } else {
            match label.map(str::trim).filter(|s| !s.is_empty()) {
                Some(l) => l.to_string(),
                None => {
                    let n: i64 = conn.query_row(
                        "SELECT count(*) FROM members WHERE room_id=?1 AND app=?2",
                        params![rid, app],
                        |r| r.get(0),
                    )?;
                    format!("{} {}", app_display(app), n + 1)
                }
            }
        };
        let initial_status = if flow == "labels" {
            "waiting"
        } else {
            "waiting_role"
        };
        let key = format!("mk_{}", random_code(10));
        conn.execute(
            "INSERT INTO members(id, room_id, app, label, session_key, wake_mode, status, last_seen_at, summary_seen_version)
             VALUES (?1, ?2, ?3, ?4, ?5, 'resume', ?6, unixepoch(), -1)",
            params![next_id(&conn, "members")?, rid, app, label, key, initial_status],
        )?;
        let mid = conn.last_insert_rowid();
        let msg = if flow == "labels" {
            format!("{label} joined without labels.")
        } else {
            format!("{label} joined without a role.")
        };
        insert_event(&conn, rid, &msg)?;
        Ok((mid, key))
    }

    pub fn member(&self, key: &str) -> Result<Member> {
        self.touch(key)
    }

    /// Recognize an agent calling the Hub (update) `last_seen_at`).
    fn touch(&self, key: &str) -> Result<Member> {
        let conn = self.conn();
        let m = find_member(&conn, key)?
            .ok_or_else(|| anyhow!("Invalid member_key or the member has left the room."))?;
        conn.execute(
            "UPDATE members SET last_seen_at = unixepoch() WHERE id = ?1",
            params![m.id],
        )?;
        Ok(m)
    }

    /// The user assigns a role (or Only Observe when `role` = None).
    pub fn assign_role(&self, member_id: i64, role: Option<&str>) -> Result<()> {
        let conn = self.conn();
        let m = member_by_id(&conn, member_id)?;
        if m.flow == "labels" {
            bail!("Edit the member's labels in this label-based room");
        }
        match role {
            None => {
                conn.execute("UPDATE members SET role_id=NULL, observer=1, status='waiting', summary_seen_version=-1 WHERE id=?1", [member_id])?;
                self.revoke_member_full_access(member_id);
                // The observer just doesn't record the file: drop the writer if it's them.
                clear_writer(&conn, m.room_id, member_id)?;
                insert_event(&conn, m.room_id, &format!("{} is now observing.", m.label))?;
            }
            Some(name) => {
                let role_id: i64 = conn
                    .query_row(
                        "SELECT id FROM roles WHERE lower(name)=lower(?1)",
                        [name],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or_else(|| anyhow!("Role {name} does not exist"))?;
                check_single_master(&conn, m.room_id, role_id, Some(member_id))?;
                conn.execute(
                    "UPDATE members SET role_id=?2, observer=0, status='waiting', summary_seen_version=-1 WHERE id=?1",
                    params![member_id, role_id],
                )?;
                let msg = insert_event(
                    &conn,
                    m.room_id,
                    &format!("{} took the {name} role.", m.label),
                )?;
                conn.execute(
                    "INSERT OR IGNORE INTO inbox(member_id, message_id, wake) VALUES (?1, ?2, 1)",
                    params![member_id, msg],
                )?;
            }
        }
        drop(conn);
        self.wake(&[member_id]);
        Ok(())
    }

    /// Select the only person recorded in the room; `None` = everyone recorded.
    /// another open is blocked from correcting the file other than `.strix/` from the next turn; the link agent from the window is only notified.
    pub fn set_writer(&self, code: &str, member_id: Option<i64>) -> Result<()> {
        let conn = self.conn();
        let (rid, flow): (i64, String) = conn
            .query_row("SELECT id, flow FROM rooms WHERE code = ?1", [code], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?
            .ok_or_else(|| anyhow!("Room {code} does not exist"))?;
        if flow == "labels" {
            bail!("The Code label controls write access in this label-based room");
        }
        let text = match member_id {
            Some(id) => {
                let m = member_by_id(&conn, id)?;
                if m.room_id != rid || m.status == "removed" {
                    bail!("The member is not in this room");
                }
                if m.observer {
                    bail!("An observer cannot become the designated writer");
                }
                format!(
                    "{} is the designated writer. Other members can read files and suggest changes. For active agents, this takes effect on their next turn.",
                    m.label
                )
            }
            None => "All members can write files. For active agents, this takes effect on their next turn.".to_string(),
        };
        conn.execute(
            "UPDATE rooms SET writer_member_id=?2 WHERE id=?1",
            params![rid, member_id],
        )?;
        self.revoke_ineligible_full_access(&conn, rid)?;
        insert_event(&conn, rid, &text)?;
        // Everyone needs to know the new rule next: send back the first part of the context pack.
        conn.execute(
            "UPDATE members SET summary_seen_version = -1 WHERE room_id = ?1 AND status != 'removed'",
            [rid],
        )?;
        Ok(())
    }

    // This is a message.

    pub fn status(&self, key: &str, state: &str) -> Result<String> {
        let db_state = match state {
            "working" => "working",
            "waiting" | "done" => "waiting",
            _ => bail!("State must be working, waiting, or done"),
        };
        let m = self.member(key)?;
        self.conn().execute(
            "UPDATE members SET status=?2 WHERE id=?1",
            params![m.id, db_state],
        )?;
        Ok("ok".into())
    }

    /// Get the members out of the room.
    pub fn remove_member(&self, member_id: i64) -> Result<()> {
        let conn = self.conn();
        let m = member_by_id(&conn, member_id)?;
        if m.status == "removed" {
            bail!("{} has left the room", m.label);
        }
        let tx = conn.unchecked_transaction()?;
        let new_master = remove_inner(&tx, &m)?;
        insert_event(&tx, m.room_id, &format!("{} has left the room.", m.label))?;
        if let Some(other_label) = new_master {
            insert_event(
                &tx,
                m.room_id,
                &format!("{other_label} automatically became Master."),
            )?;
        }
        let woken = if m.flow == "labels" {
            crate::tasks::on_member_removed(&tx, m.room_id, m.id)?
        } else {
            Vec::new()
        };
        tx.commit()?;
        drop(conn);
        self.wake(&woken);
        self.stop_agent(member_id);
        self.codex_rollouts
            .lock()
            .expect("codex rollouts")
            .remove(&member_id);
        Ok(())
    }
}

const MEMBER_SELECT: &str = "SELECT m.id, m.room_id, m.label, m.app, m.role_id,
    CASE WHEN r.flow = 'labels' THEN m.label ELSE ro.name END,
    m.observer, m.read_upto_msg_id, m.session_key,
    m.summary_seen_version < 0, m.status, r.flow,
    CASE WHEN r.flow = 'labels' THEN (r.master_member_id IS m.id) ELSE (ro.template_id IS 'master') END
    FROM members m JOIN rooms r ON r.id = m.room_id LEFT JOIN roles ro ON ro.id = m.role_id";

fn row_member(r: &rusqlite::Row<'_>) -> rusqlite::Result<Member> {
    Ok(Member {
        id: r.get(0)?,
        room_id: r.get(1)?,
        label: r.get(2)?,
        app: r.get(3)?,
        role_id: r.get(4)?,
        role_name: r.get(5)?,
        observer: r.get::<_, i64>(6)? != 0,
        read_upto: r.get(7)?,
        key: r.get(8)?,
        needs_full: r.get(9)?,
        status: r.get(10)?,
        flow: r.get(11)?,
        is_master: r.get(12)?,
    })
}

pub(crate) fn find_member(conn: &Connection, key: &str) -> Result<Option<Member>> {
    Ok(conn
        .query_row(
            &format!("{MEMBER_SELECT} WHERE m.session_key = ?1 AND m.status != 'removed'"),
            [key],
            row_member,
        )
        .optional()?)
}

pub(crate) fn member_by_id(conn: &Connection, id: i64) -> Result<Member> {
    conn.query_row(
        &format!("{MEMBER_SELECT} WHERE m.id = ?1"),
        [id],
        row_member,
    )
    .optional()?
    .ok_or_else(|| anyhow!("Member {id} does not exist"))
}

pub(crate) struct RoomMember {
    pub(crate) id: i64,
    pub(crate) role: Option<String>,
    pub(crate) observer: bool,
    pub(crate) master: bool,
}

/// Allow only one Master per room. The current Master may keep the role when their `member_id` is supplied.
/// Turn handoff bypasses this check because it transfers the role to a different member.
pub(crate) fn check_single_master(
    conn: &Connection,
    room_id: i64,
    role_id: i64,
    member_id: Option<i64>,
) -> Result<()> {
    let flow: Option<String> = conn
        .query_row("SELECT flow FROM rooms WHERE id = ?1", [room_id], |r| {
            r.get(0)
        })
        .optional()?;
    if flow.as_deref() == Some("labels") {
        return Ok(());
    }
    let holder: Option<String> = conn
        .query_row(
            "SELECT m.label FROM members m JOIN roles ro ON ro.id = m.role_id
             WHERE m.room_id = ?1 AND ro.template_id = ?4 AND m.status != 'removed' AND m.id IS NOT ?3
               AND EXISTS(SELECT 1 FROM roles WHERE id = ?2 AND template_id = ?4)
             ORDER BY m.id LIMIT 1",
            params![room_id, role_id, member_id, MASTER_TEMPLATE],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(label) = holder {
        bail!(
            "{label} is already the Master. A room can have only one Master. Change its role or remove it first. If it is disconnected, use Resume, Restart, or Replace on {label}."
        );
    }
    Ok(())
}

pub(crate) fn room_members(conn: &Connection, room_id: i64) -> Result<Vec<RoomMember>> {
    let mut stmt = conn.prepare(
        "SELECT m.id,
                CASE WHEN r.flow = 'labels' THEN m.label ELSE ro.name END,
                m.observer,
                CASE WHEN r.flow = 'labels' THEN (r.master_member_id IS m.id) ELSE (ro.template_id IS ?2) END
         FROM members m JOIN rooms r ON r.id = m.room_id
         LEFT JOIN roles ro ON ro.id = m.role_id
         WHERE m.room_id = ?1 AND m.status != 'removed'
         ORDER BY m.id",
    )?;
    let rows = stmt
        .query_map(params![room_id, MASTER_TEMPLATE], |r| {
            Ok(RoomMember {
                id: r.get(0)?,
                role: r.get(1)?,
                observer: r.get::<_, i64>(2)? != 0,
                master: r.get(3)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// `member_id` stopped being the writer.
/// Record, report in the room and send back the first part of the background pack to people like `set_writer`.
fn clear_writer(conn: &Connection, room_id: i64, member_id: i64) -> Result<()> {
    let n = conn.execute(
        "UPDATE rooms SET writer_member_id=NULL WHERE id=?1 AND writer_member_id=?2",
        params![room_id, member_id],
    )?;
    if n > 0 {
        insert_event(
            conn,
            room_id,
            "The room no longer has a designated writer. All members can write files, starting on the next turn for active agents.",
        )?;
        conn.execute(
            "UPDATE members SET summary_seen_version = -1 WHERE room_id = ?1 AND status != 'removed'",
            [room_id],
        )?;
    }
    Ok(())
}

fn remove_inner(conn: &Connection, m: &Member) -> Result<Option<String>> {
    conn.execute(
        "UPDATE members SET status = 'removed' WHERE id = ?1",
        [m.id],
    )?;
    conn.execute(
        "DELETE FROM inbox WHERE member_id = ?1 AND delivered_at IS NULL",
        [m.id],
    )?;
    conn.execute(
        "UPDATE rooms SET writer_member_id = NULL WHERE writer_member_id = ?1",
        [m.id],
    )?;
    if m.flow == "labels" {
        let is_master: bool = conn.query_row(
            "SELECT master_member_id IS ?2 FROM rooms WHERE id = ?1",
            params![m.room_id, m.id],
            |r| r.get(0),
        )?;
        if is_master {
            let next: Option<(i64, String)> = conn
                .query_row(
                    "SELECT id, label FROM members WHERE room_id = ?1 AND status != 'removed' ORDER BY id LIMIT 1",
                    [m.room_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            conn.execute(
                "UPDATE rooms SET master_member_id = ?2 WHERE id = ?1",
                params![m.room_id, next.as_ref().map(|x| x.0)],
            )?;
            if let Some((_, other_label)) = next {
                conn.execute(
                    "UPDATE members SET summary_seen_version = -1 WHERE room_id = ?1 AND status != 'removed'",
                    [m.room_id],
                )?;
                return Ok(Some(other_label));
            }
        }
    }
    Ok(None)
}

/// Migration v17: for all former window members (`launched_by_hub = 0`) to leave the room, like
/// `Hub::remove_member` but join the room so the new master never falls into a
/// The other window member.
pub(crate) fn remove_window_members(conn: &Connection) -> Result<()> {
    let rooms: Vec<i64> = conn
        .prepare(
            "SELECT DISTINCT room_id FROM members
             WHERE launched_by_hub = 0 AND status != 'removed' ORDER BY room_id",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for room_id in rooms {
        let tx = conn.unchecked_transaction()?;
        let ids: Vec<i64> = tx
            .prepare(
                "SELECT id FROM members
                 WHERE room_id = ?1 AND launched_by_hub = 0 AND status != 'removed' ORDER BY id",
            )?
            .query_map([room_id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let members: Vec<Member> = ids
            .iter()
            .map(|&id| member_by_id(&tx, id))
            .collect::<Result<_>>()?;
        // Mark removed and drop the previous group's undelivered message, then select the new Master.
        for m in &members {
            tx.execute(
                "UPDATE members SET status = 'removed' WHERE id = ?1",
                [m.id],
            )?;
            tx.execute(
                "DELETE FROM inbox WHERE member_id = ?1 AND delivered_at IS NULL",
                [m.id],
            )?;
        }
        let (flow, writer, master): (String, Option<i64>, Option<i64>) = tx.query_row(
            "SELECT flow, writer_member_id, master_member_id FROM rooms WHERE id = ?1",
            [room_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        for m in &members {
            insert_event(&tx, room_id, &format!("{} has left the room.", m.label))?;
        }
        if writer.is_some_and(|w| ids.contains(&w)) {
            tx.execute(
                "UPDATE rooms SET writer_member_id = NULL WHERE id = ?1",
                [room_id],
            )?;
            insert_event(
                &tx,
                room_id,
                "The designated writer left the room. No writer is currently assigned.",
            )?;
        }
        if flow == "labels" {
            if master.is_some_and(|mm| ids.contains(&mm)) {
                let next: Option<(i64, String)> = tx
                    .query_row(
                        "SELECT id, label FROM members
                         WHERE room_id = ?1 AND status != 'removed' ORDER BY id LIMIT 1",
                        [room_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                tx.execute(
                    "UPDATE rooms SET master_member_id = ?2 WHERE id = ?1",
                    params![room_id, next.as_ref().map(|x| x.0)],
                )?;
                if let Some((_, label)) = next {
                    tx.execute(
                        "UPDATE members SET summary_seen_version = -1
                         WHERE room_id = ?1 AND status != 'removed'",
                        [room_id],
                    )?;
                    insert_event(
                        &tx,
                        room_id,
                        &format!("{label} automatically became Master."),
                    )?;
                }
            }
            for m in &members {
                // Watchlist omitted: agent_loop reads the inbox from DB himself.
                crate::tasks::on_member_removed(&tx, room_id, m.id)?;
            }
        }
        tx.commit()?;
    }
    Ok(())
}
