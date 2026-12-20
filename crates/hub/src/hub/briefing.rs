use super::digest::{RoomDecisions, room_decisions};
use super::handoff::append_session_handoff;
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
        let briefing = briefing(self, &tx, &m, None)?;
        briefing.acknowledge(&tx, m.id, None, self.has_active_turn(m.id))?;
        tx.commit()?;
        Ok(briefing.text)
    }

    fn has_active_turn(&self, member_id: i64) -> bool {
        crate::lock_or_recover(&self.active_turns, "active_turns").contains_key(&member_id)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn preview_isolated_briefing(&self, key: &str) -> Result<RoomBriefing> {
        let conn = self.conn();
        let m = find_member(&conn, key)?.ok_or_else(|| anyhow!("Invalid member_key"))?;
        let through = self.isolated_read_boundary(m.id);
        let preview = briefing(self, &conn, &m, through)?;
        // Negative values still require a full briefing on disconnect. A later
        // invalidation writes -1 again, even if this preview was already full.
        if m.needs_full {
            conn.execute(
                "UPDATE members SET summary_seen_version = -2 WHERE id = ?1",
                [m.id],
            )?;
        }
        Ok(preview)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn isolated_read_boundary(&self, member_id: i64) -> Option<i64> {
        crate::lock_or_recover(&self.active_turns, "active_turns")
            .get(&member_id)
            .map(|turn| turn.inbox_mark)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn acknowledge_isolated_briefing(
        &self,
        member_id: i64,
        session: &str,
        briefing: &RoomBriefing,
    ) -> Result<()> {
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        briefing.acknowledge(
            &tx,
            member_id,
            Some(session),
            self.has_active_turn(member_id),
        )?;
        tx.commit()?;
        Ok(())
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

/// Member's work directory and the room's project directory, if you know both.
pub(super) fn work_folders(
    conn: &Connection,
    member_id: i64,
) -> Result<Option<(PathBuf, PathBuf)>> {
    Ok(conn
        .query_row(
            "SELECT mb.folder, p.folder FROM members mb JOIN rooms r ON r.id = mb.room_id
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
fn clip_message(s: &str, max_tokens: usize, id: i64) -> String {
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

/// Pack the context for the member and mark it as read.
///
/// Members need sufficient packages (just in, just in or just changing roles) to receive room information and
/// The rendered room context and the message boundary it covers.
pub(crate) struct RoomBriefing {
    pub(crate) text: String,
    through: Option<i64>,
    handoff_id: Option<i64>,
}

impl RoomBriefing {
    fn acknowledge(
        &self,
        conn: &Connection,
        member_id: i64,
        session: Option<&str>,
        active_turn: bool,
    ) -> Result<()> {
        let updated = conn.execute(
            "UPDATE members
             SET read_upto_msg_id = CASE
                     WHEN ?2 IS NULL OR read_upto_msg_id > ?2 THEN read_upto_msg_id ELSE ?2 END,
                 summary_seen_version = CASE
                     WHEN ?3 IS NOT NULL AND summary_seen_version = -1 THEN -1 ELSE 0 END
             WHERE id = ?1 AND status != 'removed' AND (?3 IS NULL OR cli_session_id = ?3)",
            params![member_id, self.through, session],
        )?;
        if updated == 0 && session.is_some() {
            bail!("The isolated Antigravity session changed before receiving its briefing");
        }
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
            settle_inbox_through(conn, member_id, through, mark)?;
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
    if m.flow == "labels" {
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
                            !(has_content
                                && reply.as_ref().is_some_and(|(_, body)| is_cut_of(n, body)))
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
    }

    Ok(())
}

/// Label whose members receive the design kit section in their context pack.
const DESIGN_LABEL: &str = "Design";
/// Role template whose members receive the design kit section in their context pack.
const DESIGNER_TEMPLATE: &str = "designer";

/// The project's current kit classes for design members (#64). The rule itself is in their
/// label or role instructions.
fn design_kit_section(conn: &Connection, room_id: i64) -> Result<String> {
    let folder: Option<String> = conn
        .query_row(
            "SELECT p.folder FROM rooms r JOIN projects p ON p.id = r.project_id WHERE r.id = ?1",
            [room_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(match folder {
        Some(f) => crate::design_rules::briefing_section(Path::new(&f)),
        None => {
            "\n## Design kit\nThis room has no project folder, so there is no kit class list.\n"
                .to_string()
        }
    })
}

fn briefing(
    hub: &Hub,
    conn: &Connection,
    m: &Member,
    inbox_through: Option<i64>,
) -> Result<RoomBriefing> {
    let room = briefing_room(conn, m)?;
    let mut out = String::new();
    if m.needs_full {
        let uses_labels = m.flow == "labels";
        append_room_header(&room, uses_labels, &mut out);
        if uses_labels {
            append_label_context(hub, conn, m, &mut out)?;
        } else {
            append_role_context(conn, m, &room, &mut out)?;
        }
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
    let decisions = room_decisions(conn, m, inbox_through)?;
    if resumed {
        if let Some(decisions) = decisions {
            out.push_str(&decisions.resumed_section());
        }
    } else if append_room_digest(
        conn,
        m,
        &folders,
        inbox_through,
        decisions.as_ref(),
        &mut out,
    )? > 0
    {
        // The own-message share in append_messages is a quarter of this reduced budget.
        budget = (budget / 2).max(DIGEST_MESSAGE_FLOOR);
        message_floor = DIGEST_MESSAGE_FLOOR;
    }

    let handoff_id = append_session_handoff(conn, m, &mut out, &mut budget)?;
    let skill_tokens = append_skill_list(conn, m, &mut out)?;
    budget = budget
        .saturating_sub(skill_tokens)
        .max(message_floor.min(budget));
    let mut messages = briefing_messages(conn, m, inbox_through)?;
    localize_attachments(&mut messages.msgs, &folders);
    let shown_whole = append_messages(m, &messages, budget, &mut out);
    append_task_context(conn, m, &folders, &shown_whole, &mut out)?;

    let through = conn.query_row(
        "SELECT max(id) FROM messages WHERE room_id = ?1 AND id <= ?2",
        params![m.room_id, inbox_through.unwrap_or(i64::MAX)],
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
    inbox_through: Option<i64>,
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
         WHERE room_id = ?1 AND message_id <= ?2 ORDER BY id DESC LIMIT 10",
    )?;
    let file_rows = file_query.query_map(
        params![m.room_id, inbox_through.unwrap_or(i64::MAX)],
        |row| {
            let name: String = row.get(0)?;
            let path: String = row.get(1)?;
            Ok(format!("- {name} — {}", local_path(folders, &path)))
        },
    )?;
    let files = digest_section("Recent files", file_rows, budget)?;
    let tasks = digest_tasks(
        conn,
        m.room_id,
        inbox_through,
        budget - text::estimate_tokens(&files),
    )?;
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
fn digest_tasks(
    conn: &Connection,
    room_id: i64,
    inbox_through: Option<i64>,
    budget: usize,
) -> Result<String> {
    let mut query = conn.prepare(
        "WITH room_tasks AS (
             SELECT t.id, t.status, l.name, t.title, t.finished_at,
                    CASE WHEN t.result_msg_id <= ?2 THEN t.result_msg_id END AS result_msg_id,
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
    let rows = query.query_map(params![room_id, inbox_through.unwrap_or(i64::MAX)], |row| {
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
    mode: String,
    writer: Option<String>,
    is_writer: bool,
}

fn briefing_room(conn: &Connection, m: &Member) -> Result<BriefingRoom> {
    Ok(conn.query_row(
        "SELECT r.code, r.name, r.goal, r.mode,
                CASE WHEN r.writer_member_id = ?2 THEN NULL ELSE w.label END,
                r.writer_member_id IS ?2
         FROM rooms r LEFT JOIN members w ON w.id = r.writer_member_id WHERE r.id=?1",
        params![m.room_id, m.id],
        |r| {
            Ok(BriefingRoom {
                code: r.get(0)?,
                name: r.get(1)?,
                goal: r.get(2)?,
                mode: r.get(3)?,
                writer: r.get(4)?,
                is_writer: r.get(5)?,
            })
        },
    )?)
}

fn append_room_header(room: &BriefingRoom, uses_labels: bool, out: &mut String) {
    let BriefingRoom {
        code,
        name,
        goal,
        mode,
        ..
    } = room;
    if uses_labels {
        out.push_str(&format!("ROOM {code} \"{name}\"\n"));
    } else {
        out.push_str(&format!(
            "ROOM {code} \"{name}\", {} mode\n",
            if mode == "auto" { "Auto" } else { "Review" }
        ));
    }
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

fn append_role_context(
    conn: &Connection,
    m: &Member,
    room: &BriefingRoom,
    out: &mut String,
) -> Result<()> {
    out.push_str(&format!(
        "You: {} ({}), member_key = {}\n",
        m.role_name.as_deref().unwrap_or("no role assigned"),
        m.label,
        m.key
    ));
    match room.writer.as_deref() {
                _ if room.is_writer => out.push_str("Designated writer: you\n"),
                Some(w) => out.push_str(&format!(
                    "Designated writer: {w}. Leave project files untouched and send proposed changes to {w}.\n"
                )),
                None => out.push_str("Designated writer: none (all members can write)\n"),
            }
    let mut stmt = conn.prepare(
                "SELECT mb.label, ro.name, mb.observer FROM members mb LEFT JOIN roles ro ON ro.id = mb.role_id
                 WHERE mb.room_id=?1 AND mb.status != 'removed' AND mb.id != ?2 ORDER BY mb.id",
            )?;
    let others: Vec<String> = stmt
        .query_map(params![m.room_id, m.id], |r| {
            let label: String = r.get(0)?;
            let role: Option<String> = r.get(1)?;
            let obs: i64 = r.get(2)?;
            Ok(match (role, obs) {
                (Some(role), _) => format!("{role} ({label})"),
                (None, 1) => format!("{label}, observing"),
                (None, _) => format!("{label}, no role assigned"),
            })
        })?
        .collect::<Result<_, _>>()?;
    if !others.is_empty() {
        out.push_str(&format!("Other members: {}\n", others.join("; ")));
    }
    if let Some(role_id) = m.role_id {
        let instr: String = conn.query_row(
            "SELECT instructions FROM roles WHERE id=?1",
            [role_id],
            |r| r.get(0),
        )?;
        out.push_str(&format!("\n## Your role\n{instr}\n"));
        let template: Option<String> = conn.query_row(
            "SELECT template_id FROM roles WHERE id=?1",
            [role_id],
            |r| r.get(0),
        )?;
        if template.as_deref() == Some(DESIGNER_TEMPLATE) {
            out.push_str(&design_kit_section(conn, m.room_id)?);
        }
    } else if !m.observer {
        out.push_str("\nYou have no role yet. The Hub will wake you when the user assigns one.\n");
    }
    Ok(())
}

struct BriefingMessages {
    msgs: Vec<MessageView>,
    own: HashSet<i64>,
    peers: HashSet<i64>,
    called: HashSet<i64>,
}

fn briefing_messages(
    conn: &Connection,
    m: &Member,
    inbox_through: Option<i64>,
) -> Result<BriefingMessages> {
    let after = m.read_upto.unwrap_or(0);
    let through = inbox_through.unwrap_or(i64::MAX);
    let mut msgs = load_messages(
        conn,
        m.room_id,
        after,
        through,
        m.read_upto.map(|_| m.id),
        -1,
    )?;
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
             WHERE room_id = ?1 AND id > ?2 AND id <= ?3
               AND member_id IS NOT NULL AND member_id != ?4 AND kind != 'event'",
        )?
        .query_map(params![m.room_id, after, through, m.id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    // Keep wake messages, including direct notices whose inbox entries were
    // already marked delivered before the agent called hub_read.
    let called: HashSet<i64> = conn
        .prepare(
            "SELECT message_id FROM inbox WHERE member_id = ?1 AND wake = 1 AND message_id > ?2",
        )?
        .query_map(params![m.id, after], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    msgs.retain(|msg| {
        msg.kind != "event"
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

// Select newest first, then display in chronological order. Task context can
// skip replies that were already shown in full.
fn append_messages(
    m: &Member,
    messages: &BriefingMessages,
    budget: usize,
    out: &mut String,
) -> HashSet<i64> {
    let own_budget = budget / 4;
    let mut lines: Vec<String> = vec![];
    let mut used = 0usize;
    let mut own_used = 0usize;
    let mut dropped: Vec<&MessageView> = vec![];
    let mut shown_whole: HashSet<i64> = HashSet::new();
    for msg in messages.msgs.iter().rev() {
        let mine = messages.own.contains(&msg.id);
        let whole = text::format_message(msg);
        let line = if mine {
            clip_message(&whole, OWN_MESSAGE_TOKENS, msg.id)
        } else if messages.peers.contains(&msg.id) && !messages.called.contains(&msg.id) {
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
        lines.push(line);
    }
    lines.reverse();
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
    use super::briefing_budget;
    use crate::agents::session_rollover_limit_for;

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
