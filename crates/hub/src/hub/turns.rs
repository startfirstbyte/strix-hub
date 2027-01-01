use super::*;
use crate::skills::LoadedSkill;

/// The information check begins with the state key (`ASK`, `BLOCKED`...) followed by
/// white space, `:`, horizontal or end-chain tiles (accept wrapping of `**...**`).
pub(crate) fn starts_with_keyword(body: &str, kw: &str) -> bool {
    let s = body.trim_start();
    let rest = if let Some(inner) = s.strip_prefix("**") {
        let Some(after_kw) = inner.strip_prefix(kw) else {
            return false;
        };
        let Some(after_bold) = after_kw.strip_prefix("**") else {
            return false;
        };
        after_bold
    } else {
        let Some(after_kw) = s.strip_prefix(kw) else {
            return false;
        };
        after_kw
    };
    rest.is_empty()
        || rest.starts_with(|c: char| c.is_whitespace() || matches!(c, ':' | '-' | '—' | '–'))
}

#[derive(Debug, Clone)]
struct TurnContext {
    plan_mark: Option<i64>,
    woken_by_user: bool,
    is_plan_report_only: bool,
    inherited_task_id: Option<i64>,
    ask_asker_member_id: Option<i64>,
}

struct TurnRouting {
    task_id: Option<i64>,
    active_task: Option<i64>,
    inherited_task_id: Option<i64>,
    ask_asker_member_id: Option<i64>,
    plans_to_link: Vec<i64>,
}

struct WakeMsgRow {
    id: i64,
    sender_id: Option<i64>,
    kind: MessageKind,
    body: String,
    task_id: Option<i64>,
}

fn summarize_wakes(
    conn: &Connection,
    member_id: i64,
    wake_rows: &[WakeMsgRow],
) -> Result<(bool, bool, Option<i64>, Option<i64>)> {
    let woken_by_user = wake_rows
        .iter()
        .any(|w| w.sender_id.is_none() && w.kind == MessageKind::Chat);
    let is_plan_report_only = !wake_rows.is_empty()
        && wake_rows.iter().all(|w| {
            w.sender_id.is_none()
                && w.kind == MessageKind::Event
                && (w.body.starts_with(crate::tasks::PLAN_REPORT_PREFIX)
                    || w.body.starts_with(crate::tasks::LEGACY_PLAN_REPORT_PREFIX))
        });
    let inherited_task_id = wake_rows.last().and_then(|w| w.task_id);
    let mut ask_asker_member_id = None;
    // The asker can have left the room: its task then waits on the member that took it over.
    let mut asker_stmt = conn.prepare(
        "SELECT member_id FROM tasks
         WHERE id = ?1 AND (member_id = ?2 OR handed_off_from = ?2)
           AND status = 'running' AND waiting_on = 'provider'",
    )?;
    for w in wake_rows.iter().rev() {
        if let (Some(sender), Some(tid)) = (w.sender_id, w.task_id)
            && sender != member_id
            && let Some(asker) = asker_stmt
                .query_row(params![tid, sender], |r| r.get::<_, i64>(0))
                .optional()?
            && asker != member_id
        {
            ask_asker_member_id = Some(asker);
            break;
        }
    }
    Ok((
        woken_by_user,
        is_plan_report_only,
        inherited_task_id,
        ask_asker_member_id,
    ))
}

fn window_turn_context(conn: &Connection, member_id: i64) -> Result<TurnContext> {
    let latest_wake: Option<i64> = conn
        .query_row(
            "SELECT max(message_id) FROM inbox WHERE member_id = ?1 AND wake = 1",
            [member_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let Some(lw) = latest_wake else {
        return Ok(TurnContext {
            plan_mark: None,
            woken_by_user: false,
            is_plan_report_only: false,
            inherited_task_id: None,
            ask_asker_member_id: None,
        });
    };
    let prev_self_msg: i64 = conn.query_row(
        "SELECT COALESCE(max(id), 0) FROM messages
         WHERE member_id = ?1 AND kind = 'chat' AND from_answer_run = 0 AND id < ?2",
        params![member_id, lw],
        |r| r.get(0),
    )?;
    let wake_rows: Vec<WakeMsgRow> = conn
        .prepare(
            "SELECT msg.id, msg.member_id, msg.kind, msg.body, msg.task_id
             FROM inbox i JOIN messages msg ON msg.id = i.message_id
             WHERE i.member_id = ?1 AND i.wake = 1 AND msg.id > ?2
             ORDER BY msg.id ASC",
        )?
        .query_map(params![member_id, prev_self_msg], |r| {
            Ok(WakeMsgRow {
                id: r.get(0)?,
                sender_id: r.get(1)?,
                kind: r.get(2)?,
                body: r.get(3)?,
                task_id: r.get(4)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    let (woken_by_user, is_plan_report_only, inherited_task_id, ask_asker_member_id) =
        summarize_wakes(conn, member_id, &wake_rows)?;
    Ok(TurnContext {
        plan_mark: None,
        woken_by_user,
        is_plan_report_only,
        inherited_task_id,
        ask_asker_member_id,
    })
}

impl Hub {
    fn resolve_turn_routing(
        &self,
        conn: &Connection,
        m: &Member,
        body: &str,
        start: Option<&TurnStart>,
        members: &[RoomMember],
    ) -> Result<TurnRouting> {
        let ctx = match start {
            Some(s) => TurnContext {
                plan_mark: Some(s.plan_mark),
                woken_by_user: s.woken_by_user,
                is_plan_report_only: s.is_plan_report_only,
                inherited_task_id: s.inherited_task_id,
                ask_asker_member_id: s.ask_asker_member_id,
            },
            None => {
                let active = crate::lock_or_recover(&self.active_turns, "active_turns")
                    .get(&m.id)
                    .cloned();
                match active {
                    Some(s) => TurnContext {
                        plan_mark: Some(s.plan_mark),
                        woken_by_user: s.woken_by_user,
                        is_plan_report_only: s.is_plan_report_only,
                        inherited_task_id: s.inherited_task_id,
                        ask_asker_member_id: s.ask_asker_member_id,
                    },
                    None => window_turn_context(conn, m.id)?,
                }
            }
        };
        let active_task = if ctx.is_plan_report_only {
            None
        } else {
            open_task_for_member(conn, m.id)?
        };
        let plans_to_link: Vec<i64> = if m.is_master {
            match ctx.plan_mark {
                Some(mark) => conn
                    .prepare(
                        "SELECT id FROM plans WHERE room_id = ?1 AND id > ?2 AND message_id IS NULL ORDER BY id ASC",
                    )?
                    .query_map(params![m.room_id, mark], |r| r.get(0))?
                    .collect::<Result<_, _>>()?,
                None => {
                    let latest_wake: i64 = conn
                        .query_row(
                            "SELECT COALESCE(max(message_id), 0) FROM inbox WHERE member_id = ?1 AND wake = 1",
                            [m.id],
                            |r| r.get(0),
                        )?;
                    conn.prepare(
                        "SELECT id FROM plans
                         WHERE room_id = ?1 AND message_id IS NULL AND reported_at IS NULL
                           AND created_at >= COALESCE((SELECT max(created_at) FROM messages WHERE room_id = ?1 AND member_id = ?2 AND kind = 'chat' AND from_answer_run = 0), 0)
                           AND NOT EXISTS(
                               SELECT 1 FROM messages msg JOIN tasks t ON t.id = msg.task_id
                               WHERE t.plan_id = plans.id AND msg.id <= ?3
                           )
                         ORDER BY id ASC",
                    )?
                    .query_map(params![m.room_id, m.id, latest_wake], |r| r.get(0))?
                    .collect::<Result<_, _>>()?
                }
            }
        } else {
            Vec::new()
        };
        let mut task_id = if ctx.is_plan_report_only {
            None
        } else {
            // Just hitting `done` in this turn: the answer is still the result.
            crate::tasks::pending_result_for_member(conn, m.id)?
                .or(active_task)
                .or(ctx.inherited_task_id)
        };
        if ctx.woken_by_user || !plans_to_link.is_empty() {
            task_id = None;
        } else if starts_with_keyword(body, "ASK") || starts_with_keyword(body, "BLOCKED") {
            let mentions = text::mentions(body);
            let mentions_other_provider = members
                .iter()
                .any(|rm| rm.id != m.id && mentioned(&mentions, rm));
            if !mentions_other_provider {
                task_id = None;
            }
        }
        Ok(TurnRouting {
            task_id,
            active_task,
            inherited_task_id: ctx.inherited_task_id,
            ask_asker_member_id: ctx.ask_asker_member_id,
            plans_to_link,
        })
    }

    /// Write the authorized agent message, plan link, and inbox rows. Only
    /// The caller wrapped the call in a transaction and woke the person in `woken`.
    pub(crate) fn post_member_message(
        &self,
        conn: &Connection,
        m: &Member,
        body: &str,
        reply_to: Option<i64>,
    ) -> Result<(i64, Vec<i64>)> {
        let mentions = text::mentions(body);
        let reply_author: Option<i64> = match reply_to {
            Some(id) => conn
                .query_row(
                    "SELECT member_id FROM messages WHERE id=?1 AND room_id=?2",
                    params![id, m.room_id],
                    |r| r.get(0),
                )
                .optional()?
                .flatten(),
            None => None,
        };
        let members = room_members(conn, m.room_id)?;
        let routing = self.resolve_turn_routing(conn, m, body, None, &members)?;
        write_routed_message(conn, m, body, reply_to, &routing, |rm| {
            mentioned(&mentions, rm)
                || reply_author == Some(rm.id)
                || routing.ask_asker_member_id == Some(rm.id)
        })
    }
}

/// Insert the agent's message, link plans that still need a message, and create inbox entries
/// for the other members. `wants` determines which members to wake.
/// Callers provide the transaction so a failure at any step rolls back all three writes.
fn write_routed_message(
    conn: &Connection,
    m: &Member,
    body: &str,
    reply_to: Option<i64>,
    routing: &TurnRouting,
    wants: impl Fn(&RoomMember) -> bool,
) -> Result<(i64, Vec<i64>)> {
    let msg_id = insert_message(
        conn,
        m.room_id,
        Some(m),
        MessageKind::Chat,
        body,
        reply_to,
        routing.task_id,
    )?;
    for pid in &routing.plans_to_link {
        conn.execute(
            "UPDATE plans SET message_id = ?1 WHERE id = ?2 AND message_id IS NULL",
            params![msg_id, pid],
        )?;
    }
    let woken = deliver(conn, m.room_id, Some(m.id), msg_id, wants)?;
    Ok((msg_id, woken))
}

// ---------------------------------------------------- the last answer of the turn

/// The start of an open turn for Agent Strix.
#[derive(Debug, Clone, Default)]
pub(crate) struct TurnStart {
    pub(crate) access: Option<crate::agents::TurnAccess>,
    pub(crate) prior_waiting_on: Option<String>,
    pub(crate) claude_denied: bool,
    // Log deduplication is independent of task settlement.
    pub(crate) claude_denial_logged: bool,
    pub(crate) permission_mode: Option<RoomPermissionMode>,
    /// The latest messages in the agent's inbox: after the turn, this landmark is considered to be
    /// delivered, except for a wake raised after the turn started (see `wakes`).
    pub(crate) inbox_mark: i64,
    /// Hub's latest messages ID: the messages agent sent himself in the turn after this landmark.
    pub(crate) message_mark: i64,
    /// The wake-up call is waiting, which is why it's opening.
    pub(crate) wakes: Vec<i64>,
    pub(crate) plan_mark: i64,
    pub(crate) woken_by_user: bool,
    /// A Hub grant notice woke the member to retry the step the permission unblocked.
    pub(crate) woken_by_grant: bool,
    /// The turn continues a write turn that Apply now stopped.
    pub(crate) woken_to_continue: bool,
    pub(crate) is_plan_report_only: bool,
    /// Open task seen at turn start; only `exec_task_id` drives state and write access.
    pub(crate) task_id: Option<i64>,
    pub(crate) exec_task_id: Option<i64>,
    pub(crate) inherited_task_id: Option<i64>,
    pub(crate) ask_asker_member_id: Option<i64>,
    /// Skill revisions the agent loaded in this turn, one entry per skill, with the documents it
    /// received. The final reply is tagged with them. Only the copy in `Hub::active_turns` changes.
    pub(crate) skill_revisions: Vec<LoadedSkill>,
    /// The agent called `hub_request_write`. Only the copy in `Hub::active_turns` changes.
    pub(crate) write_requested: bool,
    /// The turn has ended and its result is being recorded. Only the copy in `Hub::active_turns`
    /// changes, under the connection lock.
    pub(crate) settling: bool,
    /// Apply now stopped the turn, so it continues after it settles. Changes like `settling`.
    pub(crate) mode_restart: bool,
}

impl Hub {
    /// Just for integration tests: open a turn for `member_id` the way the runner does before the
    /// agent starts, so tools called with the member's key run inside that turn.
    #[cfg(any(test, feature = "test-util"))]
    #[doc(hidden)]
    pub fn open_test_turn(&self, member_id: i64) -> Result<()> {
        let turn = self.turn_start(member_id)?;
        self.register_turn(&self.conn(), member_id, &turn)
    }

    /// Just for integration tests: post the final reply of the turn [`Hub::open_test_turn`] opened,
    /// then close that turn. Returns the id of the message that carries the reply.
    #[cfg(any(test, feature = "test-util"))]
    #[doc(hidden)]
    pub fn finish_test_turn(&self, member_id: i64, reply: &str) -> Result<Option<i64>> {
        let turn = crate::lock_or_recover(&self.active_turns, "active_turns")
            .get(&member_id)
            .cloned()
            .ok_or_else(|| anyhow!("Member {member_id} has no open turn"))?;
        let posted = self.post_turn_reply(member_id, &turn, reply);
        crate::lock_or_recover(&self.active_turns, "active_turns").remove(&member_id);
        posted
    }

    #[cfg(any(test, feature = "test-util"))]
    pub(crate) fn turn_start(&self, member_id: i64) -> Result<TurnStart> {
        let conn = self.conn();
        let room: Option<(i64, Option<RoomPermissionMode>)> = conn
            .query_row(
                "SELECT r.id, r.permission_mode FROM rooms r JOIN members m ON m.room_id = r.id
             WHERE m.id = ?1",
                [member_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (room_id, permission_mode) = room.map_or((None, None), |(id, mode)| (Some(id), mode));
        Self::capture_turn_start(&conn, member_id, room_id, permission_mode)
    }

    pub(crate) fn capture_turn_start(
        conn: &Connection,
        member_id: i64,
        room_id: Option<i64>,
        permission_mode: Option<RoomPermissionMode>,
    ) -> Result<TurnStart> {
        let tx = conn.unchecked_transaction()?;
        let conn = &tx;
        let inbox_mark = inbox_mark_in(conn, member_id)?;
        let message_mark =
            conn.query_row("SELECT COALESCE(max(id), 0) FROM messages", [], |r| {
                r.get(0)
            })?;
        let plan_mark: i64 = match room_id {
            Some(rid) => conn.query_row(
                "SELECT COALESCE(max(id), 0) FROM plans WHERE room_id = ?1",
                [rid],
                |r| r.get(0),
            )?,
            None => 0,
        };
        let wake_rows: Vec<WakeMsgRow> = conn
            .prepare(
                "SELECT msg.id, msg.member_id, msg.kind, msg.body, msg.task_id
                 FROM inbox i JOIN messages msg ON msg.id = i.message_id
                 WHERE i.member_id = ?1 AND i.wake = 1 AND i.delivered_at IS NULL
                 ORDER BY msg.id ASC",
            )?
            .query_map([member_id], |r| {
                Ok(WakeMsgRow {
                    id: r.get(0)?,
                    sender_id: r.get(1)?,
                    kind: r.get(2)?,
                    body: r.get(3)?,
                    task_id: r.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        let wakes: Vec<i64> = wake_rows.iter().map(|w| w.id).collect();
        // Only the Hub writes events without a sender, so an agent cannot forge these wakes.
        let woken_by_hub = |is_notice: fn(&str) -> bool| {
            wake_rows.iter().any(|w| {
                w.sender_id.is_none() && w.kind == MessageKind::Event && is_notice(&w.body)
            })
        };
        let woken_by_grant = woken_by_hub(crate::permissions::is_grant_notice);
        let woken_to_continue = woken_by_hub(crate::agents::is_continue_notice);
        let (woken_by_user, is_plan_report_only, inherited_task_id, ask_asker_member_id) =
            summarize_wakes(conn, member_id, &wake_rows)?;
        let task_id = if is_plan_report_only {
            None
        } else {
            open_task_for_member(conn, member_id)?
        };
        // A side conversation can see an open task without executing it.
        let exec_task_id = match task_id {
            Some(id) if wake_rows.iter().any(|row| row.task_id == Some(id)) => Some(id),
            Some(id) => {
                let woken_by_provider = wake_rows
                    .iter()
                    .any(|row| row.sender_id.is_some_and(|sender| sender != member_id));
                let resumes = conn.query_row(
                    "SELECT COALESCE(t.status = 'running' AND (
                         (t.waiting_on = 'user' AND ?2)
                      OR (t.waiting_on = 'provider' AND ?3)
                      OR (t.waiting_on IS NULL AND ?2 AND NOT EXISTS(
                             SELECT 1 FROM permission_requests q
                             WHERE q.task_id = t.id AND q.status = 'pending'
                               AND q.created_at >= unixepoch() - ?4))), 0)
                     FROM tasks t WHERE t.id = ?1",
                    params![id, woken_by_user, woken_by_provider, REQUEST_TTL_SECS],
                    |row| row.get::<_, bool>(0),
                )?;
                resumes.then_some(id)
            }
            None => None,
        };
        tx.commit()?;
        Ok(TurnStart {
            access: None,
            prior_waiting_on: None,
            claude_denied: false,
            claude_denial_logged: false,
            permission_mode,
            inbox_mark,
            message_mark,
            wakes,
            plan_mark,
            woken_by_user,
            woken_by_grant,
            woken_to_continue,
            is_plan_report_only,
            task_id,
            exec_task_id,
            inherited_task_id,
            ask_asker_member_id,
            skill_revisions: Vec::new(),
            write_requested: false,
            settling: false,
            mode_restart: false,
        })
    }

    /// Remember a skill the agent loaded in its active turn. Loading the same skill again replaces
    /// the earlier entry, so the skill is recorded once with the latest revision. Documents already
    /// received from that same revision stay recorded. Without an active turn there is nothing to
    /// tag, so nothing is recorded.
    pub(crate) fn record_loaded_skill(&self, member_id: i64, mut skill: LoadedSkill) {
        let mut turns = crate::lock_or_recover(&self.active_turns, "active_turns");
        if let Some(turn) = turns.get_mut(&member_id) {
            for earlier in turn
                .skill_revisions
                .extract_if(.., |s| s.skill_id == skill.skill_id)
            {
                if earlier.revision_id == skill.revision_id {
                    skill.documents.extend(earlier.documents);
                }
            }
            skill.documents.sort_unstable();
            skill.documents.dedup();
            turn.skill_revisions.push(skill);
        }
    }

    /// The revision of a skill the agent loaded in its active turn, if it loaded the skill.
    pub(crate) fn loaded_skill_revision(&self, member_id: i64, skill_id: i64) -> Option<i64> {
        crate::lock_or_recover(&self.active_turns, "active_turns")
            .get(&member_id)?
            .skill_revisions
            .iter()
            .find(|s| s.skill_id == skill_id)
            .map(|s| s.revision_id)
    }

    /// Remember a document the agent read from a revision it loaded in its active turn. Nothing is
    /// recorded when the agent has loaded another revision since.
    pub(crate) fn record_skill_document(&self, member_id: i64, revision_id: i64, document_id: i64) {
        let mut turns = crate::lock_or_recover(&self.active_turns, "active_turns");
        let loaded = turns.get_mut(&member_id).and_then(|turn| {
            turn.skill_revisions
                .iter_mut()
                .find(|s| s.revision_id == revision_id)
        });
        if let Some(skill) = loaded
            && !skill.documents.contains(&document_id)
        {
            skill.documents.push(document_id);
        }
    }

    fn loaded_skills(&self, member_id: i64) -> Vec<LoadedSkill> {
        crate::lock_or_recover(&self.active_turns, "active_turns")
            .get(&member_id)
            .map(|turn| turn.skill_revisions.clone())
            .unwrap_or_default()
    }

    pub(crate) fn active_turn_access(&self, member_id: i64) -> Option<crate::agents::TurnAccess> {
        crate::lock_or_recover(&self.active_turns, "active_turns")
            .get(&member_id)
            .and_then(|turn| turn.access)
    }

    /// Tokens that fire when the member's running turn is cancelled and when its provider process
    /// exits. `None` when the member has no running turn.
    pub(crate) fn turn_tokens(
        &self,
        member_id: i64,
    ) -> Option<(
        tokio_util::sync::CancellationToken,
        tokio_util::sync::CancellationToken,
    )> {
        let cancelled = crate::lock_or_recover(&self.agent_runs, "agent_runs")
            .get(&member_id)
            .cloned()?;
        let exited = crate::lock_or_recover(&self.turn_exits, "turn_exits")
            .get(&member_id)
            .cloned()?;
        Some((cancelled, exited))
    }

    pub(crate) fn active_permission_mode(&self, member_id: i64) -> Option<RoomPermissionMode> {
        crate::lock_or_recover(&self.active_turns, "active_turns")
            .get(&member_id)
            .and_then(|turn| turn.permission_mode)
    }

    /// Post the last answer of a successful turn into the agent's chat messages.
    /// The agent left the room, either observing or not.
    /// `hub_post` in the same turn returns the ID of the messages.
    ///
    /// Wake up the person who was `@`, not according to the law to respond to the message.
    /// This turn, if the agent is alerted or assigned, wake up the Master, so it's
    /// The hourly messages limit is still posted, but it's not up.
    /// who, so the two agents calling back will stop themselves; a chain of events telling who hasn't been called.
    pub(crate) fn post_turn_reply(
        &self,
        member_id: i64,
        start: &TurnStart,
        reply: &str,
    ) -> Result<Option<i64>> {
        let reply = reply.trim();
        if reply.is_empty() {
            return Ok(None);
        }
        // `start` is a snapshot from the turn's start. The skills loaded since then are in the map.
        // Read them before taking the connection lock: `active_turns` is never held across it.
        let loaded_skills = self.loaded_skills(member_id);
        let (id, woken, pr_scan) = {
            let conn = self.conn();
            let m = member_by_id(&conn, member_id)?;
            if m.status == MemberStatus::Removed {
                return Ok(None);
            }
            let posted: Vec<(i64, String)> = conn
                .prepare(
                    "SELECT msg.id, msg.body FROM messages msg
                     WHERE msg.member_id = ?1 AND msg.kind = 'chat' AND msg.from_answer_run = 0
                       AND msg.id > ?2
                       AND NOT (substr(msg.body, 1, 5) = 'FILE '
                                AND EXISTS (SELECT 1 FROM attachments a WHERE a.message_id = msg.id))
                     ORDER BY msg.id DESC",
                )?
                .query_map(params![m.id, start.message_mark], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?
                .collect::<Result<_, _>>()?;
            let existing_id = posted
                .into_iter()
                .find(|(_, body)| body.trim() == reply)
                .map(|(id, _)| id);
            let body = if existing_id.is_some() {
                reply.to_string()
            } else {
                cap_reply(reply)
            };
            // Use one transaction for the message, the plan link, inbox entries, and the notice for blocked recipients.
            let tx = conn.unchecked_transaction()?;
            let members = room_members(&tx, m.room_id)?;
            let routing = self.resolve_turn_routing(&tx, &m, &body, Some(start), &members)?;
            let is_task_turn = routing.task_id.is_some()
                || routing.active_task.is_some()
                || routing.inherited_task_id.is_some();
            let wake_master = !m.is_master && !is_task_turn && woken_by_agent(&tx, m.id, start)?;
            let muted = check_turn_limit(&tx, &m).is_err();
            if let Some(id) = existing_id {
                // The reply repeats an earlier post: reuse it, tag skills, and apply turn-end wakes.
                let woken = wake_existing_reply(
                    &tx,
                    &m,
                    id,
                    &members,
                    wake_master,
                    routing.ask_asker_member_id,
                    muted,
                )?;
                crate::skills::tag_message(&tx, id, &loaded_skills)?;
                tx.commit()?;
                (id, woken, None)
            } else {
                let mentions = text::mentions(&body);
                let calls = |rm: &RoomMember| {
                    mentioned(&mentions, rm)
                        || (wake_master && rm.master)
                        || routing.ask_asker_member_id == Some(rm.id)
                };
                let (id, woken) =
                    write_routed_message(&tx, &m, &body, None, &routing, |rm| !muted && calls(rm))?;
                crate::skills::tag_message(&tx, id, &loaded_skills)?;
                if muted {
                    note_muted_calls(&tx, &m, calls)?;
                }
                tx.commit()?;
                (id, woken, Some((m.room_id, body)))
            }
        };
        self.wake(&woken);
        if let Some((room_id, body)) = pr_scan
            && let Err(e) = self.link_prs_from_text(room_id, &body, "agent")
        {
            tracing::warn!(target: super::LOG_TARGET, "Could not track the PR referenced in message #{id}: {e}");
        }
        Ok(Some(id))
    }
}

/// The newest message in the member's inbox, read or not.
pub(crate) fn inbox_mark_in(conn: &Connection, member_id: i64) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COALESCE(max(message_id), 0) FROM inbox WHERE member_id = ?1",
        [member_id],
        |r| r.get(0),
    )?)
}

/// Apply final-reply wake routing (`wake_master` and `ask_asker_member_id`) onto an
/// existing message posted earlier in the same turn, without creating a duplicate message.
fn wake_existing_reply(
    conn: &Connection,
    sender: &Member,
    msg_id: i64,
    members: &[RoomMember],
    wake_master: bool,
    ask_asker_member_id: Option<i64>,
    muted: bool,
) -> Result<Vec<i64>> {
    let mut already_woken_stmt = conn.prepare(
        "SELECT EXISTS(SELECT 1 FROM inbox WHERE member_id = ?1 AND message_id = ?2 AND wake = 1)",
    )?;
    let mut targets = Vec::new();
    for rm in members {
        if rm.id == sender.id {
            continue;
        }
        let should_wake = (wake_master && rm.master) || ask_asker_member_id == Some(rm.id);
        if !should_wake {
            continue;
        }
        let already_woken: bool =
            already_woken_stmt.query_row(params![rm.id, msg_id], |r| r.get(0))?;
        if !already_woken {
            targets.push(rm.id);
        }
    }
    if targets.is_empty() {
        return Ok(Vec::new());
    }
    if muted {
        note_muted_calls(conn, sender, |rm| targets.contains(&rm.id))?;
        return Ok(Vec::new());
    }
    for &target_id in &targets {
        conn.execute(
            "INSERT INTO inbox(member_id, message_id, wake, delivered_at, turn_read_mark)
             VALUES (?1, ?2, 1, NULL, NULL)
             ON CONFLICT(member_id, message_id) DO UPDATE
             SET wake = 1, delivered_at = NULL, turn_read_mark = NULL",
            params![target_id, msg_id],
        )?;
    }
    tracing::debug!(
        target: super::LOG_TARGET,
        room = sender.room_id,
        member = sender.id,
        message = msg_id,
        woken = targets.len(),
        "Woke recipients for repeated final reply"
    );
    Ok(targets)
}

/// Notify the room which agents a blocked reply could not wake, so the user can see
/// where work has stalled.
fn note_muted_calls(
    conn: &Connection,
    sender: &Member,
    calls: impl Fn(&RoomMember) -> bool,
) -> Result<()> {
    let names: Vec<String> = room_members(conn, sender.room_id)?
        .into_iter()
        .filter(|rm| rm.id != sender.id && calls(rm))
        .map(|rm| format!("@{}", rm.label))
        .collect();
    if !names.is_empty() {
        insert_event(
            conn,
            sender.room_id,
            &format!(
                "{} reached the hourly room message limit. The reply is visible, but {} could not be woken. Mention the agent to continue.",
                sender.label,
                names.join(", ")
            ),
        )?;
    }
    Ok(())
}

/// Leaked with non-user alert: agent's message, or commissioned assignment.
/// It's the message that comes in the middle of the turn that the agent has read.
/// Turn, resume) is following the last caller.
pub(super) fn woken_by_agent(conn: &Connection, member_id: i64, start: &TurnStart) -> Result<bool> {
    let mut ids = start.wakes.clone();
    let mid_turn: Vec<i64> = conn
        .prepare(
            "SELECT message_id FROM inbox WHERE member_id = ?1 AND wake = 1 AND message_id > ?2 AND delivered_at IS NOT NULL",
        )?
        .query_map(params![member_id, start.inbox_mark], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    ids.extend(mid_turn);
    // 1: agent call; 0: user call; NULL: other line of Hub.
    const CALLER: &str = "CASE WHEN msg.member_id IS NOT NULL THEN 1
                               WHEN msg.kind = 'chat' THEN 0 END";
    let mut stmt = conn.prepare(&format!(
        "SELECT {CALLER} FROM messages msg WHERE msg.id = ?1"
    ))?;
    let mut by_user = false;
    for id in ids {
        let caller: Option<Option<bool>> = stmt.query_row([id], |r| r.get(0)).optional()?;
        match caller.flatten() {
            Some(true) => return Ok(true),
            Some(false) => by_user = true,
            None => {}
        }
    }
    if by_user {
        return Ok(false);
    }
    let earlier: Option<bool> = conn
        .query_row(
            &format!(
                "SELECT {CALLER} FROM inbox i JOIN messages msg ON msg.id = i.message_id
                 WHERE i.member_id = ?1 AND i.wake = 1 AND i.message_id <= ?2 AND ({CALLER}) IS NOT NULL
                 ORDER BY i.message_id DESC LIMIT 1"
            ),
            params![member_id, start.inbox_mark],
            |r| r.get(0),
        )
        .optional()?;
    Ok(earlier == Some(true))
}

/// Cut off the answer too [`MAX_REPLY_TOKENS`].
pub(super) fn cap_reply(reply: &str) -> String {
    const NOTE: &str = "\n\n(Strix truncated this reply because it exceeded the length limit.)";
    if text::estimate_tokens(reply) <= MAX_REPLY_TOKENS {
        return reply.to_string();
    }
    let budget = MAX_REPLY_TOKENS.saturating_sub(text::estimate_tokens(NOTE));
    text::take_tokens(reply, budget).to_owned() + NOTE
}
