use super::digest::{RoomDecisions, room_decisions};
use super::handoff::append_session_handoff;
use super::room_folder::room_folder_in;
use super::skill_list::append_skill_list;
use super::*;
use std::{cmp::Reverse, collections::BTreeMap};

const ROOM_DIGEST_TOKENS: usize = 3_000;
const ROOM_DIGEST_WITH_DECISIONS_TOKENS: usize = 4_500;
const DIGEST_TASK_TITLE_TOKENS: usize = 500;
const DIGEST_MESSAGE_FLOOR: usize = 16_000;
const OMITTED_LIST_LIMIT: usize = 5;

impl Hub {
    /// Take the unreadable messages immediately, with a change of context.
    pub fn read(&self, key: &str) -> Result<String> {
        let m = self.member(key)?;
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        let briefing = briefing(self, &tx, &m)?;
        briefing.acknowledge(&tx, m.id, self.has_active_turn(m.id))?;
        self.keep_requests_to_rerun(&tx, m.id)?;
        tx.commit()?;
        Ok(briefing.text)
    }

    fn has_active_turn(&self, member_id: i64) -> bool {
        crate::lock_or_recover(&self.active_turns, "active_turns").contains_key(&member_id)
    }

    #[cfg(test)]
    pub(crate) fn has_wake(&self, member_id: i64) -> Result<bool> {
        let conn = self.conn();
        Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM inbox WHERE member_id=?1 AND wake=1 AND delivered_at IS NULL)",
            [member_id],
            |r| r.get(0),
        )?)
    }
}

/// Member's work directory and the room's folder, if you know both.
pub(super) fn work_folders(
    conn: &Connection,
    member_id: i64,
) -> Result<Option<(PathBuf, PathBuf)>> {
    Ok(conn
        .query_row(
            "SELECT mb.folder, COALESCE(r.folder, p.folder)
             FROM members mb JOIN rooms r ON r.id = mb.room_id
             JOIN projects p ON p.id = r.project_id WHERE mb.id = ?1 AND mb.folder IS NOT NULL",
            [member_id],
            |r| Ok((r.get::<_, String>(0)?.into(), r.get::<_, String>(1)?.into())),
        )
        .optional()?)
}

/// Agent working on another folder (worktree) that doesn't have files just in the project (`.strix/files/`)
/// by gitignore): giving the full path instead of the relatively unopened path.
pub(super) fn local_path(folders: &Option<(PathBuf, PathBuf)>, rel: &str) -> String {
    if let Some((mine, project)) = folders {
        let full = project.join(rel);
        if !mine.join(rel).exists() && full.is_file() {
            return full.to_string_lossy().replace('\\', "/");
        }
    }
    rel.to_string()
}

/// Change the attached messages tracking to the reader (see [`local_path`]).
pub(super) fn localize_attachments(msgs: &mut [MessageView], folders: &Option<(PathBuf, PathBuf)>) {
    for a in msgs.iter_mut().flat_map(|msg| &mut msg.attachments) {
        a.path = local_path(folders, &a.path);
    }
}

/// Cut the `id` messages content to a maximum of about `max_tokens`, with enough reading.
pub(super) fn clip_message(s: &str, max_tokens: usize, id: i64) -> String {
    if text::estimate_tokens(s) <= max_tokens {
        return s.to_string();
    }
    let hint = format!("… (truncated. Read the full message with hub_history message_id={id})");
    let budget = max_tokens.saturating_sub(text::estimate_tokens(&hint));
    text::take_tokens(s, budget).to_owned() + &hint
}

/// `note` is simply a shortened version of `reply` (see how `tasks` self-filled notes from the final answer).
fn is_cut_of(note: &str, reply: &str) -> bool {
    let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let note = flat(note);
    flat(reply).starts_with(note.trim_end_matches('…').trim_end())
}

/// The rendered room context for a member and the message boundary it covers.
///
/// Members who just joined or just changed labels receive the full package with room information.
struct RoomBriefing {
    text: String,
    through: Option<i64>,
    handoff_id: Option<i64>,
}

impl RoomBriefing {
    /// Mark the briefing as read by the member.
    fn acknowledge(&self, conn: &Connection, member_id: i64, active_turn: bool) -> Result<()> {
        let updated = conn.execute(
            "UPDATE members
             SET read_upto_msg_id = CASE
                     WHEN ?2 IS NULL OR read_upto_msg_id > ?2 THEN read_upto_msg_id ELSE ?2 END,
                 summary_seen_version = 0
             WHERE id = ?1 AND status != 'removed'",
            params![member_id, self.through],
        )?;
        if updated != 0
            && let Some(id) = self.handoff_id
        {
            let deleted = conn.execute(
                "DELETE FROM member_handoffs WHERE member_id = ?1 AND id = ?2",
                params![member_id, id],
            )?;
            if deleted != 0 {
                tracing::debug!(target: super::LOG_TARGET, member = member_id, handoff = id, "Acknowledged session handoff");
            }
        }
        if let Some(through) = self.through {
            let mark = if active_turn {
                Some(
                    conn.query_row("SELECT COALESCE(max(id), 0) FROM messages", [], |row| {
                        row.get(0)
                    })?,
                )
            } else {
                None
            };
            settle_inbox_through(conn, member_id, through, mark, None)?;
        }
        Ok(())
    }
}

fn append_task_context(
    conn: &Connection,
    m: &Member,
    folders: &Option<(PathBuf, PathBuf)>,
    shown_whole: &HashSet<i64>,
    out: &mut String,
) -> Result<()> {
    let open_task: Option<(i64, String, String, String)> = conn
        .query_row(
            "SELECT t.id, l.name, t.title, t.brief
             FROM tasks t JOIN labels l ON l.id = t.label_id
             WHERE t.member_id = ?1 AND t.status IN ('queued', 'running', 'failed')
             ORDER BY t.id LIMIT 1",
            [m.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    if let Some((tid, tlabel, ttitle, tbrief)) = open_task {
        out.push_str(&format!("\n## Your task\n#{tid} ({tlabel}): {ttitle}\n"));
        if !tbrief.trim().is_empty() {
            out.push_str(&format!("{}\n", tbrief.trim()));
        }
        let deps: Vec<(i64, String, String, Option<String>)> = conn
            .prepare(
                "SELECT dep.id, l.name, dep.title, dep.note
                 FROM task_deps d
                 JOIN tasks dep ON dep.id = d.depends_on
                 JOIN labels l ON l.id = dep.label_id
                 WHERE d.task_id = ?1
                 ORDER BY dep.id ASC",
            )?
            .query_map([tid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<Result<_, _>>()?;
        if !deps.is_empty() {
            let mut att_stmt = conn.prepare(
                "SELECT a.path FROM attachments a JOIN messages msg ON msg.id = a.message_id
                 WHERE msg.task_id = ?1 ORDER BY a.id ASC",
            )?;
            // Criticism of stored messages is a result; no (click Mark done, error turn) is
            // merely a transfer of notes, so that messages of ununderstood progress is a result.
            let mut reply_stmt = conn.prepare(
                "SELECT msg.id, msg.body FROM tasks t JOIN messages msg ON msg.id = t.result_msg_id
                 WHERE t.id = ?1 AND t.status = 'done' AND msg.member_id = t.member_id",
            )?;
            let mut quoted = 0usize;
            for (dep_id, dep_label, dep_title, dep_note) in deps {
                let reply: Option<(i64, String)> = reply_stmt
                    .query_row([dep_id], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()?;
                let mut line = format!("- Depends on #{dep_id} ({dep_label}): {dep_title}");
                // The result line, and this package has either the result content or just the information.
                let mut result_line = String::new();
                let mut has_content = false;
                if let Some((msg_id, body)) = &reply {
                    if shown_whole.contains(msg_id) {
                        has_content = true;
                        result_line = format!("  Result: see #{msg_id} above.\n");
                    } else {
                        let excerpt = clip_message(body.trim(), DEP_REPLY_TOKENS, *msg_id);
                        let t = text::estimate_tokens(&excerpt);
                        if quoted + t <= DEP_TOTAL_TOKENS {
                            quoted += t;
                            has_content = true;
                            result_line = format!("  Result (#{msg_id}): {excerpt}\n");
                        } else {
                            result_line = format!("  Result: #{msg_id}\n");
                        }
                    }
                }
                // Remove notes that repeat only the beginning of the answer, unless the contents are abbreviated.
                if let Some(note) = dep_note
                    .as_deref()
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .filter(|n| {
                        !(has_content && reply.as_ref().is_some_and(|(_, body)| is_cut_of(n, body)))
                    })
                {
                    line.push_str(&format!(" — {note}"));
                }
                let mut paths = Vec::new();
                for raw_path in att_stmt.query_map([dep_id], |r| r.get::<_, String>(0))? {
                    let p = local_path(folders, &raw_path?);
                    if !paths.contains(&p) {
                        paths.push(p);
                    }
                }
                if !paths.is_empty() {
                    line.push_str(&format!(" [Attachments: {}]", paths.join(", ")));
                }
                line.push('\n');
                line.push_str(&result_line);
                out.push_str(&line);
            }
        }
    }

    Ok(())
}

/// Label whose members receive the design kit section in their context pack.
const DESIGN_LABEL: &str = "Design";

/// The project's current kit classes for design members (#64). The rule itself is in their
/// label instructions.
fn design_kit_section(conn: &Connection, room_id: i64) -> Result<String> {
    Ok(match room_folder_in(conn, room_id)? {
        Some(f) => crate::design_rules::briefing_section(Path::new(&f)),
        None => {
            "\n## Design kit\nThis room has no project folder, so there is no kit class list.\n"
                .to_string()
        }
    })
}

fn briefing(hub: &Hub, conn: &Connection, m: &Member) -> Result<RoomBriefing> {
    let room = briefing_room(conn, m)?;
    let mut out = String::new();
    if m.needs_full {
        append_room_header(&room, &mut out);
        append_label_context(hub, conn, m, &mut out)?;
    }

    let folders = work_folders(conn, m.id)?;
    let resumed = m.read_upto.is_some();
    let mut budget = briefing_budget(m.session_context_window, resumed);
    // The least the messages may get once the skill list takes its share.
    let mut message_floor = if resumed {
        RESUMED_CONTEXT_BUDGET_TOKENS
    } else {
        CONTEXT_BUDGET_TOKENS
    };
    let decisions = room_decisions(conn, m)?;
    if resumed {
        if let Some(decisions) = decisions {
            out.push_str(&decisions.resumed_section());
        }
    } else if append_room_digest(conn, m, &folders, decisions.as_ref(), &mut out)? > 0 {
        // The own-message share in append_messages is a quarter of this reduced budget.
        budget = (budget / 2).max(DIGEST_MESSAGE_FLOOR);
        message_floor = DIGEST_MESSAGE_FLOOR;
    }

    let handoff_id = append_session_handoff(conn, m, &mut out, &mut budget)?;
    let skill_tokens = append_skill_list(conn, &mut out)?;
    budget = budget
        .saturating_sub(skill_tokens)
        .max(message_floor.min(budget));
    let mut messages = briefing_messages(conn, m)?;
    localize_attachments(&mut messages.msgs, &folders);
    let shown_whole = append_messages(m, &messages, budget, &mut out);
    append_task_context(conn, m, &folders, &shown_whole, &mut out)?;

    let through = conn.query_row(
        "SELECT max(id) FROM messages WHERE room_id = ?1",
        [m.room_id],
        |r| r.get(0),
    )?;
    Ok(RoomBriefing {
        text: out.trim_end().to_string(),
        through,
        handoff_id,
    })
}

fn append_room_digest(
    conn: &Connection,
    m: &Member,
    folders: &Option<(PathBuf, PathBuf)>,
    decisions: Option<&RoomDecisions>,
    out: &mut String,
) -> Result<usize> {
    let heading = "\n## Room digest\n";
    let decisions = decisions
        .map(RoomDecisions::fresh_section)
        .unwrap_or_default();
    let cap = if decisions.is_empty() {
        ROOM_DIGEST_TOKENS
    } else {
        ROOM_DIGEST_WITH_DECISIONS_TOKENS
    };
    let budget = (cap - text::estimate_tokens(heading))
        .saturating_sub(text::estimate_tokens(&decisions))
        .min(ROOM_DIGEST_TOKENS - text::estimate_tokens(heading));
    // Keep room for useful paths even when a large plan fills the task section.
    let mut file_query = conn.prepare(
        "SELECT name, path FROM attachments
         WHERE room_id = ?1 AND message_id IS NOT NULL ORDER BY id DESC LIMIT 10",
    )?;
    let file_rows = file_query.query_map([m.room_id], |row| {
        let name: String = row.get(0)?;
        let path: String = row.get(1)?;
        Ok(format!("- {name} — {}", local_path(folders, &path)))
    })?;
    let files = digest_section("Recent files", file_rows, budget)?;
    let tasks = digest_tasks(conn, m.room_id, budget - text::estimate_tokens(&files))?;
    if decisions.is_empty() && tasks.is_empty() && files.is_empty() {
        return Ok(0);
    }
    let start = out.len();
    out.push_str(heading);
    out.push_str(&decisions);
    out.push_str(&tasks);
    out.push_str(&files);
    Ok(text::estimate_tokens(&out[start..]))
}

/// Show current task state, with open tasks by newest ID first, then the ten most
/// recently finished tasks. `digest_section` stops at the first line that does
/// not fit, dropping the rest in this order.
pub(super) fn digest_tasks(conn: &Connection, room_id: i64, budget: usize) -> Result<String> {
    let mut query = conn.prepare(
        "WITH room_tasks AS (
             SELECT t.id, t.status, l.name, t.title, t.finished_at,
                    t.result_msg_id,
                    substr(t.note, 1, 200) AS note, t.status IN ('done', 'cancelled') AS finished
             FROM tasks t JOIN plans p ON p.id = t.plan_id JOIN labels l ON l.id = t.label_id
             WHERE p.room_id = ?1
         ), recent_finished AS (
             SELECT * FROM room_tasks WHERE finished ORDER BY finished_at DESC, id DESC LIMIT 10
         )
         SELECT * FROM (
             SELECT * FROM room_tasks WHERE NOT finished
             UNION ALL SELECT * FROM recent_finished
         ) ORDER BY finished, CASE WHEN finished THEN finished_at END DESC, id DESC",
    )?;
    let rows = query.query_map([room_id], |row| {
        let id: i64 = row.get("id")?;
        let status: String = row.get("status")?;
        let label: String = row.get("name")?;
        let title: String = row.get("title")?;
        let mut line = format!(
            "- #{id} [{status}] {label}: {}",
            text::take_tokens(&title, DIGEST_TASK_TITLE_TOKENS)
        );
        if row.get("finished")? {
            let note: Option<String> = row.get("note")?;
            if let Some(note) = note
                .as_deref()
                .map(str::trim)
                .filter(|note| !note.is_empty())
            {
                line.push_str(&format!(" — {note}"));
            }
            if let Some(result_id) = row.get::<_, Option<i64>>("result_msg_id")? {
                line.push_str(&format!(" (result #{result_id})"));
            }
        }
        Ok(line)
    })?;
    digest_section("Tasks", rows, budget)
}

fn digest_section(
    name: &str,
    rows: impl Iterator<Item = rusqlite::Result<String>>,
    budget: usize,
) -> Result<String> {
    let heading = format!("\n### {name}\n");
    let mut remaining = budget.saturating_sub(text::estimate_tokens(&heading));
    let mut section = String::new();
    for row in rows {
        let line = row?.replace(['\r', '\n'], " ") + "\n";
        let cost = text::estimate_tokens(&line);
        if cost > remaining {
            break;
        }
        if section.is_empty() {
            section.push_str(&heading);
        }
        section.push_str(&line);
        remaining -= cost;
    }
    Ok(section)
}

struct BriefingRoom {
    code: String,
    name: String,
    goal: String,
}

fn briefing_room(conn: &Connection, m: &Member) -> Result<BriefingRoom> {
    Ok(conn.query_row(
        "SELECT code, name, goal FROM rooms WHERE id = ?1",
        [m.room_id],
        |r| {
            Ok(BriefingRoom {
                code: r.get(0)?,
                name: r.get(1)?,
                goal: r.get(2)?,
            })
        },
    )?)
}

fn append_room_header(room: &BriefingRoom, out: &mut String) {
    let BriefingRoom { code, name, goal } = room;
    out.push_str(&format!("ROOM {code} \"{name}\"\n"));
    if !goal.is_empty() {
        out.push_str(&format!("Goal: {goal}\n"));
    }
}

fn append_label_context(hub: &Hub, conn: &Connection, m: &Member, out: &mut String) -> Result<()> {
    struct FullLabel {
        name: String,
        instructions: String,
    }
    let labels: Vec<FullLabel> = conn
        .prepare(
            "SELECT l.name, l.instructions
                     FROM member_labels ml JOIN labels l ON l.id = ml.label_id
                     WHERE ml.member_id = ?1 ORDER BY l.builtin DESC, l.id ASC",
        )?
        .query_map([m.id], |r| {
            Ok(FullLabel {
                name: r.get(0)?,
                instructions: r.get(1)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    let has_code = hub.label_writer(conn, m.id)?;
    let role_tag = if m.is_master { "Master" } else { "Member" };
    let label_names = if labels.is_empty() {
        "no labels assigned".to_string()
    } else {
        labels
            .iter()
            .map(|l| l.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    out.push_str(&format!(
        "You: {} ({role_tag}), labels: {label_names}, member_key = {}\n",
        m.label, m.key
    ));
    if has_code {
        out.push_str("Code write access: enabled for this turn\n");
    } else if hub.turn_can_request_write(m.id) {
        out.push_str("Code write access: disabled for this turn, which starts read-only. For a file change or command, call hub_request_write(member_key, reason), then end the turn.\n");
    } else {
        out.push_str("Code write access: disabled for this turn. Notify the Master if project files need changes.\n");
    }
    append_other_members_labels(conn, m, out)?;
    if labels.is_empty() {
        out.push_str("\nYou have no labels yet. Follow any task the Hub assigns to you.\n");
    } else {
        let with_instr: Vec<&FullLabel> = labels
            .iter()
            .filter(|l| !l.instructions.trim().is_empty())
            .collect();
        if !with_instr.is_empty() {
            out.push_str("\n## Your label instructions\n");
            for l in with_instr {
                out.push_str(&format!("### {}\n{}\n", l.name, l.instructions.trim()));
            }
        }
        if labels
            .iter()
            .any(|l| text::same_name(&l.name, DESIGN_LABEL))
        {
            out.push_str(&design_kit_section(conn, m.room_id)?);
        }
    }
    if m.is_master {
        out.push_str(
            "\n## Master responsibilities\n\
             You communicate directly with the user on behalf of the room.\n\
             - Answer questions and handle small tasks within your labels.\n\
             - For work with multiple parts or providers, plan with `hub_tasks` (specify `label`, `title`, `brief`, `after`), then summarize it to the user in your final response. Avoid extra `@` mentions for tasks already assigned through `hub_tasks`.\n\
             - Labels are assignment priority; if no member holds a label, `hub_tasks` assigns another active member.\n\
             - Briefly summarize the result to the user when the plan is complete.\n",
        );
    }
    Ok(())
}

fn append_other_members_labels(conn: &Connection, m: &Member, out: &mut String) -> Result<()> {
    let other_rows: Vec<(i64, String, bool)> = conn
        .prepare(
            "SELECT mb.id, mb.label, r.master_member_id IS mb.id
                     FROM members mb JOIN rooms r ON r.id = mb.room_id
                     WHERE mb.room_id = ?1 AND mb.status != 'removed' AND mb.id != ?2
                     ORDER BY mb.id",
        )?
        .query_map(params![m.room_id, m.id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?
        .collect::<Result<_, _>>()?;
    if !other_rows.is_empty() {
        let mut label_stmt = conn.prepare(
            "SELECT l.name FROM member_labels ml JOIN labels l ON l.id = ml.label_id
                     WHERE ml.member_id = ?1 ORDER BY l.builtin DESC, l.id ASC",
        )?;
        let mut others = Vec::with_capacity(other_rows.len());
        for (oid, olabel, is_other_master) in other_rows {
            let onames: Vec<String> = label_stmt
                .query_map([oid], |r| r.get(0))?
                .collect::<Result<_, _>>()?;
            let tag = if is_other_master { " (Master)" } else { "" };
            let list = if onames.is_empty() {
                "no labels assigned".to_string()
            } else {
                onames.join(", ")
            };
            others.push(format!("{olabel}{tag}: {list}"));
        }
        out.push_str(&format!("Other members: {}\n", others.join("; ")));
    }
    Ok(())
}

struct BriefingMessages {
    msgs: Vec<MessageView>,
    own: HashSet<i64>,
    peers: HashSet<i64>,
    called: HashSet<i64>,
}

/// Undelivered messages that wake `m` although it already read past them, for example a user
/// request forwarded from a removed Master.
fn missed_wake_messages(conn: &Connection, m: &Member, after: i64) -> Result<Vec<MessageView>> {
    let ids: Vec<i64> = conn
        .prepare(
            "SELECT message_id FROM inbox
             WHERE member_id = ?1 AND wake = 1 AND delivered_at IS NULL AND message_id <= ?2
             ORDER BY message_id",
        )?
        .query_map(params![m.id, after], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut missed = Vec::with_capacity(ids.len());
    for id in ids {
        missed.extend(load_messages(conn, m.room_id, id - 1, id, None, 1)?);
    }
    Ok(missed)
}

fn briefing_messages(conn: &Connection, m: &Member) -> Result<BriefingMessages> {
    let after = m.read_upto.unwrap_or(0);
    let mut msgs = load_messages(
        conn,
        m.room_id,
        after,
        i64::MAX,
        m.read_upto.map(|_| m.id),
        -1,
    )?;
    let missed = missed_wake_messages(conn, m, after)?;
    msgs.splice(0..0, missed);
    // A fresh session also needs the member's own replies, subject to a separate budget.
    let own: HashSet<i64> = match m.read_upto {
        Some(_) => HashSet::new(),
        None => conn
            .prepare("SELECT id FROM messages WHERE room_id = ?1 AND member_id = ?2")?
            .query_map(params![m.room_id, m.id], |r| r.get(0))?
            .collect::<Result<_, _>>()?,
    };
    let peers = conn
        .prepare(
            "SELECT id FROM messages
             WHERE room_id = ?1 AND id > ?2
               AND member_id IS NOT NULL AND member_id != ?3 AND kind != 'event'",
        )?
        .query_map(params![m.room_id, after, m.id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    // Keep wake messages, including direct notices whose inbox entries were
    // already marked delivered before the agent called hub_read on a resumed
    // session. On a fresh session (rollover), already-delivered history may be
    // omitted so the Room digest and recent messages fit within budget.
    let called: HashSet<i64> = conn
        .prepare(
            "SELECT message_id FROM inbox
             WHERE member_id = ?1 AND wake = 1
               AND (delivered_at IS NULL OR (?3 AND message_id > ?2))",
        )?
        .query_map(params![m.id, after, m.read_upto.is_some()], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    msgs.retain(|msg| {
        msg.kind != MessageKind::Event
            || called.contains(&msg.id)
            || !crate::permissions::is_permission_notice(&msg.body)
    });
    Ok(BriefingMessages {
        msgs,
        own,
        peers,
        called,
    })
}

pub(super) fn briefing_budget(window: Option<i64>, resumed: bool) -> usize {
    let (floor, percent, ceiling) = if resumed {
        (RESUMED_CONTEXT_BUDGET_TOKENS, 3, 24_000)
    } else {
        (CONTEXT_BUDGET_TOKENS, 12, 96_000)
    };
    let Some(window) = window.filter(|&window| window > 0) else {
        return floor;
    };
    let mut budget = (window.saturating_mul(percent) / 100).clamp(floor as i64, ceiling);
    if !resumed {
        let rollover = crate::agents::session_rollover_limit_for(Some(window));
        budget = budget.min((rollover / 4).max(floor as i64));
    }
    budget as usize
}

/// Minimum token reserve kept for each older wake message when newer wake messages
/// compete for the briefing budget, leaving room for a clipped prefix and `hub_history` hint.
const CALLED_MIN_TOKENS: usize = 32;

/// Reserve budget for wake messages first so none are dropped. Newest wake messages
/// stay whole when they fit while leaving room for older wake messages; any wake
/// message that exceeds its remaining share is shortened through [`clip_message`].
fn select_called_messages(
    messages: &BriefingMessages,
    budget: usize,
    selected: &mut [Option<String>],
    shown_whole: &mut HashSet<i64>,
    used: &mut usize,
    own_used: &mut usize,
) {
    let called: Vec<(usize, &MessageView, String, usize)> = messages
        .msgs
        .iter()
        .enumerate()
        .filter(|(_, msg)| messages.called.contains(&msg.id))
        .map(|(idx, msg)| {
            let whole = text::format_message(msg);
            let cost = text::estimate_tokens(&whole);
            (idx, msg, whole, cost)
        })
        .collect();
    // Prefix sums of per-message minimum reserves so newest wake messages leave room for older ones.
    let mut reserve_before = Vec::with_capacity(called.len());
    let mut acc = 0usize;
    for (_, _, _, cost) in &called {
        reserve_before.push(acc);
        acc = acc.saturating_add((*cost).min(CALLED_MIN_TOKENS));
    }
    let mut remaining_budget = budget;
    for (pos, (idx, msg, whole, cost)) in called.into_iter().enumerate().rev() {
        let reserve = reserve_before[pos];
        let available = remaining_budget.saturating_sub(reserve);
        let line = if cost <= available {
            whole.clone()
        } else {
            let cap = available.max(remaining_budget / (pos + 1));
            clip_message(&whole, cap, msg.id)
        };
        let t = text::estimate_tokens(&line);
        *used += t;
        remaining_budget = remaining_budget.saturating_sub(t);
        if messages.own.contains(&msg.id) {
            *own_used += t;
        }
        if line == whole {
            shown_whole.insert(msg.id);
        }
        selected[idx] = Some(line);
    }
}

// Reserve wake messages first, fill the rest newest first, then display in
// chronological order. Task context can skip replies that were already shown in full.
fn append_messages(
    m: &Member,
    messages: &BriefingMessages,
    budget: usize,
    out: &mut String,
) -> HashSet<i64> {
    let own_budget = budget / 4;
    let mut selected: Vec<Option<String>> = vec![None; messages.msgs.len()];
    let mut used = 0usize;
    let mut own_used = 0usize;
    let mut dropped: Vec<&MessageView> = vec![];
    let mut shown_whole: HashSet<i64> = HashSet::new();
    select_called_messages(
        messages,
        budget,
        &mut selected,
        &mut shown_whole,
        &mut used,
        &mut own_used,
    );
    for (idx, msg) in messages.msgs.iter().enumerate().rev() {
        if selected[idx].is_some() {
            continue;
        }
        let mine = messages.own.contains(&msg.id);
        let whole = text::format_message(msg);
        let line = if mine {
            clip_message(&whole, OWN_MESSAGE_TOKENS, msg.id)
        } else if messages.peers.contains(&msg.id) {
            clip_message(&whole, PEER_MESSAGE_TOKENS, msg.id)
        } else {
            whole.clone()
        };
        let t = text::estimate_tokens(&line);
        if used + t > budget || (mine && own_used + t > own_budget) {
            dropped.push(msg);
            continue;
        }
        used += t;
        if mine {
            own_used += t;
        }
        if line == whole {
            shown_whole.insert(msg.id);
        }
        selected[idx] = Some(line);
    }
    let lines: Vec<String> = selected.into_iter().flatten().collect();
    if !lines.is_empty() {
        out.push_str(&format!(
            "\n## New messages ({})\n{}\n",
            lines.len(),
            lines.join("\n")
        ));
    } else if !m.needs_full && dropped.is_empty() {
        out.push_str("No new messages.\n");
    }
    // `dropped` ranks from new to old.
    if let (Some(newest), Some(oldest)) = (dropped.first(), dropped.last()) {
        let (max, min) = (newest.id, oldest.id);
        out.push_str(&format!(
            "({} messages omitted to fit the context budget, from #{min} to #{max}. Use hub_history after_id={} through_id={max} to list them or hub_history message_id=N to read one in full. {})\n",
            dropped.len(),
            min - 1,
            omitted_breakdown(&dropped)
        ));
    }
    shown_whole
}

/// Who sent the omitted messages and which tasks they belong to, so the agent can
/// judge whether to read them. The user comes first, then the largest counts.
pub(super) fn omitted_breakdown(dropped: &[&MessageView]) -> String {
    let mut senders: BTreeMap<&str, usize> = BTreeMap::new();
    let mut tasks: BTreeMap<i64, usize> = BTreeMap::new();
    for msg in dropped {
        *senders.entry(text::sender_label(msg)).or_default() += 1;
        if let Some(task) = msg.task_id {
            *tasks.entry(task).or_default() += 1;
        }
    }
    let mut senders: Vec<_> = senders.into_iter().collect();
    // The sort is stable and the map is ordered by name, so ties stay alphabetical.
    senders.sort_by_key(|&(name, count)| (name != text::USER_LABEL, Reverse(count)));
    let mut tasks: Vec<_> = tasks.into_iter().collect();
    tasks.sort_by_key(|&(_, count)| Reverse(count));
    let senders = senders.iter().map(|(name, n)| format!("{name} {n}"));
    let mut summary = format!("Senders: {}.", limited_list(senders));
    if !tasks.is_empty() {
        let tasks = tasks.iter().map(|(id, n)| format!("#{id} ({n})"));
        summary.push_str(&format!(" Tasks: {}.", limited_list(tasks)));
    }
    summary
}

/// Join the first [`OMITTED_LIST_LIMIT`] entries and count the rest.
fn limited_list(entries: impl ExactSizeIterator<Item = String>) -> String {
    let total = entries.len();
    let mut shown: Vec<String> = entries.take(OMITTED_LIST_LIMIT).collect();
    if total > OMITTED_LIST_LIMIT {
        shown.push(format!("and {} more", total - OMITTED_LIST_LIMIT));
    }
    shown.join(", ")
}

#[cfg(test)]
mod tests {
    use super::{BriefingMessages, append_messages, briefing_budget};
    use crate::agents::session_rollover_limit_for;
    use crate::hub::{Member, MessageView};
    use crate::text;
    use std::collections::HashSet;

    fn test_member() -> Member {
        Member {
            id: 1,
            room_id: 1,
            label: "Claude".into(),
            app: "claude_code".into(),
            read_upto: Some(0),
            key: "mk_test".into(),
            status: crate::hub::MemberStatus::Waiting,
            is_master: true,
            session_context_window: None,
            needs_full: false,
        }
    }

    fn test_msg(id: i64, from: &str, from_agent: bool, body: String) -> MessageView {
        MessageView {
            id,
            kind: crate::hub::MessageKind::Chat,
            from: from.into(),
            from_agent,
            body,
            reply_to: None,
            created_at: 0,
            attachments: vec![],
            task_id: None,
            skills: vec![],
        }
    }

    #[test]
    fn append_messages_reserves_budget_for_called_messages_in_display_order() {
        let member = test_member();
        let msgs = vec![
            test_msg(10, "You", false, "short wake".into()),
            test_msg(11, "Codex", true, "日".repeat(400)),
            test_msg(12, "You", false, format!("HUGE_WAKE {}", "日".repeat(600))),
            test_msg(13, "Codex", true, "日".repeat(400)),
        ];
        let briefing_msgs = BriefingMessages {
            msgs,
            own: HashSet::new(),
            peers: HashSet::from([11, 13]),
            called: HashSet::from([10, 12]),
        };
        let budget = 200;
        let mut out = String::new();
        let shown_whole = append_messages(&member, &briefing_msgs, budget, &mut out);

        assert!(out.contains("#10 User: short wake"), "{out}");
        assert!(out.contains("#12 User: HUGE_WAKE"), "{out}");
        assert!(out.contains("hub_history message_id=12"), "{out}");
        assert!(shown_whole.contains(&10));
        assert!(!shown_whole.contains(&12));
        // Chronological order preserved (#10 appears before #12).
        let pos10 = out.find("#10 User:").unwrap();
        let pos12 = out.find("#12 User:").unwrap();
        assert!(pos10 < pos12, "{out}");
        // Non-called messages that could not fit are omitted, while called ones stay within budget.
        assert!(out.contains("2 messages omitted"), "{out}");
        let section = out
            .split("## New messages (2)\n")
            .nth(1)
            .unwrap()
            .split("\n(2 messages omitted")
            .next()
            .unwrap();
        assert!(
            text::estimate_tokens(section) <= budget,
            "selected lines exceeded budget: {} > {budget}",
            text::estimate_tokens(section)
        );
    }

    #[test]
    fn briefing_budget_scales_above_the_fallbacks() {
        for (window, fresh, resumed) in [
            (None, 32_000, 8_000),
            (Some(-1), 32_000, 8_000),
            (Some(0), 32_000, 8_000),
            (Some(10_000), 32_000, 8_000),
            (Some(200_000), 32_000, 8_000),
            (Some(500_000), 60_000, 15_000),
            (Some(1_000_000), 96_000, 24_000),
            (Some(i64::MAX), 96_000, 24_000),
        ] {
            let cap = (session_rollover_limit_for(window) / 4).max(32_000) as usize;
            assert_eq!(briefing_budget(window, false), fresh.min(cap), "{window:?}");
            assert_eq!(briefing_budget(window, true), resumed, "{window:?}");
        }
    }

    #[test]
    fn briefing_budgets_respect_floors_and_the_fresh_rollover_cap() {
        for window in (1_000..=2_000_000).step_by(1_000).map(Some) {
            let cap = (session_rollover_limit_for(window) / 4).max(32_000) as usize;
            assert!((32_000..=cap.min(96_000)).contains(&briefing_budget(window, false)));
            assert!((8_000..=24_000).contains(&briefing_budget(window, true)));
        }
    }
}
