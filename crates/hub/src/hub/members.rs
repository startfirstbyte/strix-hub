use super::*;

impl Hub {
    pub fn members(&self, code: &str) -> Result<Vec<MemberView>> {
        let mut rows = {
            let conn = self.conn();
            self.members_in(&conn, code)?
        };
        // On the run, not on the `status`: the agent can self-declare done/waiting in between turns.
        for m in rows.iter_mut() {
            m.activity = self.activity_view(m.id);
        }
        Ok(rows)
    }

    pub(crate) fn members_in(&self, conn: &Connection, code: &str) -> Result<Vec<MemberView>> {
        let mut stmt = conn.prepare(
            "SELECT m.id, m.label, m.app, m.status, m.launched_by_hub, m.model, m.effort, m.wake_error,
                    r.master_member_id
             FROM members m JOIN rooms r ON r.id = m.room_id
             WHERE r.code = ?1 AND m.status != 'removed' ORDER BY m.id",
        )?;
        let raw: Vec<MemberRow> = stmt
            .query_map([code], |r| {
                Ok((
                    MemberView {
                        id: r.get(0)?,
                        label: r.get(1)?,
                        app: r.get(2)?,
                        status: r.get(3)?,
                        launched: r.get::<_, i64>(4)? != 0,
                        model: r.get(5)?,
                        effort: r.get(6)?,
                        wake_error: r.get(7)?,
                        writer: false,
                        master: false,
                        labels: Vec::new(),
                        activity: None,
                    },
                    r.get::<_, Option<i64>>(8)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        let mut label_stmt = conn.prepare(
            "SELECT l.id, l.name, l.writes_code
             FROM member_labels ml JOIN labels l ON l.id = ml.label_id
             WHERE ml.member_id = ?1 ORDER BY l.builtin DESC, l.id ASC",
        )?;
        let mut out = Vec::with_capacity(raw.len());
        for (mut view, master_member_id) in raw {
            let labels: Vec<MemberLabelView> = label_stmt
                .query_map([view.id], |r| {
                    Ok(MemberLabelView {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        writes_code: r.get::<_, i64>(2)? != 0,
                    })
                })?
                .collect::<Result<_, _>>()?;
            view.master = master_member_id == Some(view.id);
            view.writer = self.label_writer(conn, view.id)?;
            view.labels = labels;
            out.push(view);
        }
        Ok(out)
    }

    /// Just for testing: adding members to the room as a test agent (not launched by Strix,
    /// so the agent loop never opens a turn for it). A second member of the
    /// same provider is labeled `Claude 2`, and so on.
    /// Get back to the (id, member_key).
    #[cfg(any(test, feature = "test-util"))]
    #[doc(hidden)]
    pub fn add_test_member(&self, code: &str, app: &str) -> Result<(i64, String)> {
        let conn = self.conn();
        let rid = room_id(&conn, code)?;
        let app = app.trim();
        if !matches!(app, "claude_code" | "antigravity" | "codex") {
            bail!("App must be claude_code, antigravity, or codex");
        }
        // A test may need several members of one provider; the later ones are numbered.
        let earlier: i64 = conn.query_row(
            "SELECT count(*) FROM members WHERE room_id = ?1 AND app = ?2",
            params![rid, app],
            |r| r.get(0),
        )?;
        let label = match earlier {
            0 => provider_display(app).to_string(),
            n => format!("{} {}", provider_display(app), n + 1),
        };
        let key = format!("mk_{}", random_code(10));
        conn.execute(
            "INSERT INTO members(id, room_id, app, label, session_key, status, last_seen_at, summary_seen_version)
             VALUES (?1, ?2, ?3, ?4, ?5, 'waiting', unixepoch(), -1)",
            params![next_id(&conn, "members")?, rid, app, label, key],
        )?;
        let mid = conn.last_insert_rowid();
        insert_event(&conn, rid, &format!("{label} joined without labels."))?;
        Ok((mid, key))
    }

    pub(crate) fn member(&self, key: &str) -> Result<Member> {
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

    // This is a message.

    pub(crate) fn status(&self, key: &str, state: &str) -> Result<String> {
        let db_state = match state {
            "working" => MemberStatus::Working,
            "waiting" | "done" => MemberStatus::Waiting,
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
        if m.status == MemberStatus::Removed {
            bail!("{} has left the room", m.label);
        }
        let tx = conn.unchecked_transaction()?;
        // Read before the removal drops the unread ones.
        let asked: Vec<i64> = tx
            .prepare("SELECT message_id FROM inbox WHERE member_id = ?1 AND wake = 1")?
            .query_map([m.id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let outcome = remove_inner(&tx, &m)?;
        insert_event(&tx, m.room_id, &format!("{} has left the room.", m.label))?;
        if let Some(other_label) = outcome.new_master_label {
            insert_event(
                &tx,
                m.room_id,
                &format!("{other_label} automatically became Master."),
            )?;
        }
        for msg_id in &outcome.unreceived_user_msgs {
            tx.execute(
                "INSERT INTO messages(room_id, kind, reply_to_id, body)
                 VALUES (?1, 'event', ?2, ?3)",
                params![m.room_id, msg_id, NO_RECIPIENT_NOTICE],
            )?;
        }
        let woken = crate::tasks::on_member_removed(&tx, m.room_id, m.id, &asked)?;
        tx.commit()?;
        if let Err(error) = self.end_full_access_without_writers(&conn, m.room_id) {
            tracing::warn!(room = m.room_id, %error, "Could not finish ending Full access");
        }
        drop(conn);
        self.wake(&woken);
        // Forwarded user requests are older than the last turn of a stopped new Master.
        self.wake_for_user(outcome.woken_member.as_slice());
        self.stop_agent(member_id);
        crate::lock_or_recover(&self.codex_rollouts, "codex_rollouts").remove(&member_id);
        Ok(())
    }
}

const MEMBER_SELECT: &str = "SELECT m.id, m.room_id, m.label, m.app,
    m.read_upto_msg_id, m.session_key,
    m.summary_seen_version < 0, m.status,
    (r.master_member_id IS m.id),
    m.session_context_window
    FROM members m JOIN rooms r ON r.id = m.room_id";

fn row_member(r: &rusqlite::Row<'_>) -> rusqlite::Result<Member> {
    Ok(Member {
        id: r.get(0)?,
        room_id: r.get(1)?,
        label: r.get(2)?,
        app: r.get(3)?,
        read_upto: r.get(4)?,
        key: r.get(5)?,
        needs_full: r.get(6)?,
        status: r.get(7)?,
        is_master: r.get(8)?,
        session_context_window: r.get(9)?,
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
    pub(crate) label: String,
    pub(crate) master: bool,
}

pub(crate) fn room_members(conn: &Connection, room_id: i64) -> Result<Vec<RoomMember>> {
    let mut stmt = conn.prepare(
        "SELECT m.id, m.label, (r.master_member_id IS m.id)
         FROM members m JOIN rooms r ON r.id = m.room_id
         WHERE m.room_id = ?1 AND m.status != 'removed'
         ORDER BY m.id",
    )?;
    let rows = stmt
        .query_map([room_id], |r| {
            Ok(RoomMember {
                id: r.get(0)?,
                label: r.get(1)?,
                master: r.get(2)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

#[derive(Default)]
struct RemovalOutcome {
    new_master_label: Option<String>,
    woken_member: Option<i64>,
    unreceived_user_msgs: Vec<i64>,
}

/// Collect pending user chat requests that only `member_id` was woken for.
/// Task assignment events (`kind = 'event'` / `task_id`) are excluded because `on_member_removed`
/// handles them separately.
fn pending_user_requests(conn: &Connection, member_id: i64) -> Result<Vec<i64>> {
    conn.prepare(
        "SELECT i.message_id
         FROM inbox i
         JOIN messages msg ON msg.id = i.message_id
         WHERE i.member_id = ?1
           AND i.wake = 1
           AND i.delivered_at IS NULL
           AND msg.member_id IS NULL
           AND msg.kind = 'chat'
           AND msg.task_id IS NULL
           AND NOT EXISTS (
               SELECT 1 FROM inbox other
               JOIN members om ON om.id = other.member_id
               WHERE other.message_id = i.message_id
                 AND other.member_id != ?1
                 AND other.wake = 1
                 AND om.status != 'removed'
           )
         ORDER BY i.message_id ASC",
    )?
    .query_map([member_id], |r| r.get(0))?
    .collect::<Result<_, _>>()
    .map_err(Into::into)
}

fn remove_inner(conn: &Connection, m: &Member) -> Result<RemovalOutcome> {
    let pending_user_msgs = pending_user_requests(conn, m.id)?;
    // Removal ends the running turn, so report what it read and left unanswered. Those requests
    // are not forwarded: the turn can have done part of the work already.
    crate::agents::report_unanswered_requests(conn, Some(m.id), " left the room before replying.")?;
    conn.execute(
        "UPDATE inbox SET turn_read_mark = NULL WHERE member_id = ?1 AND turn_read_mark IS NOT NULL",
        [m.id],
    )?;
    conn.execute(
        "UPDATE members SET status = 'removed' WHERE id = ?1",
        [m.id],
    )?;
    conn.execute(
        "DELETE FROM inbox WHERE member_id = ?1 AND delivered_at IS NULL",
        [m.id],
    )?;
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
        if let Some((next_id, other_label)) = next {
            conn.execute(
                "UPDATE members SET summary_seen_version = -1 WHERE room_id = ?1 AND status != 'removed'",
                [m.room_id],
            )?;
            let woken_member = if pending_user_msgs.is_empty() {
                None
            } else {
                for &msg_id in &pending_user_msgs {
                    conn.execute(
                        "INSERT INTO inbox(member_id, message_id, wake, delivered_at, turn_read_mark)
                         VALUES (?1, ?2, 1, NULL, NULL)
                         ON CONFLICT(member_id, message_id) DO UPDATE
                         SET wake = 1, delivered_at = NULL, turn_read_mark = NULL",
                        params![next_id, msg_id],
                    )?;
                }
                tracing::debug!(
                    target: super::LOG_TARGET,
                    room = m.room_id,
                    member = next_id,
                    forwarded = pending_user_msgs.len(),
                    "Forwarded pending user requests to new Master"
                );
                Some(next_id)
            };
            return Ok(RemovalOutcome {
                new_master_label: Some(other_label),
                woken_member,
                unreceived_user_msgs: Vec::new(),
            });
        }
    }
    // Nobody takes over a request addressed to a departed member, so the room reports it.
    Ok(RemovalOutcome {
        unreceived_user_msgs: pending_user_msgs,
        ..RemovalOutcome::default()
    })
}

/// Migration v17: for all former window members (`launched_by_hub = 0`) to leave the room, like
/// `Hub::remove_member` but join the room so the new master never falls into a
/// The other window member.
pub(crate) fn remove_window_members(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    let rooms: Vec<i64> = tx
        .prepare(
            "SELECT DISTINCT room_id FROM members
             WHERE launched_by_hub = 0 AND status != 'removed' ORDER BY room_id",
        )?
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for room_id in rooms {
        // Read only columns that exist at v17. `Member` needs later ones.
        let members: Vec<(i64, String)> = tx
            .prepare(
                "SELECT id, label FROM members
                 WHERE room_id = ?1 AND launched_by_hub = 0 AND status != 'removed' ORDER BY id",
            )?
            .query_map([room_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        // Mark removed and drop the previous group's undelivered message, then select the new Master.
        for (id, _) in &members {
            tx.execute("UPDATE members SET status = 'removed' WHERE id = ?1", [id])?;
            tx.execute(
                "DELETE FROM inbox WHERE member_id = ?1 AND delivered_at IS NULL",
                [id],
            )?;
        }
        // This hook runs at v17, when `rooms.flow` still exists. Roles rooms skip the labels
        // bookkeeping because they predate the task tables; migration v41 deletes them.
        let (flow, master): (String, Option<i64>) = tx.query_row(
            "SELECT flow, master_member_id FROM rooms WHERE id = ?1",
            [room_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        for (_, label) in &members {
            insert_event(tx, room_id, &format!("{label} has left the room."))?;
        }
        if flow != "labels" {
            continue;
        }
        if members.iter().any(|(id, _)| master == Some(*id)) {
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
                    tx,
                    room_id,
                    &format!("{label} automatically became Master."),
                )?;
            }
        }
        for (id, _) in &members {
            crate::tasks::cancel_tasks_at_v17(tx, *id)?;
        }
    }
    Ok(())
}
