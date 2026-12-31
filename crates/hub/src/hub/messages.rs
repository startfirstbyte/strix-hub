use super::*;

impl Hub {
    pub fn messages(&self, code: &str, after: i64) -> Result<Vec<MessageView>> {
        let conn = self.conn();
        let room_id = room_id(&conn, code)?;
        load_messages(&conn, room_id, after, i64::MAX, None, -1)
    }

    // ------------------------------------------------------------ the membership

    pub fn post_user(&self, code: &str, body: &str) -> Result<i64> {
        self.post_user_then(code, body, |_, _| {})
    }

    /// Just for integration tests: post a user message whose turns write at once, as after
    /// `hub_request_write`.
    #[cfg(any(test, feature = "test-util"))]
    #[doc(hidden)]
    pub fn post_user_to_write(&self, code: &str, body: &str) -> Result<i64> {
        self.post_user_then(code, body, |message, woken| {
            for &member in woken {
                self.record_write_requests(member, &[message]);
            }
        })
    }

    /// Post a user message. `before_admission` gets its id and the woken members while the
    /// database lock still holds off their turns.
    fn post_user_then(
        &self,
        code: &str,
        body: &str,
        before_admission: impl FnOnce(i64, &[i64]),
    ) -> Result<i64> {
        let (id, woken) = {
            let mut conn = self.conn();
            let tx = conn.transaction()?;
            let rid = room_id(&tx, code)?;
            let out = post_inner(&tx, rid, None, MessageKind::Chat, body, None)?;
            crate::tasks::retry::clear_unread(&tx, &out.1)?;
            tx.commit()?;
            before_admission(out.0, &out.1);
            out
        };
        self.wake_for_user(&woken);
        Ok(id)
    }

    pub(crate) fn post_user_with_attachments(
        &self,
        code: &str,
        body: &str,
        attachment_ids: &[i64],
    ) -> Result<i64> {
        if attachment_ids.is_empty() {
            if body.trim().is_empty() {
                bail!("Message is empty");
            }
            return self.post_user(code, body);
        }
        let mut unique_ids = Vec::with_capacity(attachment_ids.len());
        for &id in attachment_ids {
            if !unique_ids.contains(&id) {
                unique_ids.push(id);
            }
        }
        let (id, woken) = {
            let mut conn = self.conn();
            let tx = conn.transaction()?;
            let rid = room_id(&tx, code)?;
            let mut linked_names = Vec::new();
            for &aid in &unique_ids {
                let attachment: Option<(bool, String, String)> = tx
                    .query_row(
                        "SELECT linked, name, path FROM attachments WHERE id = ?1 AND room_id = ?2 AND member_id IS NULL AND message_id IS NULL",
                        params![aid, rid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    ).optional()?;
                let Some((linked, name, path)) = attachment else {
                    bail!("Attachment #{aid} is invalid or has already been sent");
                };
                if linked {
                    linked_names.extend([name, path]);
                }
            }
            let route_body = without_file_mentions(body, &mut linked_names);
            let (msg_id, woken) =
                post_routed(&tx, rid, None, MessageKind::Chat, body, None, &route_body)?;
            for &aid in &unique_ids {
                tx.execute(
                    "UPDATE attachments SET message_id = ?1 WHERE id = ?2 AND room_id = ?3",
                    params![msg_id, aid, rid],
                )?;
            }
            crate::tasks::retry::clear_unread(&tx, &woken)?;
            tx.commit()?;
            (msg_id, woken)
        };
        self.wake_for_user(&woken);
        Ok(id)
    }

    pub fn post_agent(&self, key: &str, body: &str, reply_to: Option<i64>) -> Result<String> {
        let m = self.member(key)?;
        let tokens = text::estimate_tokens(body);
        if tokens > MAX_MESSAGE_TOKENS {
            bail!(
                "The message is about {tokens} tokens and exceeds the {MAX_MESSAGE_TOKENS}-token limit. Save long content to a file in the project folder and share the path."
            );
        }
        let (id, woken) = {
            let conn = self.conn();
            // A transaction for messages, linking plans and mailboxes: error in the middle is no more.
            let tx = conn.unchecked_transaction()?;
            check_turn_limit(&tx, &m)?;
            let out = self.post_member_message(&tx, &m, body, reply_to)?;
            tx.commit()?;
            out
        };
        self.wake(&woken);
        if let Err(e) = self.link_prs_from_text(m.room_id, body, "agent") {
            tracing::warn!(target: super::LOG_TARGET, "Could not track the PR referenced in message #{id}: {e}");
        }
        Ok(if woken.is_empty() {
            format!("Posted #{id}. No agents were woken. Mention an agent to wake it now.")
        } else {
            format!("Posted #{id}. Agents woken: {}.", woken.len())
        })
    }

    /// `hub_history`: Re-read the room messages, no change in the score, the inbox or whoever woke up.
    /// If `message_id` is the original text of the messages; if `after_id` is the listing of a messages page.
    pub(crate) fn history(
        &self,
        key: &str,
        message_id: Option<i64>,
        after_id: Option<i64>,
        through_id: Option<i64>,
    ) -> Result<String> {
        let m = self.member(key)?;
        let (after, through, limit) = match (message_id, after_id, through_id) {
            (Some(id), None, None) => (id.saturating_sub(1), id, 1),
            (None, Some(after), through) => {
                (after, through.unwrap_or(i64::MAX), HISTORY_PAGE as i64 + 1)
            }
            _ => bail!(
                "Pass message_id to read one message or after_id with optional through_id to list messages. Choose one mode."
            ),
        };
        let conn = self.conn();
        // Check the bottom key as you read: the member may have just been removed from the room.
        if find_member(&conn, key)?.is_none() {
            bail!("Invalid member_key or the member has left the room.");
        }
        let mut msgs = load_messages(&conn, m.room_id, after, through, None, limit)?;
        localize_attachments(&mut msgs, &work_folders(&conn, m.id)?);
        if message_id.is_some() {
            // Other messages and non-existent IDs answer the same question.
            return msgs
                .first()
                .map(text::format_message)
                .ok_or_else(|| anyhow!("This message does not exist in the room"));
        }
        if msgs.is_empty() {
            return Ok("No messages in this range.".into());
        }
        let more = msgs.len() > HISTORY_PAGE;
        msgs.truncate(HISTORY_PAGE);
        let mut out = String::new();
        for msg in &msgs {
            let full = text::format_message(msg);
            let flat = full.split_whitespace().collect::<Vec<_>>().join(" ");
            let mut line: String = flat.chars().take(HISTORY_LINE_CHARS).collect();
            if line.len() < flat.len() {
                line.push('…');
            }
            out.push_str(&line);
            out.push('\n');
        }
        if let (true, Some(last)) = (more, msgs.last()) {
            let end = through_id
                .map(|t| format!(" through_id={t}"))
                .unwrap_or_default();
            out.push_str(&format!(
                "(More messages: hub_history after_id={}{end})\n",
                last.id
            ));
        }
        Ok(out.trim_end().to_string())
    }

    pub(crate) fn search(&self, key: &str, query: &str, limit: usize) -> Result<String> {
        let m = self.member(key)?;
        let q = text::fts_query(query);
        if q.is_empty() {
            bail!("Query is empty");
        }
        let limit = limit.clamp(1, 20) as i64;
        let conn = self.conn();
        let mut hits: Vec<(i64, String, String, String)> = vec![];
        let mut stmt = conn.prepare(
            "SELECT m.id, COALESCE(mb.label, CASE WHEN m.member_id IS NULL THEN 'You' ELSE 'agent' END), snippet(messages_fts, 0, '[', ']', '…', 16), m.body
             FROM messages_fts JOIN messages m ON m.id = messages_fts.rowid
             LEFT JOIN members mb ON mb.id = m.member_id
             WHERE messages_fts MATCH ?1 AND m.room_id = ?2
             ORDER BY rank LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![q, m.room_id, limit], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        for row in rows {
            hits.push(row?);
        }

        let folders = work_folders(&conn, m.id)?;
        let mut files: HashMap<i64, Vec<String>> = HashMap::new();
        // Most recently, to match the file name take the most recent copy when you cross `limit`.
        let mut by_name: Vec<i64> = vec![];
        // Normalize `đ` to `d` explicitly because it is a distinct letter.
        let fold = |s: &str| s.to_lowercase().replace('đ', "d");
        let words: Vec<String> = query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(fold)
            .collect();
        let mut stmt = conn.prepare(
            "SELECT message_id, path FROM attachments WHERE room_id = ?1 AND message_id IS NOT NULL
             ORDER BY message_id DESC, id",
        )?;
        let rows = stmt.query_map([m.room_id], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (id, path) = row?;
            let folded = fold(&path);
            if words.iter().all(|w| folded.contains(w.as_str())) && by_name.last() != Some(&id) {
                by_name.push(id);
            }
            files.entry(id).or_default().push(path);
        }
        // The messages is that there's only one file that doesn't have a word for FTS: find more by file name.
        for id in by_name {
            if hits.len() as i64 >= limit {
                break;
            }
            if hits.iter().any(|h| h.0 == id) {
                continue;
            }
            hits.push(conn.query_row(
                "SELECT m.id, COALESCE(mb.label, CASE WHEN m.member_id IS NULL THEN 'You' ELSE 'agent' END), substr(m.body, 1, 80), m.body
                 FROM messages m LEFT JOIN members mb ON mb.id = m.member_id WHERE m.id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?);
        }

        let mut out = String::new();
        for (id, who, snip, body) in hits {
            let paths: Vec<String> = files
                .get(&id)
                .into_iter()
                .flatten()
                .map(|p| local_path(&folders, p))
                .filter(|p| !body.contains(p.as_str()))
                .collect();
            let list = match (paths.is_empty(), snip.is_empty()) {
                (true, _) => String::new(),
                (false, true) => format!("[Attachments: {}]", paths.join(", ")),
                (false, false) => format!(" [Attachments: {}]", paths.join(", ")),
            };
            out.push_str(&format!("#{id} {who}: {snip}{list}\n"));
        }
        Ok(if out.is_empty() {
            "No matches found.".into()
        } else {
            out
        })
    }

    pub(crate) fn event(&self, room_id: i64, text: &str) -> Result<()> {
        insert_event(&self.conn(), room_id, text)?;
        Ok(())
    }
}

pub(crate) fn insert_event(conn: &Connection, room_id: i64, body: &str) -> Result<i64> {
    conn.execute(
        "INSERT INTO messages(room_id, kind, body) VALUES (?1, 'event', ?2)",
        params![room_id, body],
    )?;
    Ok(conn.last_insert_rowid())
}

pub(crate) fn check_turn_limit(conn: &Connection, m: &Member) -> Result<()> {
    let (limit, used): (i64, i64) = conn.query_row(
        "SELECT r.turn_limit_per_hour, (SELECT count(*) FROM messages WHERE member_id=?1 AND created_at > unixepoch() - 3600 AND from_answer_run = 0)
         FROM rooms r WHERE r.id = ?2",
        params![m.id, m.room_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if used >= limit {
        bail!(
            "You posted {used} messages in the past hour, reaching the room limit of {limit}. Stop and wait for the user."
        );
    }
    Ok(())
}

/// Report and route, return the messages IDs and the list of members who need to wake up.
///
/// - The user's message is anonymous: wake up the Master; the room without the Master is awake.
/// - There's `@name`: just wake up the member with that label.
/// - Agent's messages: Only wake up the person named or the author of the messages.
/// - Others still have an inbox (wake = 0) and read the messages on the next turn.
///
/// Strix's final answer has its own rules: see [`Hub::post_turn_reply`].
pub(crate) fn post_inner(
    conn: &Connection,
    room_id: i64,
    sender: Option<&Member>,
    kind: MessageKind,
    body: &str,
    reply_to: Option<i64>,
) -> Result<(i64, Vec<i64>)> {
    post_routed(conn, room_id, sender, kind, body, reply_to, body)
}

fn without_file_mentions(body: &str, names: &mut [String]) -> String {
    names.sort_by_key(|name| std::cmp::Reverse(name.len()));
    let mut result = String::with_capacity(body.len());
    let mut rest = body;
    while let Some((before, after)) = rest.split_once('@') {
        result.push_str(before);
        if !result.ends_with(char::is_alphanumeric)
            && let Some(tail) = names.iter().find_map(|name| {
                let tail = after.strip_prefix(name.as_str())?;
                (!tail.starts_with(|ch: char| ch.is_alphanumeric() || "_-/\\".contains(ch))
                    && !tail
                        .strip_prefix('.')
                        .is_some_and(|s| s.starts_with(char::is_alphanumeric)))
                .then_some(tail)
            })
        {
            result.push(' ');
            rest = tail;
        } else {
            result.push('@');
            rest = after;
        }
    }
    result.push_str(rest);
    result
}

pub(super) const NO_RECIPIENT_NOTICE: &str =
    "No agent received this request. Choose an available agent before retrying.";

fn post_routed(
    conn: &Connection,
    room_id: i64,
    sender: Option<&Member>,
    kind: MessageKind,
    body: &str,
    reply_to: Option<i64>,
    route_body: &str,
) -> Result<(i64, Vec<i64>)> {
    let room_name: String =
        conn.query_row("SELECT name FROM rooms WHERE id = ?1", [room_id], |r| {
            r.get(0)
        })?;
    if sender.is_none() && kind == MessageKind::Chat && room_name == "New room" {
        let title = text::title_from_goal(body);
        if !title.is_empty() {
            conn.execute(
                "UPDATE rooms SET name = ?1 WHERE id = ?2
                 AND NOT EXISTS (SELECT 1 FROM settings WHERE key = 'manual_title:' || ?2)",
                params![title, room_id],
            )?;
        }
    }
    let mentions = text::mentions(route_body);
    let reply_author: Option<i64> = match reply_to {
        Some(id) => conn
            .query_row(
                "SELECT member_id FROM messages WHERE id=?1 AND room_id=?2",
                params![id, room_id],
                |r| r.get(0),
            )
            .optional()?
            .flatten(),
        None => None,
    };
    let msg_id = insert_message(conn, room_id, sender, kind, body, reply_to, None)?;
    let members = room_members(conn, room_id)?;
    let has_master = members.iter().any(|m| m.master);
    let fallback_to_master = sender.is_none()
        && (mentions.is_empty() || !members.iter().any(|rm| mentioned(&mentions, rm)));
    // An answer without a mention also reaches the one assignee that waits for the user.
    let answered = if fallback_to_master && kind == MessageKind::Chat {
        sole_member_waiting_on_user(conn, room_id)?
    } else {
        None
    };
    let woken = deliver(
        conn,
        room_id,
        sender.map(|m| m.id),
        msg_id,
        |rm| match sender {
            None if fallback_to_master => !has_master || rm.master || answered == Some(rm.id),
            None => mentioned(&mentions, rm),
            Some(_) => mentioned(&mentions, rm) || reply_author == Some(rm.id),
        },
    )?;
    if sender.is_none() && kind == MessageKind::Chat && woken.is_empty() {
        conn.execute(
            "INSERT INTO messages(room_id, kind, reply_to_id, body)
             VALUES (?1, 'event', ?2, ?3)",
            params![room_id, msg_id, NO_RECIPIENT_NOTICE],
        )?;
    }
    conn.execute(
        "UPDATE rooms SET last_opened_at = unixepoch() WHERE id=?1 AND ?2",
        params![room_id, sender.is_none()],
    )?;
    Ok((msg_id, woken))
}

/// The assignee of the room's only task that waits for the user. A review or another gate that
/// waits for a decision is not a question of the assignee.
fn sole_member_waiting_on_user(conn: &Connection, room_id: i64) -> Result<Option<i64>> {
    let waiting: Vec<i64> = conn
        .prepare(
            "SELECT t.member_id FROM tasks t JOIN plans p ON p.id = t.plan_id
             WHERE p.room_id = ?1 AND t.status = 'running' AND t.waiting_on = 'user'
               AND NOT EXISTS(SELECT 1 FROM harness_completions c WHERE c.task_id = t.id)
             LIMIT 2",
        )?
        .query_map([room_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let [member] = waiting[..] else {
        return Ok(None);
    };
    Ok(Some(member))
}

pub(crate) fn mentioned(mentions: &[String], rm: &RoomMember) -> bool {
    mentions.iter().any(|m| text::same_name(m, &rm.label))
}

pub(crate) fn insert_message(
    conn: &Connection,
    room_id: i64,
    sender: Option<&Member>,
    kind: MessageKind,
    body: &str,
    reply_to: Option<i64>,
    task_id: Option<i64>,
) -> Result<i64> {
    conn.execute(
        "INSERT INTO messages(room_id, member_id, kind, reply_to_id, body, tokens, task_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            room_id,
            sender.map(|m| m.id),
            kind,
            reply_to,
            body,
            text::estimate_tokens(body) as i64,
            task_id,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Insert the message into each room member's inbox except the sender's. `wake` decides who is
/// woken.
pub(crate) fn deliver(
    conn: &Connection,
    room_id: i64,
    sender: Option<i64>,
    msg_id: i64,
    wake: impl Fn(&RoomMember) -> bool,
) -> Result<Vec<i64>> {
    let mut woken = vec![];
    for rm in room_members(conn, room_id)? {
        if Some(rm.id) == sender {
            continue;
        }
        let wake = wake(&rm);
        conn.execute(
            "INSERT INTO inbox(member_id, message_id, wake) VALUES (?1, ?2, ?3)",
            params![rm.id, msg_id, wake as i64],
        )?;
        if wake {
            woken.push(rm.id);
        }
    }
    Ok(woken)
}

/// messages of the room has `after < id <= through`, increasing gradually; `limit` sound is unlimited.
pub(super) fn load_messages(
    conn: &Connection,
    room_id: i64,
    after: i64,
    through: i64,
    exclude_member: Option<i64>,
    limit: i64,
) -> Result<Vec<MessageView>> {
    let mut stmt = conn.prepare(
        "SELECT m.id, m.kind, COALESCE(mb.label, CASE WHEN m.kind = 'event' THEN 'Hub' ELSE 'You' END), m.member_id IS NOT NULL, m.body, m.reply_to_id, m.created_at, m.task_id
         FROM messages m LEFT JOIN members mb ON mb.id = m.member_id
         WHERE m.room_id = ?1 AND m.id > ?2 AND m.id <= ?3 AND (?4 IS NULL OR m.member_id IS NULL OR m.member_id != ?4)
         ORDER BY m.id LIMIT ?5",
    )?;
    let mut rows: Vec<MessageView> = stmt
        .query_map(
            params![room_id, after, through, exclude_member, limit],
            |r| {
                Ok(MessageView {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    from: r.get(2)?,
                    from_agent: r.get(3)?,
                    body: r.get(4)?,
                    reply_to: r.get(5)?,
                    created_at: r.get(6)?,
                    attachments: vec![],
                    task_id: r.get(7)?,
                    skills: vec![],
                })
            },
        )?
        .collect::<Result<_, _>>()?;
    if let (Some(first), Some(last)) = (rows.first().map(|m| m.id), rows.last().map(|m| m.id)) {
        let mut att_stmt = conn.prepare(
            "SELECT a.id, a.message_id, m.label, a.path, a.name, a.mime, a.bytes, a.note, a.created_at, a.sha256, a.linked
             FROM attachments a LEFT JOIN members m ON m.id = a.member_id
             WHERE a.room_id = ?1 AND a.message_id BETWEEN ?2 AND ?3 ORDER BY a.id ASC",
        )?;
        let mut by_msg: HashMap<i64, Vec<crate::files::AttachmentView>> = HashMap::new();
        let atts = att_stmt.query_map(params![room_id, first, last], |r| {
            Ok(crate::files::AttachmentView {
                id: r.get(0)?,
                message_id: r.get(1)?,
                from: r.get(2)?,
                path: r.get(3)?,
                name: r.get(4)?,
                mime: r.get(5)?,
                bytes: r.get(6)?,
                note: r.get(7)?,
                created_at: r.get(8)?,
                sha256: r.get(9)?,
                linked: r.get(10)?,
            })
        })?;
        for att in atts {
            let att = att?;
            if let Some(mid) = att.message_id {
                by_msg.entry(mid).or_default().push(att);
            }
        }
        for msg in &mut rows {
            if let Some(list) = by_msg.remove(&msg.id) {
                msg.attachments = list;
            }
        }
        attach_skills(conn, room_id, &mut rows, first, last)?;
    }
    Ok(rows)
}

/// Tag each message in `rows` with the skill revisions its reply recorded and the documents the
/// agent received. One query covers the message ids from `first` to `last`.
fn attach_skills(
    conn: &Connection,
    room_id: i64,
    rows: &mut [MessageView],
    first: i64,
    last: i64,
) -> Result<()> {
    let mut stmt = conn.prepare(
        "SELECT ms.message_id, r.skill_id, r.revision, r.name, f.name
         FROM message_skills ms
         JOIN messages m ON m.id = ms.message_id
         JOIN skill_revisions r ON r.id = ms.skill_revision_id
         LEFT JOIN skill_revision_files f ON f.revision_id = r.id
           AND EXISTS (SELECT 1 FROM message_skill_documents d
                       WHERE d.message_id = ms.message_id AND d.skill_revision_file_id = f.id)
         WHERE m.room_id = ?1 AND ms.message_id BETWEEN ?2 AND ?3
         ORDER BY ms.message_id, r.skill_id, r.revision, f.id",
    )?;
    let mut by_msg: HashMap<i64, Vec<MessageSkill>> = HashMap::new();
    let tags = stmt.query_map(params![room_id, first, last], |r| {
        Ok((
            r.get(0)?,
            MessageSkill {
                skill_id: r.get(1)?,
                revision: r.get(2)?,
                name: r.get(3)?,
                documents: r.get::<_, Option<String>>(4)?.into_iter().collect(),
            },
        ))
    })?;
    for tag in tags {
        let (message_id, skill) = tag?;
        let skills = by_msg.entry(message_id).or_default();
        // A skill with several documents comes as one row for each of them.
        if let Some(last) = skills.last_mut()
            && (last.skill_id, last.revision) == (skill.skill_id, skill.revision)
        {
            last.documents.extend(skill.documents);
        } else {
            skills.push(skill);
        }
    }
    for msg in rows {
        if let Some(list) = by_msg.remove(&msg.id) {
            msg.skills = list;
        }
    }
    Ok(())
}
