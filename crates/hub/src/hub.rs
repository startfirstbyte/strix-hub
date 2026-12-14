//! Hub core: rooms, members, messages, routing, and context packs.
//!
//! All database writes go through this layer. MCP tools and the management API call
//! public methods on [`Hub`].

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use anyhow::{Result, anyhow, bail};
use rand::Rng;
use rusqlite::{Connection, OptionalExtension, named_params, params};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::{
    agents::Provider,
    permissions::{FullAccessGrant, PENDING_REQUEST_FILTER, REQUEST_TTL_SECS, RoomPermissionMode},
    tasks::{defer_plan_assignments, open_task_for_member, settle_inbox_through},
    text,
};

/// Reject messages above this estimated token limit.
pub const MAX_MESSAGE_TOKENS: usize = 1500;
/// Strix posts the turn's final reply and truncates it at this limit. Keep it below
/// [`CONTEXT_BUDGET_TOKENS`] so another agent can receive the message.
pub const MAX_REPLY_TOKENS: usize = 6000;
/// `roles.template_id` of the Master role: the user-talking tip, one person per room.
pub const MASTER_TEMPLATE: &str = "master";
/// Open the first round of the handover event.
const HANDOFF_EVENT_PREFIX: &str = "Assigned work to @";
const LEGACY_HANDOFF_EVENT_PREFIX: &str = "Giao việc cho @";
/// Nudge the messages section at the opening of the new session.
pub const CONTEXT_BUDGET_TOKENS: usize = 32_000;
/// The sequence has context, just a new piece of messages.
const RESUMED_CONTEXT_BUDGET_TOKENS: usize = 8_000;
/// The new version gets its own messages: naked tokens for each messages story, and the total is no more than a quarter.
/// [`CONTEXT_BUDGET_TOKENS`] to leave room for other people's information.
const OWN_MESSAGE_TOKENS: usize = 2_000;
const OWN_BUDGET_TOKENS: usize = CONTEXT_BUDGET_TOKENS / 4;
/// The token describes the final answer of a dependence, and of everything dependent combined.
const DEP_REPLY_TOKENS: usize = 2000;
const DEP_TOTAL_TOKENS: usize = 8000;
/// Maximum number of messages per listing page of `hub_history`, and number of characters per line.
const HISTORY_PAGE: usize = 20;
const HISTORY_LINE_CHARS: usize = 160;
/// An earlier claim is deleted. The rule of thumb is still valid.
pub const PERMISSION_REQUEST_RETENTION_SECS: i64 = 90 * 86_400;
/// The older inbox line is deleted: only the message book, the message is still in `messages`.
pub const DELIVERED_INBOX_RETENTION_SECS: i64 = 14 * 86_400;
pub struct Hub {
    db: Mutex<Connection>,
    wakers: Mutex<HashMap<i64, Arc<Notify>>>,
    pub base_url: String,
    /// Fingerprints and canvas version numbers of each room (kept in memory only).
    pub(crate) canvas: Mutex<HashMap<i64, (u64, i64)>>,
    /// Per room: size and modification time of each artboard (`page/file`), for the kit lint.
    pub(crate) canvas_files: Mutex<HashMap<i64, crate::watch::ArtboardScan>>,
    /// Room needs to run git and PR right next round.
    pub(crate) git_kicked: Mutex<std::collections::HashSet<i64>>,
    pub(crate) git_kick: Notify,
    /// The agent is on the run, to stop when the agent is removed from the room.
    pub(crate) agent_runs: Mutex<HashMap<i64, tokio_util::sync::CancellationToken>>,
    /// The agent has just been reopened by the user: the agent loop has given up its waiting time.
    pub(crate) wake_now: Mutex<std::collections::HashSet<i64>>,
    /// The most recent user resumption (resume, restart) of each agent: first start turn
    /// If this mark breaks, it won't fail, it won't turn back.
    pub(crate) resumed_at: Mutex<HashMap<i64, std::time::Instant>>,
    /// The time Claude Code is waiting for the user to decide on a permission card in the middle of the turn (see
    /// `permissions/prompt_waits.rs`).
    pub(crate) prompt_waits: crate::permissions::PromptWaits,
    /// The codex file trail was read by each agent.
    pub(crate) codex_rollouts: Mutex<HashMap<i64, PathBuf>>,
    /// The license card has been browsed directly for the waiting turn: after the turn there is no need to call back.
    pub(crate) answered_in_turn: Mutex<std::collections::HashSet<i64>>,
    /// Free RAM: no new turn is opened if it is missing (see `memguard.rs`).
    pub(crate) memory: Mutex<crate::memguard::MemoryGuard>,
    /// The current performance of the turns running (see `activity.rs`), does not record DB.
    pub(crate) activity: Mutex<HashMap<i64, crate::activity::TurnActivity>>,
    /// Initial information of the open Strix agent turns is running (`member_id` → `TurnStart`).
    pub(crate) active_turns: Mutex<HashMap<i64, TurnStart>>,
    pub(crate) full_access_grants: Mutex<HashMap<i64, FullAccessGrant>>,
    /// Hash of the desktop app's in-memory key, required to enable Full access.
    pub(crate) owner_key_hash: std::sync::OnceLock<String>,
    /// `hub_task_update` is updated in the running order (`member_id` → `task_id`).
    pub(crate) task_updated_in_turn: Mutex<HashMap<i64, i64>>,
    /// Keep from recording (or receiving) the attachment file until the recording is in the DB, and during deletion:
    /// Do not delete the uploaded file or `hub_attach`.
    pub(crate) files: Mutex<()>,
    /// Per member: cancelled once the agent loop task of its latest turn has ended.
    pub(crate) turn_exits: Mutex<HashMap<i64, tokio_util::sync::CancellationToken>>,
}

/// An unknown room code. The management API answers it with HTTP 404 on routes that return it.
#[derive(Debug)]
pub struct RoomNotFound(pub String);

impl std::fmt::Display for RoomNotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Room {} does not exist", self.0)
    }
}

impl std::error::Error for RoomNotFound {}

/// Maximum length of a room name set by renaming, in Unicode scalar values.
const MAX_ROOM_NAME_CHARS: usize = 100;
/// How long a deletion waits for a cancelled turn to end before it continues.
const TURN_EXIT_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// What is left to do after the rows of a deleted room are gone.
struct PurgedRoom {
    exits: Vec<tokio_util::sync::CancellationToken>,
    uploads: crate::files::RoomUploads,
    /// One-time Antigravity rules that Strix added to the CLI settings for this room.
    agy_rules: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Member {
    pub id: i64,
    pub room_id: i64,
    pub label: String,
    pub app: String,
    pub role_id: Option<i64>,
    pub role_name: Option<String>,
    pub observer: bool,
    pub read_upto: Option<i64>,
    pub key: String,
    pub status: String,
    pub flow: String,
    pub is_master: bool,
    /// You need to get the full context packet at the next reading (column `summary_seen_version` = -1).
    needs_full: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct LabelView {
    pub id: i64,
    pub name: String,
    pub builtin: bool,
    pub writes_code: bool,
    pub instructions: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemberLabelView {
    pub id: i64,
    pub name: String,
    pub writes_code: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewRoomProvider {
    pub provider: String,
    #[serde(default)]
    pub master: bool,
    #[serde(default)]
    pub label_ids: Vec<i64>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoomDefaultSource {
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoomDefaultProvider {
    pub provider: String,
    pub enabled: bool,
    pub master: bool,
    pub label_ids: Vec<i64>,
    pub model: Option<String>,
    pub effort: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoomDefaults {
    pub from_room: Option<RoomDefaultSource>,
    pub providers: Vec<RoomDefaultProvider>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoomInfo {
    pub id: i64,
    pub code: String,
    pub name: String,
    pub goal: String,
    pub mode: String,
    pub permission_mode: Option<RoomPermissionMode>,
    pub flow: String,
    pub project: Option<String>,
    /// Project number (to get the project permission rule); None if the room does not have a directory yet.
    pub project_id: Option<i64>,
    pub folder: Option<String>,
    /// The agent's authorization number is waiting for the user's approval.
    pub pending_permissions: i64,
    /// The user has the room in the top left of the menu.
    pub pinned: bool,
}

impl RoomInfo {
    fn select_sql() -> String {
        format!(
            "SELECT r.id, r.code, r.name, r.goal, r.mode, r.flow,
                    p.name, p.folder, r.project_id, r.pinned,
                    (SELECT count(*) FROM permission_requests
                     WHERE room_id = r.id AND {PENDING_REQUEST_FILTER}), r.permission_mode
             FROM rooms r LEFT JOIN projects p ON p.id = r.project_id"
        )
    }

    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            code: row.get(1)?,
            name: row.get(2)?,
            goal: row.get(3)?,
            mode: row.get(4)?,
            flow: row.get(5)?,
            project: row.get(6)?,
            folder: row.get(7)?,
            project_id: row.get(8)?,
            pinned: row.get(9)?,
            pending_permissions: row.get(10)?,
            permission_mode: row.get(11)?,
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MessageView {
    pub id: i64,
    pub kind: String,
    pub from: String,
    pub role: Option<String>,
    pub body: String,
    pub reply_to: Option<i64>,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<crate::files::AttachmentView>,
    pub task_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemberView {
    #[serde(skip)]
    pub(crate) isolated: bool,
    pub id: i64,
    pub label: String,
    pub app: String,
    pub role: Option<String>,
    pub status: String,
    pub observer: bool,
    /// The Strix will open and run this agent on its own.
    pub launched: bool,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Agent Strix opens: the last lap is broken due to this error (sleep awaiting rehearsal); `None` = normal.
    pub wake_error: Option<String>,
    /// The only one who recorded the room.
    pub writer: bool,
    /// The window has stopped listening because there's been no work for a long time: sleeping, trusted.
    pub asleep: bool,
    /// Playing the Master.
    pub master: bool,
    /// The tag is attached to the member (in the labeling room).
    pub labels: Vec<MemberLabelView>,
    /// Work is in progress; only when agent Strix is open is `working`.
    pub activity: Option<crate::activity::Activity>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HandoffView {
    pub id: i64,
    pub from: Option<String>,
    pub to_role: String,
    pub brief: String,
    pub status: String,
}

/// A member row before its labels and provider state are filled in.
type MemberRow = (MemberView, String, Option<i64>, Option<i64>, Option<String>);

impl Hub {
    pub fn new(conn: Connection, base_url: impl Into<String>) -> Self {
        Self {
            db: Mutex::new(conn),
            wakers: Mutex::new(HashMap::new()),
            base_url: base_url.into(),
            canvas: Mutex::new(HashMap::new()),
            canvas_files: Mutex::new(HashMap::new()),
            git_kicked: Mutex::new(Default::default()),
            git_kick: Notify::new(),
            agent_runs: Mutex::new(HashMap::new()),
            wake_now: Mutex::new(Default::default()),
            resumed_at: Mutex::new(HashMap::new()),
            prompt_waits: Default::default(),
            codex_rollouts: Default::default(),
            answered_in_turn: Mutex::new(Default::default()),
            memory: Mutex::new(crate::memguard::MemoryGuard::off()),
            activity: Mutex::new(HashMap::new()),
            active_turns: Mutex::new(HashMap::new()),
            full_access_grants: Mutex::new(HashMap::new()),
            owner_key_hash: std::sync::OnceLock::new(),
            task_updated_in_turn: Mutex::new(HashMap::new()),
            files: Mutex::new(()),
            turn_exits: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.db.lock().expect("db mutex")
    }

    fn waker(&self, member_id: i64) -> Arc<Notify> {
        self.wakers
            .lock()
            .expect("wakers")
            .entry(member_id)
            .or_default()
            .clone()
    }

    pub(crate) fn wake(&self, ids: &[i64]) {
        for id in ids {
            self.waker(*id).notify_one();
        }
    }

    // ---------------------------------------------------------------- Rooms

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

    pub fn room_info(&self, code: &str) -> Result<RoomInfo> {
        Self::room_info_in(&self.conn(), code)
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

    /// The user renames a room. The code, and so every link to the room, stays the same.
    pub fn rename_room(&self, code: &str, name: &str) -> Result<RoomInfo> {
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
    pub async fn delete_room(&self, code: &str) -> Result<()> {
        let purged = self.purge_room(code)?;
        // A stopping agent may still be writing files: wait before comparing their content.
        let deadline = tokio::time::Instant::now() + TURN_EXIT_WAIT;
        let mut stopped = true;
        for exit in &purged.exits {
            if tokio::time::timeout_at(deadline, exit.cancelled())
                .await
                .is_err()
            {
                tracing::warn!("Room {code}: an agent turn did not stop in time, keeping uploads");
                stopped = false;
                break;
            }
        }
        for rule in &purged.agy_rules {
            if let Err(e) = crate::agents::remove_agy_rule(rule) {
                tracing::warn!(
                    "Could not remove rule {rule} from the Antigravity configuration: {e}"
                );
            }
        }
        if stopped {
            self.remove_room_uploads(purged.uploads);
        }
        Ok(())
    }

    /// Delete the room's rows and stop its turns while holding the database connection, so no
    /// turn, message, or upload can start for the room in between. Work that was already running
    /// fails its later writes: the rows are gone, and their ids are never issued again.
    fn purge_room(&self, code: &str) -> Result<PurgedRoom> {
        // Uploads and `hub_attach` hold this lock from their room lookup to their insert.
        let _files = self.files.lock().expect("files");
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
        let uploads = crate::files::RoomUploads::of_room(&tx, room)?;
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
            self.stop_agent(member);
            self.prompt_waits.drop_member(member);
            exits.extend(self.turn_exits.lock().expect("turn exits").remove(&member));
        }
        drop(conn);

        for member in &members {
            self.wakers.lock().expect("wakers").remove(member);
            self.wake_now.lock().expect("wake now").remove(member);
            self.resumed_at.lock().expect("resumed at").remove(member);
            self.codex_rollouts
                .lock()
                .expect("codex rollouts")
                .remove(member);
            self.task_updated_in_turn
                .lock()
                .expect("task_updated_in_turn")
                .remove(member);
        }
        self.answered_in_turn
            .lock()
            .expect("answered_in_turn")
            .retain(|id| !requests.contains(id));
        self.canvas.lock().expect("canvas").remove(&room);
        self.canvas_files
            .lock()
            .expect("canvas files")
            .remove(&room);
        self.git_kicked.lock().expect("git kicked").remove(&room);
        Ok(PurgedRoom {
            exits,
            uploads,
            agy_rules,
        })
    }

    /// List open rooms, with pinned rooms first and each group ordered by recency.
    pub fn list_rooms(&self) -> Result<Vec<RoomInfo>> {
        let sql = RoomInfo::select_sql()
            + " WHERE r.status = 'open'
                ORDER BY r.pinned DESC,
                    MAX(COALESCE(r.last_opened_at, r.created_at),
                        COALESCE((SELECT created_at FROM messages
                                  WHERE room_id = r.id ORDER BY id DESC LIMIT 1), 0)) DESC,
                    r.id DESC";
        let conn = self.conn();
        let mut stmt = conn.prepare(&sql)?;
        let rooms = stmt
            .query_map(
                named_params! {":request_ttl": REQUEST_TTL_SECS},
                RoomInfo::from_row,
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rooms)
    }

    /// It's the user-only API, the agent doesn't have this tool.
    pub fn set_pinned(&self, code: &str, pinned: bool) -> Result<()> {
        let n = self.conn().execute(
            "UPDATE rooms SET pinned = ?2 WHERE code = ?1 AND status = 'open'",
            params![code, pinned],
        )?;
        if n == 0 {
            bail!("Room {code} is not open");
        }
        Ok(())
    }

    pub(crate) fn permission_mode_messages(
        members: &[MemberView],
        message: impl Fn(RoomPermissionMode, Provider) -> Option<&'static str>,
    ) -> Vec<(RoomPermissionMode, Vec<&'static str>)> {
        let providers = members
            .iter()
            .filter(|member| member.launched && member.status != "removed")
            .filter_map(|member| Provider::parse(&member.app).ok());
        RoomPermissionMode::STORED
            .into_iter()
            .map(|mode| {
                let mut reasons: Vec<_> = providers
                    .clone()
                    .filter_map(|provider| message(mode, provider))
                    .collect();
                reasons.sort_unstable();
                reasons.dedup();
                (mode, reasons)
            })
            .collect()
    }

    pub(crate) fn set_room_permission_mode(
        &self,
        code: &str,
        mode: RoomPermissionMode,
    ) -> Result<()> {
        if mode == RoomPermissionMode::FullAccess {
            bail!("Full access requires confirmation for a specific writer session");
        }
        let woken = {
            let mut conn = self.conn();
            let tx = conn.transaction()?;
            let woken = Self::change_room_permission_mode(&tx, code, mode)?;
            let room = room_id(&tx, code)?;
            let boundary: i64 = tx.query_row(
                "SELECT COALESCE(MAX(id), 0) FROM messages WHERE room_id = ?1",
                [room],
                |row| row.get(0),
            )?;
            if mode == RoomPermissionMode::Plan {
                let mut turns = self.active_turns.lock().expect("active_turns");
                let mut snapshots = Vec::new();
                for (&id, turn) in turns.iter_mut() {
                    if turn.room_id == Some(room) && turn.read_through.is_none() {
                        snapshots.push((turn, snapshot_task_context(&tx, id)?));
                    }
                }
                tx.commit()?;
                // Publish only after commit and preserve the first boundary across switches.
                for (turn, snapshot) in snapshots {
                    turn.read_through = Some(boundary);
                    turn.task_snapshot = Some(snapshot);
                }
            } else {
                tx.commit()?;
            }
            self.revoke_room_full_access(room);
            woken
        };
        self.wake(&woken);
        Ok(())
    }

    fn change_room_permission_mode(
        conn: &Connection,
        code: &str,
        mode: RoomPermissionMode,
    ) -> Result<Vec<i64>> {
        let id = room_id(conn, code)?;
        let previous: Option<RoomPermissionMode> = conn.query_row(
            "SELECT permission_mode FROM rooms WHERE id = ?1",
            [id],
            |row| row.get(0),
        )?;
        let mut stmt = conn.prepare(
            "SELECT DISTINCT app FROM members WHERE room_id = ?1 AND launched_by_hub = 1 AND status != 'removed'",
        )?;
        let apps = stmt
            .query_map([id], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for app in apps {
            if let Some(reason) = mode.unsupported_reason(Provider::parse(&app)?) {
                bail!("{reason}");
            }
        }
        let changed = conn.execute(
            "UPDATE rooms SET permission_mode = ?2,
                 plan_follow_up_required = CASE
                     WHEN ?2 = 'plan' THEN 0
                     WHEN permission_mode = 'plan' THEN 1
                     ELSE plan_follow_up_required
                 END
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
        if mode == RoomPermissionMode::Plan {
            return crate::tasks::resume_plan_chats(conn, id);
        }
        if previous == Some(RoomPermissionMode::Plan) {
            crate::tasks::defer_plan_work(conn, id)?;
        }
        Ok(Vec::new())
    }

    pub fn list_labels(&self) -> Result<Vec<LabelView>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, name, builtin, writes_code, instructions FROM labels ORDER BY builtin DESC, id ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(LabelView {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    builtin: r.get::<_, i64>(2)? != 0,
                    writes_code: r.get::<_, i64>(3)? != 0,
                    instructions: r.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    pub fn create_label(&self, name: &str) -> Result<LabelView> {
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed.chars().count() > 30 || trimmed.contains(['\n', '\r']) {
            bail!("Label names must be 1 to 30 characters long with no line breaks");
        }
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, name, builtin, writes_code, instructions FROM labels ORDER BY builtin DESC, id ASC",
        )?;
        let existing: Vec<LabelView> = stmt
            .query_map([], |r| {
                Ok(LabelView {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    builtin: r.get::<_, i64>(2)? != 0,
                    writes_code: r.get::<_, i64>(3)? != 0,
                    instructions: r.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        if let Some(found) = existing
            .into_iter()
            .find(|l| text::same_name(trimmed, &l.name))
        {
            return Ok(found);
        }
        conn.execute(
            "INSERT INTO labels(name, builtin, writes_code, instructions) VALUES (?1, 0, 0, '')",
            [trimmed],
        )?;
        let id = conn.last_insert_rowid();
        Ok(LabelView {
            id,
            name: trimmed.to_string(),
            builtin: false,
            writes_code: false,
            instructions: String::new(),
        })
    }

    pub fn room_defaults(&self) -> Result<RoomDefaults> {
        let conn = self.conn();
        let latest: Option<(i64, String, Option<i64>)> = conn
            .query_row(
                "SELECT id, name, master_member_id FROM rooms WHERE flow = 'labels' ORDER BY id DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((rid, name, master_member_id)) = latest {
            let mut label_stmt = conn.prepare(
                "SELECT ml.label_id FROM member_labels ml JOIN labels l ON l.id = ml.label_id
                 WHERE ml.member_id = ?1 ORDER BY l.builtin DESC, l.id ASC",
            )?;
            let mut providers = Vec::with_capacity(3);
            for (provider_name, app) in [
                ("claude", "claude_code"),
                ("antigravity", "antigravity"),
                ("codex", "codex"),
            ] {
                let member: Option<(i64, Option<String>, Option<String>)> = conn
                    .query_row(
                        "SELECT id, model, effort FROM members
                         WHERE room_id = ?1 AND app = ?2 AND status != 'removed' ORDER BY id LIMIT 1",
                        params![rid, app],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let item = match member {
                    Some((mid, model, effort)) => {
                        let label_ids: Vec<i64> = label_stmt
                            .query_map([mid], |r| r.get(0))?
                            .collect::<Result<_, _>>()?;
                        RoomDefaultProvider {
                            provider: provider_name.to_string(),
                            enabled: true,
                            master: master_member_id == Some(mid),
                            label_ids,
                            model,
                            effort,
                        }
                    }
                    None => RoomDefaultProvider {
                        provider: provider_name.to_string(),
                        enabled: false,
                        master: false,
                        label_ids: vec![],
                        model: None,
                        effort: None,
                    },
                };
                providers.push(item);
            }
            return Ok(RoomDefaults {
                from_room: Some(RoomDefaultSource { name }),
                providers,
            });
        }

        let label_ids_for = |names: &[&str]| -> Result<Vec<i64>> {
            let mut ids = Vec::new();
            for name in names {
                if let Some(id) = conn
                    .query_row("SELECT id FROM labels WHERE name = ?1", [name], |r| {
                        r.get(0)
                    })
                    .optional()?
                {
                    ids.push(id);
                }
            }
            Ok(ids)
        };
        Ok(RoomDefaults {
            from_room: None,
            providers: vec![
                RoomDefaultProvider {
                    provider: "claude".to_string(),
                    enabled: true,
                    master: true,
                    label_ids: label_ids_for(&["Planning", "Code"])?,
                    model: None,
                    effort: None,
                },
                RoomDefaultProvider {
                    provider: "antigravity".to_string(),
                    enabled: true,
                    master: false,
                    label_ids: label_ids_for(&["Design", "Design review"])?,
                    model: None,
                    effort: None,
                },
                RoomDefaultProvider {
                    provider: "codex".to_string(),
                    enabled: false,
                    master: false,
                    label_ids: label_ids_for(&["Code"])?,
                    model: None,
                    effort: None,
                },
            ],
        })
    }

    pub fn create_labels_room(
        &self,
        folder: &str,
        providers: &[NewRoomProvider],
    ) -> Result<RoomInfo> {
        let folder = folder.trim();
        if folder.is_empty() {
            bail!("Choose a project folder");
        }
        if providers.is_empty() || providers.len() > 3 {
            bail!("Select one to three providers");
        }
        struct ParsedProvider {
            provider: crate::agents::Provider,
            master: bool,
            label_ids: Vec<i64>,
            model: Option<String>,
            effort: Option<String>,
        }
        let mut parsed = Vec::with_capacity(providers.len());
        let mut master_count = 0usize;
        for item in providers {
            let provider = crate::agents::Provider::parse(&item.provider)?;
            if parsed
                .iter()
                .any(|p: &ParsedProvider| p.provider == provider)
            {
                bail!("Select each provider at most once per room");
            }
            if item.master {
                master_count += 1;
            }
            let (model, effort) = crate::agents::normalize_provider_opts(
                provider,
                item.model.as_deref(),
                item.effort.as_deref(),
            )?;
            let mut label_ids = Vec::with_capacity(item.label_ids.len());
            for &lid in &item.label_ids {
                if !label_ids.contains(&lid) {
                    label_ids.push(lid);
                }
            }
            parsed.push(ParsedProvider {
                provider,
                master: item.master,
                label_ids,
                model,
                effort,
            });
        }
        if master_count > 1 {
            bail!("Each room can have only one Master");
        }
        if master_count == 0 {
            parsed[0].master = true;
        }

        let code = {
            let conn = self.conn();
            let tx = conn.unchecked_transaction()?;
            let project_id = upsert_project(&tx, folder)?;
            let code = loop {
                let c = random_code(4);
                let taken: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM rooms WHERE code=?1)",
                    [&c],
                    |r| r.get(0),
                )?;
                if !taken {
                    break c;
                }
            };
            tx.execute(
                "INSERT INTO rooms(id, code, project_id, name, goal, mode, flow, permission_mode, last_opened_at)
                 VALUES (?1, ?2, ?3, 'New room', '', 'review', 'labels', 'auto', unixepoch())",
                params![next_id(&tx, "rooms")?, code, project_id],
            )?;
            let rid = tx.last_insert_rowid();

            let mut label_names: HashMap<i64, String> = HashMap::new();
            for item in &parsed {
                for &lid in &item.label_ids {
                    if let std::collections::hash_map::Entry::Vacant(e) = label_names.entry(lid) {
                        let name: String = tx
                            .query_row("SELECT name FROM labels WHERE id = ?1", [lid], |r| r.get(0))
                            .optional()?
                            .ok_or_else(|| anyhow!("Label #{lid} does not exist"))?;
                        e.insert(name);
                    }
                }
            }

            let mut master_member_id: Option<i64> = None;
            for item in &parsed {
                let app = item.provider.app();
                let label = provider_display(app);
                let key = format!("mk_{}", random_code(10));
                let session = crate::agents::initial_cli_session(item.provider);
                tx.execute(
                    "INSERT INTO members(id, room_id, app, label, model, effort, folder, session_key, role_id, launched_by_hub, wake_mode, status, last_seen_at, summary_seen_version, cli_session_id)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, 1, 'resume', 'waiting', unixepoch(), -1, ?9)",
                    params![next_id(&tx, "members")?, rid, app, label, item.model, item.effort, folder, key, session],
                )?;
                let mid = tx.last_insert_rowid();
                for &lid in &item.label_ids {
                    tx.execute(
                        "INSERT INTO member_labels(member_id, label_id) VALUES (?1, ?2)",
                        params![mid, lid],
                    )?;
                }
                if item.master {
                    master_member_id = Some(mid);
                }
                let names: Vec<&str> = item
                    .label_ids
                    .iter()
                    .filter_map(|id| label_names.get(id).map(String::as_str))
                    .collect();
                let mut parts = Vec::new();
                if !names.is_empty() {
                    parts.push(names.join(", "));
                }
                if item.master {
                    parts.push("Master".to_string());
                }
                let event = if parts.is_empty() {
                    format!("Strix launched {label}.")
                } else {
                    format!("Strix launched {label} ({}).", parts.join("; "))
                };
                insert_event(&tx, rid, &event)?;
            }
            tx.execute(
                "UPDATE rooms SET master_member_id = ?1 WHERE id = ?2",
                params![master_member_id, rid],
            )?;
            tx.commit()?;
            code
        };
        self.room_info(&code)
    }

    pub fn set_master(&self, code: &str, member_id: i64) -> Result<()> {
        let conn = self.conn();
        let (rid, flow): (i64, String) = conn
            .query_row("SELECT id, flow FROM rooms WHERE code = ?1", [code], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?
            .ok_or_else(|| anyhow!("Room {code} does not exist"))?;
        if flow != "labels" {
            bail!("Assign the Master role in this role-based room");
        }
        let m = member_by_id(&conn, member_id)?;
        if m.room_id != rid || m.status == "removed" {
            bail!("The member is not in this room");
        }
        if m.observer {
            bail!("An observer cannot become Master");
        }
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE rooms SET master_member_id = ?1 WHERE id = ?2",
            params![member_id, rid],
        )?;
        tx.execute(
            "UPDATE members SET summary_seen_version = -1 WHERE room_id = ?1 AND status != 'removed'",
            [rid],
        )?;
        insert_event(&tx, rid, &format!("{} became Master.", m.label))?;
        tx.commit()?;
        Ok(())
    }

    pub fn update_member_labels(
        &self,
        member_id: i64,
        label_ids: &[i64],
        model: Option<Option<&str>>,
        effort: Option<Option<&str>>,
    ) -> Result<()> {
        let conn = self.conn();
        let m = member_by_id(&conn, member_id)?;
        if m.status == "removed" {
            bail!("{} has left the room", m.label);
        }
        if m.flow != "labels" {
            bail!("This room uses roles and does not support labels");
        }
        let provider = crate::agents::Provider::parse(&m.app)?;
        let (cur_model, cur_effort): (Option<String>, Option<String>) = conn.query_row(
            "SELECT model, effort FROM members WHERE id = ?1",
            [member_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let (new_model, new_effort) = if model.is_some() || effort.is_some() {
            let req_model = match model {
                Some(inner) => inner,
                None => cur_model.as_deref(),
            };
            let req_effort = match effort {
                Some(inner) => inner,
                None => cur_effort.as_deref(),
            };
            let (norm_model, norm_effort) =
                crate::agents::normalize_provider_opts(provider, req_model, req_effort)?;
            (
                if model.is_some() {
                    norm_model
                } else {
                    cur_model
                },
                if effort.is_some() {
                    norm_effort
                } else {
                    cur_effort
                },
            )
        } else {
            (cur_model, cur_effort)
        };

        let mut unique_ids = Vec::with_capacity(label_ids.len());
        for &lid in label_ids {
            if !unique_ids.contains(&lid) {
                unique_ids.push(lid);
            }
        }
        let mut names = Vec::with_capacity(unique_ids.len());
        for &lid in &unique_ids {
            let name: String = conn
                .query_row("SELECT name FROM labels WHERE id = ?1", [lid], |r| r.get(0))
                .optional()?
                .ok_or_else(|| anyhow!("Label #{lid} does not exist"))?;
            names.push(name);
        }

        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM member_labels WHERE member_id = ?1",
            [member_id],
        )?;
        for &lid in &unique_ids {
            tx.execute(
                "INSERT INTO member_labels(member_id, label_id) VALUES (?1, ?2)",
                params![member_id, lid],
            )?;
        }
        if model.is_some() || effort.is_some() {
            tx.execute(
                "UPDATE members SET model = ?2, effort = ?3,
                    session_context_window = CASE WHEN model IS ?2 THEN session_context_window END
                 WHERE id = ?1",
                params![member_id, new_model, new_effort],
            )?;
        }
        tx.execute(
            "UPDATE members SET summary_seen_version = -1 WHERE room_id = ?1 AND status != 'removed'",
            [m.room_id],
        )?;
        let event = if names.is_empty() {
            format!("{}: no labels assigned", m.label)
        } else {
            format!("{}: {}", m.label, names.join(", "))
        };
        insert_event(&tx, m.room_id, &event)?;
        let woken = crate::tasks::on_member_labels_changed(&tx, m.room_id, member_id, &unique_ids)?;
        tx.commit()?;
        self.revoke_ineligible_full_access(&conn, m.room_id)?;
        drop(conn);
        self.wake(&woken);
        Ok(())
    }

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

    pub fn messages(&self, code: &str, after: i64) -> Result<Vec<MessageView>> {
        let conn = self.conn();
        let room_id = room_id(&conn, code)?;
        load_messages(&conn, room_id, after, i64::MAX, None, -1)
    }

    pub fn handoffs(&self, code: &str) -> Result<Vec<HandoffView>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT h.id, m.label, ro.name, h.brief, h.status FROM handoffs h JOIN rooms r ON r.id = h.room_id
             JOIN roles ro ON ro.id = h.to_role_id LEFT JOIN members m ON m.id = h.from_member_id
             WHERE r.code = ?1 ORDER BY h.id",
        )?;
        let rows = stmt
            .query_map([code], |r| {
                Ok(HandoffView {
                    id: r.get(0)?,
                    from: r.get(1)?,
                    to_role: r.get(2)?,
                    brief: r.get(3)?,
                    status: r.get(4)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    // ------------------------------------------------------------ the membership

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

    pub fn post_user(&self, code: &str, body: &str) -> Result<i64> {
        let (id, woken) = {
            let mut conn = self.conn();
            let tx = conn.transaction()?;
            let rid = room_id(&tx, code)?;
            let (id, mut woken) = post_inner(&tx, rid, None, "chat", body, None)?;
            woken.extend(crate::tasks::resume_plan_work(&tx, rid)?);
            tx.commit()?;
            (id, woken)
        };
        self.wake(&woken);
        Ok(id)
    }

    pub fn post_user_with_attachments(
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
            for &aid in &unique_ids {
                let valid: bool = tx
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM attachments WHERE id = ?1 AND room_id = ?2 AND member_id IS NULL AND message_id IS NULL)",
                        params![aid, rid],
                        |r| r.get(0),
                    )?;
                if !valid {
                    bail!("Attachment #{aid} is invalid or has already been sent");
                }
            }
            let (msg_id, mut woken) = post_inner(&tx, rid, None, "chat", body, None)?;
            for &aid in &unique_ids {
                tx.execute(
                    "UPDATE attachments SET message_id = ?1 WHERE id = ?2 AND room_id = ?3",
                    params![msg_id, aid, rid],
                )?;
            }
            woken.extend(crate::tasks::resume_plan_work(&tx, rid)?);
            tx.commit()?;
            (msg_id, woken)
        };
        self.wake(&woken);
        Ok(id)
    }

    pub fn post_agent(&self, key: &str, body: &str, reply_to: Option<i64>) -> Result<String> {
        let m = self.member(key)?;
        self.require_execution_mode(m.id)?;
        if m.observer {
            bail!("Observers cannot post to the room");
        }
        if m.role_name.is_none() {
            bail!("You have no role yet. The Hub will wake you when the user assigns one.");
        }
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
            tracing::warn!("Could not track the PR referenced in message #{id}: {e}");
        }
        Ok(if woken.is_empty() {
            format!("Posted #{id}. No agents were woken. Mention a role to wake it now.")
        } else {
            format!("Posted #{id}. Agents woken: {}.", woken.len())
        })
    }

    /// Take the unreadable messages immediately, with a change of context.
    pub fn read(&self, key: &str) -> Result<String> {
        let m = self.member(key)?;
        let conn = self.conn();
        let inbox_through = self.read_through(m.id);
        let tx = conn.unchecked_transaction()?;
        let briefing = briefing(
            self,
            &tx,
            &m,
            inbox_through,
            self.task_snapshot(m.id).as_deref(),
        )?;
        briefing.acknowledge(&tx, m.id, None)?;
        tx.commit()?;
        Ok(briefing.text)
    }

    fn task_snapshot(&self, member_id: i64) -> Option<Arc<str>> {
        self.active_turns
            .lock()
            .expect("active_turns")
            .get(&member_id)?
            .task_snapshot
            .clone()
    }

    fn read_through(&self, member_id: i64) -> Option<i64> {
        self.active_turns
            .lock()
            .expect("active_turns")
            .get(&member_id)
            .and_then(|turn| turn.read_through)
    }

    #[cfg(any(windows, test))]
    pub(crate) fn preview_isolated_briefing(&self, key: &str) -> Result<RoomBriefing> {
        let conn = self.conn();
        let m = find_member(&conn, key)?.ok_or_else(|| anyhow!("Invalid member_key"))?;
        let through = self.isolated_read_boundary(m.id);
        let preview = briefing(
            self,
            &conn,
            &m,
            through,
            self.task_snapshot(m.id).as_deref(),
        )?;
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
        self.active_turns
            .lock()
            .expect("active_turns")
            .get(&member_id)
            .map(|turn| turn.inbox_mark.min(turn.read_through.unwrap_or(i64::MAX)))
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
        briefing.acknowledge(&tx, member_id, Some(session))?;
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

    pub fn handoff(&self, key: &str, to_role: &str, brief: &str) -> Result<String> {
        let m = self.member(key)?;
        self.require_execution_mode(m.id)?;
        if m.flow == "labels" {
            bail!("Mention @Claude, @Antigravity, or @Codex in this label-based room");
        }
        let woken;
        let reply = {
            let conn = self.conn();
            let to_role_id: i64 = conn
                .query_row(
                    "SELECT id FROM roles WHERE lower(name)=lower(?1)",
                    [to_role],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| anyhow!("Role {to_role} does not exist"))?;
            let body = format!("Proposed handoff to @{to_role}: {brief}");
            let (msg_id, _) = post_inner_silent(&conn, m.room_id, Some(&m), "handoff", &body)?;
            conn.execute(
                "INSERT INTO handoffs(room_id, message_id, from_member_id, to_role_id, brief) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![m.room_id, msg_id, m.id, to_role_id, brief],
            )?;
            let hid = conn.last_insert_rowid();
            let mode: String =
                conn.query_row("SELECT mode FROM rooms WHERE id=?1", [m.room_id], |r| {
                    r.get(0)
                })?;
            if mode == "auto" {
                woken = approve_handoff(&conn, hid)?;
                format!("Assigned work to {to_role} (Auto mode).")
            } else {
                woken = vec![];
                format!("Proposal #{hid} is awaiting user approval.")
            }
        };
        self.wake(&woken);
        Ok(reply)
    }

    pub fn decide_handoff(&self, id: i64, approve: bool) -> Result<()> {
        let woken = {
            let conn = self.conn();
            let status: String = conn
                .query_row("SELECT status FROM handoffs WHERE id=?1", [id], |r| {
                    r.get(0)
                })
                .optional()?
                .ok_or_else(|| anyhow!("Proposal #{id} does not exist"))?;
            if status != "proposed" {
                bail!("Proposal #{id} has already been decided");
            }
            if approve {
                approve_handoff(&conn, id)?
            } else {
                conn.execute(
                    "UPDATE handoffs SET status='declined', decided_at=unixepoch() WHERE id=?1",
                    [id],
                )?;
                vec![]
            }
        };
        self.wake(&woken);
        Ok(())
    }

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

    /// `hub_history`: Re-read the room messages, no change in the score, the inbox or whoever woke up.
    /// If `message_id` is the original text of the messages; if `after_id` is the listing of a messages page.
    pub fn history(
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
        let through = through.min(self.read_through(m.id).unwrap_or(i64::MAX));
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

    pub fn search(&self, key: &str, query: &str, limit: usize) -> Result<String> {
        let m = self.member(key)?;
        let q = text::fts_query(query);
        if q.is_empty() {
            bail!("Query is empty");
        }
        let limit = limit.clamp(1, 20) as i64;
        let conn = self.conn();
        let through = self.read_through(m.id).unwrap_or(i64::MAX);
        let mut hits: Vec<(i64, String, String, String)> = vec![];
        let mut stmt = conn.prepare(
            "SELECT m.id, COALESCE(m.role_name, CASE WHEN m.member_id IS NULL THEN 'You' ELSE 'agent' END), snippet(messages_fts, 0, '[', ']', '…', 16), m.body
             FROM messages_fts JOIN messages m ON m.id = messages_fts.rowid
             WHERE messages_fts MATCH ?1 AND m.room_id = ?2 AND m.id <= ?3
             ORDER BY rank LIMIT ?4",
        )?;
        let rows = stmt.query_map(params![q, m.room_id, through, limit], |r| {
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
            "SELECT message_id, path FROM attachments WHERE room_id = ?1 AND message_id <= ?2
             ORDER BY message_id DESC, id",
        )?;
        let rows = stmt.query_map([m.room_id, through], |r| {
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
                "SELECT id, COALESCE(role_name, CASE WHEN member_id IS NULL THEN 'You' ELSE 'agent' END), substr(body, 1, 80), body
                 FROM messages WHERE id = ?1",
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
}

// ------------------------------------------------------------------ helpers

pub(crate) fn random_code(n: usize) -> String {
    const CHARS: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut rng = rand::rng();
    (0..n)
        .map(|_| CHARS[rng.random_range(0..CHARS.len())] as char)
        .collect()
}

pub(crate) fn app_display(app: &str) -> &str {
    match app {
        "codex" => "Codex",
        "claude_code" => "Claude Code",
        "gemini_cli" => "Gemini",
        "antigravity" => "Antigravity",
        other => other,
    }
}

pub(crate) fn provider_display(app: &str) -> &str {
    match app {
        "codex" => "Codex",
        "claude_code" => "Claude",
        "antigravity" | "gemini_cli" => "Antigravity",
        other => other,
    }
}

fn upsert_project(conn: &Connection, folder: &str) -> Result<i64> {
    if let Some(id) = conn
        .query_row("SELECT id FROM projects WHERE folder=?1", [folder], |r| {
            r.get(0)
        })
        .optional()?
    {
        return Ok(id);
    }
    let name = folder
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(folder);
    conn.execute(
        "INSERT INTO projects(name, folder) VALUES (?1, ?2)",
        params![name, folder],
    )?;
    Ok(conn.last_insert_rowid())
}

/// The id for a new row of `table`, above every id that a deleted room has used. SQLite alone
/// would issue the highest deleted id again. Call and insert under one connection lock.
pub(crate) fn next_id(conn: &Connection, table: &str) -> Result<i64> {
    Ok(conn.query_row(
        &format!(
            "SELECT max(coalesce((SELECT max(id) FROM {table}), 0),
                        coalesce((SELECT CAST(value AS INTEGER) FROM settings WHERE key = ?1), 0)) + 1"
        ),
        [format!("id_floor:{table}")],
        |r| r.get(0),
    )?)
}

pub(crate) fn room_id(conn: &Connection, code: &str) -> Result<i64> {
    conn.query_row("SELECT id FROM rooms WHERE code=?1", [code], |r| r.get(0))
        .optional()?
        .ok_or_else(|| anyhow!("Room {code} does not exist"))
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

pub(crate) fn insert_event(conn: &Connection, room_id: i64, body: &str) -> Result<i64> {
    conn.execute(
        "INSERT INTO messages(room_id, kind, body) VALUES (?1, 'event', ?2)",
        params![room_id, body],
    )?;
    Ok(conn.last_insert_rowid())
}

pub(crate) fn check_turn_limit(conn: &Connection, m: &Member) -> Result<()> {
    let (limit, used): (i64, i64) = conn.query_row(
        "SELECT r.turn_limit_per_hour, (SELECT count(*) FROM messages WHERE member_id=?1 AND created_at > unixepoch() - 3600)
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

/// Report and route, return the messages IDs and the list of members who need to wake up.
///
/// - The user's message is anonymous: wake up the Master; the room without the Master is awake.
///   Every member has a role.
/// - There's `@vai`: just wake up the guy who's holding the role.
/// - Agent's messages: Only wake up the person named or the author of the messages.
/// - Others still have an inbox (wake = 0) and read the messages on the next turn.
///
/// Strix's final answer has its own rules: see [`Hub::post_turn_reply`].
pub(crate) fn post_inner(
    conn: &Connection,
    room_id: i64,
    sender: Option<&Member>,
    kind: &str,
    body: &str,
    reply_to: Option<i64>,
) -> Result<(i64, Vec<i64>)> {
    let (flow, room_name): (String, String) = conn.query_row(
        "SELECT flow, name FROM rooms WHERE id = ?1",
        [room_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if sender.is_none() && kind == "chat" && flow == "labels" && room_name == "New room" {
        let title = text::title_from_goal(body);
        if !title.is_empty() {
            conn.execute(
                "UPDATE rooms SET name = ?1 WHERE id = ?2
                 AND NOT EXISTS (SELECT 1 FROM settings WHERE key = 'manual_title:' || ?2)",
                params![title, room_id],
            )?;
        }
    }
    let mentions = text::mentions(body);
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
    let msg_id = insert_message(conn, room_id, sender, kind, body, reply_to, &flow, None)?;
    let members = room_members(conn, room_id)?;
    let has_master = members.iter().any(|m| m.master && !m.observer);
    let fallback_to_master = sender.is_none()
        && (mentions.is_empty()
            || (flow == "labels"
                && !members
                    .iter()
                    .any(|rm| !rm.observer && rm.role.is_some() && mentioned(&mentions, rm))));
    let woken = deliver(
        conn,
        room_id,
        sender.map(|m| m.id),
        msg_id,
        |rm| match sender {
            None if fallback_to_master => !has_master || rm.master,
            None => mentioned(&mentions, rm),
            Some(_) => mentioned(&mentions, rm) || reply_author == Some(rm.id),
        },
    )?;
    conn.execute(
        "UPDATE rooms SET last_opened_at = unixepoch() WHERE id=?1 AND ?2",
        params![room_id, sender.is_none()],
    )?;
    Ok((msg_id, woken))
}

pub(crate) fn mentioned(mentions: &[String], rm: &RoomMember) -> bool {
    rm.role
        .as_deref()
        .is_some_and(|r| mentions.iter().any(|m| text::same_name(m, r)))
}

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
    kind: String,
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
        .any(|w| w.sender_id.is_none() && w.kind == "chat");
    let is_plan_report_only = !wake_rows.is_empty()
        && wake_rows.iter().all(|w| {
            w.sender_id.is_none()
                && w.kind == "event"
                && (w.body.starts_with(crate::tasks::PLAN_REPORT_PREFIX)
                    || w.body.starts_with(crate::tasks::LEGACY_PLAN_REPORT_PREFIX))
        });
    let inherited_task_id = wake_rows.last().and_then(|w| w.task_id);
    let mut ask_asker_member_id = None;
    let mut asker_stmt = conn.prepare(
        "SELECT EXISTS(
            SELECT 1 FROM tasks WHERE id = ?1 AND member_id = ?2 AND status = 'running' AND waiting_on = 'provider'
         )",
    )?;
    for w in wake_rows.iter().rev() {
        if let (Some(sender), Some(tid)) = (w.sender_id, w.task_id)
            && sender != member_id
            && asker_stmt.query_row(params![tid, sender], |r| r.get::<_, bool>(0))?
        {
            ask_asker_member_id = Some(sender);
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
        "SELECT COALESCE(max(id), 0) FROM messages WHERE member_id = ?1 AND kind = 'chat' AND id < ?2",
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
        if m.flow != "labels" {
            return Ok(TurnRouting {
                task_id: None,
                active_task: None,
                inherited_task_id: None,
                ask_asker_member_id: None,
                plans_to_link: Vec::new(),
            });
        }
        let ctx = match start {
            Some(s) => TurnContext {
                plan_mark: Some(s.plan_mark),
                woken_by_user: s.woken_by_user,
                is_plan_report_only: s.is_plan_report_only,
                inherited_task_id: s.inherited_task_id,
                ask_asker_member_id: s.ask_asker_member_id,
            },
            None => {
                let active = self
                    .active_turns
                    .lock()
                    .expect("active_turns")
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
                           AND created_at >= COALESCE((SELECT max(created_at) FROM messages WHERE room_id = ?1 AND member_id = ?2 AND kind = 'chat'), 0)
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
            let mentions_other_provider = members.iter().any(|rm| {
                rm.id != m.id && !rm.observer && rm.role.is_some() && mentioned(&mentions, rm)
            });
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
        "chat",
        body,
        reply_to,
        &m.flow,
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

#[allow(clippy::too_many_arguments)] // One parameter per `messages` column.
pub(crate) fn insert_message(
    conn: &Connection,
    room_id: i64,
    sender: Option<&Member>,
    kind: &str,
    body: &str,
    reply_to: Option<i64>,
    flow: &str,
    task_id: Option<i64>,
) -> Result<i64> {
    let to_role_id: Option<i64> = if flow == "roles" {
        match text::mentions(body).first() {
            Some(first) => conn
                .query_row(
                    "SELECT id FROM roles WHERE lower(replace(name,' ',''))=lower(?1)",
                    [first],
                    |r| r.get(0),
                )
                .optional()?,
            None => None,
        }
    } else {
        None
    };
    conn.execute(
        "INSERT INTO messages(room_id, member_id, kind, role_name, to_role_id, reply_to_id, body, tokens, task_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            room_id,
            sender.map(|m| m.id),
            kind,
            sender.and_then(|m| m.role_name.clone()),
            to_role_id,
            reply_to,
            body,
            text::estimate_tokens(body) as i64,
            task_id,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Insert the message into each room member's inbox except the sender's. `wake` decides who is
/// The one who is watching and the one who has no role is never.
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
        let wake = !rm.observer && rm.role.is_some() && wake(&rm);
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

/// Report without waking anyone.
fn post_inner_silent(
    conn: &Connection,
    room_id: i64,
    sender: Option<&Member>,
    kind: &str,
    body: &str,
) -> Result<(i64, ())> {
    conn.execute(
        "INSERT INTO messages(room_id, member_id, kind, role_name, body, tokens) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![room_id, sender.map(|m| m.id), kind, sender.and_then(|m| m.role_name.clone()), body, text::estimate_tokens(body) as i64],
    )?;
    let id = conn.last_insert_rowid();
    for rm in room_members(conn, room_id)? {
        if Some(rm.id) != sender.map(|m| m.id) {
            conn.execute(
                "INSERT INTO inbox(member_id, message_id, wake) VALUES (?1, ?2, 0)",
                params![rm.id, id],
            )?;
        }
    }
    Ok((id, ()))
}

fn approve_handoff(conn: &Connection, id: i64) -> Result<Vec<i64>> {
    let (room_id, role, brief): (i64, String, String) = conn.query_row(
        "SELECT h.room_id, ro.name, h.brief FROM handoffs h JOIN roles ro ON ro.id = h.to_role_id WHERE h.id=?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    conn.execute(
        "UPDATE handoffs SET status='approved', decided_at=unixepoch() WHERE id=?1",
        [id],
    )?;
    let tag = role.replace(' ', "");
    let (_, woken) = post_inner(
        conn,
        room_id,
        None,
        "event",
        &format!("{HANDOFF_EVENT_PREFIX}{tag}: {brief}"),
        None,
    )?;
    Ok(woken)
}

/// messages of the room has `after < id <= through`, increasing gradually; `limit` sound is unlimited.
fn load_messages(
    conn: &Connection,
    room_id: i64,
    after: i64,
    through: i64,
    exclude_member: Option<i64>,
    limit: i64,
) -> Result<Vec<MessageView>> {
    let mut stmt = conn.prepare(
        "SELECT m.id, m.kind, COALESCE(mb.label, CASE WHEN m.kind = 'event' THEN 'Hub' ELSE 'You' END), m.role_name, m.body, m.reply_to_id, m.created_at, m.task_id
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
                    role: r.get(3)?,
                    body: r.get(4)?,
                    reply_to: r.get(5)?,
                    created_at: r.get(6)?,
                    attachments: vec![],
                    task_id: r.get(7)?,
                })
            },
        )?
        .collect::<Result<_, _>>()?;
    if let (Some(first), Some(last)) = (rows.first().map(|m| m.id), rows.last().map(|m| m.id)) {
        let mut att_stmt = conn.prepare(
            "SELECT a.id, a.message_id, m.label, a.path, a.name, a.mime, a.bytes, a.note, a.created_at, a.sha256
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
    }
    Ok(rows)
}

/// Member's work directory and the room's project directory, if you know both.
fn work_folders(conn: &Connection, member_id: i64) -> Result<Option<(PathBuf, PathBuf)>> {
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
fn local_path(folders: &Option<(PathBuf, PathBuf)>, rel: &str) -> String {
    if let Some((mine, project)) = folders {
        let full = project.join(rel);
        if !mine.join(rel).exists() && full.is_file() {
            return full.to_string_lossy().replace('\\', "/");
        }
    }
    rel.to_string()
}

/// Change the attached messages tracking to the reader (see [`local_path`]).
fn localize_attachments(msgs: &mut [MessageView], folders: &Option<(PathBuf, PathBuf)>) {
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
    // `estimate_tokens` counts three characters a token.
    let keep = (max_tokens * 3).saturating_sub(hint.chars().count());
    s.chars().take(keep).collect::<String>() + &hint
}

/// `note` is simply a shortened version of `reply` (see how `tasks` self-filled notes from the final answer).
fn is_cut_of(note: &str, reply: &str) -> bool {
    let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let note = flat(note);
    flat(reply).starts_with(note.trim_end_matches('…').trim_end())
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

/// Pack the context for the member and mark it as read.
///
/// Members need sufficient packages (just in, just in or just changing roles) to receive room information and
/// The rendered room context and the message boundary it covers.
pub(crate) struct RoomBriefing {
    pub(crate) text: String,
    through: Option<i64>,
}

impl RoomBriefing {
    fn acknowledge(&self, conn: &Connection, member_id: i64, session: Option<&str>) -> Result<()> {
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
        if let Some(through) = self.through {
            settle_inbox_through(conn, member_id, through)?;
        }
        Ok(())
    }
}

// Task notes can change without a message. Freeze the rendered section alongside
// the transcript boundary, including an empty section when no task is assigned.
fn snapshot_task_context(conn: &Connection, member_id: i64) -> Result<Arc<str>> {
    let member = member_by_id(conn, member_id)?;
    let mut text = String::new();
    if member.flow == "labels" {
        let folders = work_folders(conn, member_id)?;
        append_task_context(conn, &member, &folders, &HashSet::new(), &mut text)?;
    }
    Ok(text.into())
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

#[allow(clippy::type_complexity)]
fn briefing(
    hub: &Hub,
    conn: &Connection,
    m: &Member,
    inbox_through: Option<i64>,
    task_snapshot: Option<&str>,
) -> Result<RoomBriefing> {
    let full = m.needs_full;
    let (code, name, goal, mode, writer, is_writer): (
        String,
        String,
        String,
        String,
        Option<String>,
        bool,
    ) = conn.query_row(
        "SELECT r.code, r.name, r.goal, r.mode,
                CASE WHEN r.writer_member_id = ?2 THEN NULL ELSE w.label END,
                r.writer_member_id IS ?2
         FROM rooms r LEFT JOIN members w ON w.id = r.writer_member_id WHERE r.id=?1",
        params![m.room_id, m.id],
        |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        },
    )?;
    let mut out = String::new();

    if full {
        if m.flow == "labels" {
            struct FullLabel {
                name: String,
                writes_code: bool,
                instructions: String,
            }
            out.push_str(&format!("ROOM {code} \"{name}\"\n"));
            if !goal.is_empty() {
                out.push_str(&format!("Goal: {goal}\n"));
            }
            let labels: Vec<FullLabel> = conn
                .prepare(
                    "SELECT l.name, l.writes_code, l.instructions
                     FROM member_labels ml JOIN labels l ON l.id = ml.label_id
                     WHERE ml.member_id = ?1 ORDER BY l.builtin DESC, l.id ASC",
                )?
                .query_map([m.id], |r| {
                    Ok(FullLabel {
                        name: r.get(0)?,
                        writes_code: r.get::<_, i64>(1)? != 0,
                        instructions: r.get(2)?,
                    })
                })?
                .collect::<Result<_, _>>()?;
            let has_code =
                labels.iter().any(|l| l.writes_code) || hub.active_task_writer(conn, m.id)?;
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
                out.push_str("Code write access: disabled. Write only inside .strix/ and notify the Master if project files need changes.\n");
            }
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
            if labels.is_empty() {
                out.push_str("\nYou have no labels yet. Wait for the user to assign a label or ask them to do so.\n");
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
        } else {
            out.push_str(&format!(
                "ROOM {code} \"{name}\", {} mode\n",
                if mode == "auto" { "Auto" } else { "Review" }
            ));
            if !goal.is_empty() {
                out.push_str(&format!("Goal: {goal}\n"));
            }
            out.push_str(&format!(
                "You: {} ({}), member_key = {}\n",
                m.role_name.as_deref().unwrap_or("no role assigned"),
                m.label,
                m.key
            ));
            match writer.as_deref() {
                _ if is_writer => out.push_str("Designated writer: you\n"),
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
                out.push_str(
                    "\nYou have no role yet. The Hub will wake you when the user assigns one.\n",
                );
            }
        }
    }

    // new messages after the first reading; keep in the budget, the latest first. If there is no reading
    // mark (just entering or opening a new session) the session does not remember anything, so bring your own messages.
    let budget = if m.read_upto.is_none() {
        CONTEXT_BUDGET_TOKENS
    } else {
        RESUMED_CONTEXT_BUDGET_TOKENS
    };
    let after = m.read_upto.unwrap_or(0);
    let mut msgs = load_messages(
        conn,
        m.room_id,
        after,
        inbox_through.unwrap_or(i64::MAX),
        m.read_upto.map(|_| m.id),
        -1,
    )?;
    let own: HashSet<i64> = match m.read_upto {
        Some(_) => HashSet::new(),
        None => conn
            .prepare("SELECT id FROM messages WHERE room_id = ?1 AND member_id = ?2")?
            .query_map(params![m.room_id, m.id], |r| r.get(0))?
            .collect::<Result<_, _>>()?,
    };
    // Just keep the identification notice for this agent, even if the
    // previous turn locked the inbox but the agent hasn't called hub_read.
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
    let folders = work_folders(conn, m.id)?;
    localize_attachments(&mut msgs, &folders);
    let mut lines: Vec<String> = vec![];
    let mut used = 0usize;
    let mut own_used = 0usize;
    let mut dropped: Vec<i64> = vec![];
    // Enough information in this package: the dependent section below does not repeat the content.
    let mut shown_whole: HashSet<i64> = HashSet::new();
    for msg in msgs.iter().rev() {
        let mine = own.contains(&msg.id);
        let whole = text::format_message(msg);
        let line = if mine {
            clip_message(&whole, OWN_MESSAGE_TOKENS, msg.id)
        } else {
            whole.clone()
        };
        let t = text::estimate_tokens(&line);
        if used + t > budget || (mine && own_used + t > OWN_BUDGET_TOKENS) {
            dropped.push(msg.id);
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
    } else if !full && dropped.is_empty() {
        out.push_str("No new messages.\n");
    }
    // `dropped` ranks from new to old.
    if let (Some(&max), Some(&min)) = (dropped.first(), dropped.last()) {
        out.push_str(&format!(
            "({} messages omitted to fit the context budget, from #{min} to #{max}. Use hub_history after_id={} through_id={max} to list them or hub_history message_id=N to read one in full.)\n",
            dropped.len(),
            min - 1
        ));
    }

    if let Some(snapshot) = task_snapshot {
        out.push_str(snapshot);
    } else {
        append_task_context(conn, m, &folders, &shown_whole, &mut out)?;
    }

    let through = conn.query_row(
        "SELECT max(id) FROM messages WHERE room_id = ?1 AND id <= ?2",
        params![m.room_id, inbox_through.unwrap_or(i64::MAX)],
        |r| r.get(0),
    )?;
    Ok(RoomBriefing {
        text: out.trim_end().to_string(),
        through,
    })
}

// ---------------------------------------------------- the last answer of the turn

/// The start of an open turn for Agent Strix.
#[derive(Debug, Clone, Default)]
pub(crate) struct TurnStart {
    pub(crate) prior_waiting_on: Option<String>,
    pub(crate) claude_denied: bool,
    pub(crate) permission_mode: Option<RoomPermissionMode>,
    /// The latest messages in the agent's inbox: after the turn, this landmark is considered to be delivered.
    pub(crate) inbox_mark: i64,
    /// Hub's latest messages ID: the messages agent sent himself in the turn after this landmark.
    message_mark: i64,
    room_id: Option<i64>,
    read_through: Option<i64>,
    task_snapshot: Option<Arc<str>>,
    /// The wake-up call is waiting, which is why it's opening.
    wakes: Vec<i64>,
    pub(crate) plan_mark: i64,
    pub(crate) woken_by_user: bool,
    pub(crate) is_plan_report_only: bool,
    /// Open task seen at turn start; only `exec_task_id` drives state and write access.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) task_id: Option<i64>,
    pub(crate) exec_task_id: Option<i64>,
    pub(crate) inherited_task_id: Option<i64>,
    pub(crate) ask_asker_member_id: Option<i64>,
}

impl TurnStart {
    pub(crate) fn has_wakes(&self) -> bool {
        !self.wakes.is_empty()
    }
}

impl Hub {
    #[cfg(test)]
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
        let inbox_mark = conn.query_row(
            "SELECT COALESCE(max(message_id), 0) FROM inbox WHERE member_id = ?1",
            [member_id],
            |r| r.get(0),
        )?;
        let message_mark =
            conn.query_row("SELECT COALESCE(max(id), 0) FROM messages", [], |r| {
                r.get(0)
            })?;
        if permission_mode == Some(RoomPermissionMode::Plan) {
            defer_plan_assignments(conn, member_id)?;
        }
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
        let (woken_by_user, is_plan_report_only, inherited_task_id, ask_asker_member_id) =
            summarize_wakes(conn, member_id, &wake_rows)?;
        let task_id = if is_plan_report_only || permission_mode == Some(RoomPermissionMode::Plan) {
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
        let task_snapshot = (permission_mode == Some(RoomPermissionMode::Plan))
            .then(|| snapshot_task_context(conn, member_id))
            .transpose()?;
        tx.commit()?;
        Ok(TurnStart {
            prior_waiting_on: None,
            task_snapshot,
            claude_denied: false,
            permission_mode,
            inbox_mark,
            message_mark,
            room_id,
            read_through: (permission_mode == Some(RoomPermissionMode::Plan))
                .then_some(message_mark),
            wakes,
            plan_mark,
            woken_by_user,
            is_plan_report_only,
            task_id,
            exec_task_id,
            inherited_task_id,
            ask_asker_member_id,
        })
    }

    pub(crate) fn active_permission_mode(&self, member_id: i64) -> Option<RoomPermissionMode> {
        self.active_turns
            .lock()
            .expect("active_turns")
            .get(&member_id)
            .and_then(|turn| turn.permission_mode)
    }

    pub(crate) fn require_execution_mode(&self, member_id: i64) -> Result<()> {
        if self.active_permission_mode(member_id) == Some(RoomPermissionMode::Plan) {
            bail!("This turn is in Plan mode. Present the proposal in your final reply.");
        }
        Ok(())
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
        let (id, woken, room_id, body) = {
            let conn = self.conn();
            let m = member_by_id(&conn, member_id)?;
            if m.status == "removed" || m.observer || m.role_name.is_none() {
                return Ok(None);
            }
            let posted: Vec<(i64, String)> = conn
                .prepare(
                    "SELECT msg.id, msg.body FROM messages msg
                     WHERE msg.member_id = ?1 AND msg.kind = 'chat' AND msg.id > ?2
                       AND NOT (substr(msg.body, 1, 5) = 'FILE '
                                AND EXISTS (SELECT 1 FROM attachments a WHERE a.message_id = msg.id))
                     ORDER BY msg.id DESC",
                )?
                .query_map(params![m.id, start.message_mark], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?
                .collect::<Result<_, _>>()?;
            if let Some((id, _)) = posted.into_iter().find(|(_, body)| body.trim() == reply) {
                return Ok(Some(id));
            }
            let body = cap_reply(reply);
            if start.permission_mode == Some(RoomPermissionMode::Plan) {
                let tx = conn.unchecked_transaction()?;
                let (id, ()) = post_inner_silent(&tx, m.room_id, Some(&m), "chat", &body)?;
                tx.commit()?;
                return Ok(Some(id));
            }
            // Use one transaction for the message, the plan link, inbox entries, and the notice for blocked recipients.
            let tx = conn.unchecked_transaction()?;
            let members = room_members(&tx, m.room_id)?;
            let routing = self.resolve_turn_routing(&tx, &m, &body, Some(start), &members)?;
            let is_task_turn = m.flow == "labels"
                && (routing.task_id.is_some()
                    || routing.active_task.is_some()
                    || routing.inherited_task_id.is_some());
            let wake_master = !m.is_master && !is_task_turn && woken_by_agent(&tx, m.id, start)?;
            let muted = check_turn_limit(&tx, &m).is_err();
            let mentions = text::mentions(&body);
            let calls = |rm: &RoomMember| {
                mentioned(&mentions, rm)
                    || (wake_master && rm.master)
                    || routing.ask_asker_member_id == Some(rm.id)
            };
            let (id, woken) =
                write_routed_message(&tx, &m, &body, None, &routing, |rm| !muted && calls(rm))?;
            if muted {
                note_muted_calls(&tx, &m, calls)?;
            }
            tx.commit()?;
            (id, woken, m.room_id, body)
        };
        self.wake(&woken);
        if let Err(e) = self.link_prs_from_text(room_id, &body, "agent") {
            tracing::warn!("Could not track the PR referenced in message #{id}: {e}");
        }
        Ok(Some(id))
    }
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
        .filter(|rm| rm.id != sender.id && !rm.observer && calls(rm))
        .filter_map(|rm| rm.role.map(|r| format!("@{r}")))
        .collect();
    if !names.is_empty() {
        insert_event(
            conn,
            sender.room_id,
            &format!(
                "{} reached the hourly room message limit. The reply is visible, but {} could not be woken. Mention the role to continue.",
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
fn woken_by_agent(conn: &Connection, member_id: i64, start: &TurnStart) -> Result<bool> {
    let mut ids = start.wakes.clone();
    let mid_turn: Vec<i64> = conn
        .prepare(
            "SELECT message_id FROM inbox WHERE member_id = ?1 AND wake = 1 AND message_id > ?2 AND delivered_at IS NOT NULL",
        )?
        .query_map(params![member_id, start.inbox_mark], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    ids.extend(mid_turn);
    // 1: agent or call assignment; 0: user call; NULL: other line of Hub.
    const CALLER: &str = "CASE WHEN msg.member_id IS NOT NULL OR (msg.kind = 'event' AND
                                 (instr(msg.body, ?2) = 1 OR instr(msg.body, ?3) = 1)) THEN 1
                               WHEN msg.kind = 'chat' THEN 0 END";
    let mut stmt = conn.prepare(&format!(
        "SELECT {CALLER} FROM messages msg WHERE msg.id = ?1"
    ))?;
    let mut by_user = false;
    for id in ids {
        let caller: Option<Option<bool>> = stmt
            .query_row(
                params![id, HANDOFF_EVENT_PREFIX, LEGACY_HANDOFF_EVENT_PREFIX],
                |r| r.get(0),
            )
            .optional()?;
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
                 WHERE i.member_id = ?1 AND i.wake = 1 AND i.message_id <= ?4 AND ({CALLER}) IS NOT NULL
                 ORDER BY i.message_id DESC LIMIT 1"
            ),
            params![member_id, HANDOFF_EVENT_PREFIX, LEGACY_HANDOFF_EVENT_PREFIX, start.inbox_mark],
            |r| r.get(0),
        )
        .optional()?;
    Ok(earlier == Some(true))
}

/// Cut off the answer too [`MAX_REPLY_TOKENS`].
fn cap_reply(reply: &str) -> String {
    const NOTE: &str = "\n\n(Strix truncated this reply because it exceeded the length limit.)";
    if text::estimate_tokens(reply) <= MAX_REPLY_TOKENS {
        return reply.to_string();
    }
    // `estimate_tokens` counts three characters a token.
    let keep = MAX_REPLY_TOKENS * 3 - NOTE.chars().count();
    let mut out: String = reply.chars().take(keep).collect();
    out.push_str(NOTE);
    out
}

// I'm not going to tell you what I'm doing.

impl Hub {
    /// Clean up old data according to the storage decision: request permission after 90 days, the inbox has been delivered
    /// After 14 days. No contact with the exchange content.`messages`).
    /// The return (license number, inbox line number) has been deleted.
    pub fn sweep_old_data(&self) -> Result<(usize, usize)> {
        let conn = self.conn();
        let requests = conn.execute(
            "DELETE FROM permission_requests WHERE created_at < unixepoch() - ?1",
            [PERMISSION_REQUEST_RETENTION_SECS],
        )?;
        let inbox = conn.execute(
            "DELETE FROM inbox WHERE delivered_at IS NOT NULL AND delivered_at < unixepoch() - ?1",
            [DELIVERED_INBOX_RETENTION_SECS],
        )?;
        Ok((requests, inbox))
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

    pub fn event(&self, room_id: i64, text: &str) -> Result<()> {
        insert_event(&self.conn(), room_id, text)?;
        Ok(())
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    fn hub() -> Hub {
        Hub::new(db::open_in_memory().unwrap(), "http://127.0.0.1:7777")
    }

    fn join(h: &Hub, code: &str, app: &str) -> String {
        h.add_test_member(code, app, None).unwrap().1
    }

    fn id_of(h: &Hub, key: &str) -> i64 {
        h.member(key).unwrap().id
    }

    /// Go into the room and take the role; come back.member_key, id).
    fn seat(h: &Hub, code: &str, role: &str) -> (String, i64) {
        let key = join(h, code, "claude_code");
        let id = id_of(h, &key);
        h.assign_role(id, Some(role)).unwrap();
        (key, id)
    }

    /// Read everyone's inbox, only to wake up with the message.
    fn drain(h: &Hub, keys: &[&str]) {
        for k in keys {
            h.read(k).unwrap();
        }
    }

    fn woken(h: &Hub, ids: &[i64]) -> Vec<bool> {
        ids.iter().map(|id| h.has_wake(*id).unwrap()).collect()
    }

    fn last_body(h: &Hub, code: &str) -> String {
        h.messages(code, 0).unwrap().pop().unwrap().body
    }

    #[test]
    fn plain_user_message_wakes_only_the_master() {
        let h = hub();
        let code = h.create_room("", "Work", None, "review").unwrap().code;
        let (ck, c) = seat(&h, &code, "Coder");
        let (rk, r) = seat(&h, &code, "Reviewer");
        // There's no Master: as always, wake up everyone with a role.
        drain(&h, &[&ck, &rk]);
        h.post_user(&code, "hello").unwrap();
        assert_eq!(woken(&h, &[c, r]), [true, true]);

        let (mk, m) = seat(&h, &code, "Master");
        drain(&h, &[&ck, &rk, &mk]);
        h.post_user(&code, "add a checkout button").unwrap();
        assert_eq!(woken(&h, &[m, c, r]), [true, false, false]);
        // There's an @ as old, even if you don't call Master.
        drain(&h, &[&ck, &rk, &mk]);
        h.post_user(&code, "@Coder start").unwrap();
        assert_eq!(woken(&h, &[m, c, r]), [false, true, false]);
        // Master leaves the room: wake everyone up again.
        h.remove_member(m).unwrap();
        drain(&h, &[&ck, &rk]);
        h.post_user(&code, "is anyone here?").unwrap();
        assert_eq!(woken(&h, &[c, r]), [true, true]);
        let views = h.members(&code).unwrap();
        assert!(views.iter().all(|v| !v.master));
    }

    #[test]
    fn a_room_has_one_master() {
        let h = hub();
        let dir = tempfile::tempdir().unwrap();
        let code = h
            .create_room("", "Work", Some(dir.path().to_str().unwrap()), "review")
            .unwrap()
            .code;
        let (_, first) = seat(&h, &code, "Master");
        assert!(h.members(&code).unwrap()[0].master);
        let other = join(&h, &code, "claude_code");
        let other_id = id_of(&h, &other);
        // role pads, including regular writing; open new agents.
        for name in ["Master", "master"] {
            let err = h.assign_role(other_id, Some(name)).unwrap_err().to_string();
            assert!(
                err.contains("only one Master") && err.contains("Claude Code 1"),
                "{err}"
            );
        }
        let launch =
            || h.launch_agent(&code, crate::agents::Provider::Claude, "Master", None, None);
        assert!(
            launch()
                .unwrap_err()
                .to_string()
                .contains("only one Master")
        );
        // It's best to return it to the keeper himself; the other room has its own Master.
        h.assign_role(first, Some("Master")).unwrap();
        let second_room = h.create_room("", "Other", None, "review").unwrap().code;
        seat(&h, &second_room, "Master");

        // The disconnected master is still the master of the room.
        h.conn()
            .execute(
                "UPDATE members SET status = 'offline' WHERE id = ?1",
                [first],
            )
            .unwrap();
        assert!(
            launch().is_err(),
            "A disconnected Master still holds the role"
        );
        // If the Master goes somewhere else, someone else gets it.
        h.assign_role(first, None).unwrap();
        h.assign_role(other_id, Some("Master")).unwrap();
        assert_eq!(
            h.members(&code)
                .unwrap()
                .iter()
                .filter(|m| m.master)
                .count(),
            1
        );
        assert!(h.create_role("MASTER", "x").is_err());
    }

    #[test]
    fn turn_reply_is_posted_and_routed() {
        let h = hub();
        let code = h.create_room("", "Work", None, "review").unwrap().code;
        let (mk, m) = seat(&h, &code, "Master");
        let (ck, c) = seat(&h, &code, "Coder");
        let (rk, r) = seat(&h, &code, "Reviewer");
        let all = [mk.as_str(), ck.as_str(), rk.as_str()];
        let ids = [m, c, r];

        // The user calls Coder directly: responds to the user, does not wake anyone.
        drain(&h, &all);
        h.post_user(&code, "@Coder fix the bug").unwrap();
        let turn = h.turn_start(c).unwrap();
        h.read(&ck).unwrap();
        let id = h.post_turn_reply(c, &turn, "  Fixed.\n").unwrap().unwrap();
        let msg = h.messages(&code, id - 1).unwrap().remove(0);
        assert_eq!(
            (msg.kind.as_str(), msg.role.as_deref(), msg.body.as_str()),
            ("chat", Some("Coder"), "Fixed.")
        );
        assert_eq!(woken(&h, &ids), [false, false, false]);

        // Master assignment: only roles are awakened.
        drain(&h, &all);
        let turn = h.turn_start(m).unwrap();
        h.post_turn_reply(m, &turn, "@Coder add a test for that.")
            .unwrap();
        assert_eq!(woken(&h, &ids), [false, true, false]);

        // Coder follows the agent's message: return and the Master is awakened.
        let turn = h.turn_start(c).unwrap();
        h.read(&ck).unwrap();
        drain(&h, &[&mk, &rk]);
        h.post_turn_reply(c, &turn, "Xong, 3 test.").unwrap();
        assert_eq!(woken(&h, &ids), [true, false, false]);

        // Master synthesis: its turn was awakened by the agent, but without calling anyone, no one ran.
        let turn = h.turn_start(m).unwrap();
        h.read(&mk).unwrap();
        drain(&h, &[&ck, &rk]);
        h.post_turn_reply(m, &turn, "Coder added three tests.")
            .unwrap();
        assert_eq!(woken(&h, &ids), [false, false, false]);

        // The transfer of the approved work is also considered not to be a user call.
        drain(&h, &all);
        h.handoff(&mk, "Reviewer", "xem diff").unwrap();
        let hid = h.handoffs(&code).unwrap().pop().unwrap().id;
        h.decide_handoff(hid, true).unwrap();
        let turn = h.turn_start(r).unwrap();
        h.read(&rk).unwrap();
        drain(&h, &[&mk, &ck]);
        h.post_turn_reply(r, &turn, "No issues found.").unwrap();
        assert_eq!(woken(&h, &ids), [true, false, false]);

        // The messages agent came in the middle of the shift and it was read.
        drain(&h, &all);
        h.post_user(&code, "@Coder check again").unwrap();
        let turn = h.turn_start(c).unwrap();
        h.post_agent(&rk, "@Coder check line 12 too", None).unwrap();
        h.read(&ck).unwrap();
        drain(&h, &[&mk, &rk]);
        h.post_turn_reply(c, &turn, "Checked line 12.").unwrap();
        assert_eq!(woken(&h, &ids), [true, false, false]);
    }

    #[test]
    fn turn_reply_is_skipped_capped_and_muted() {
        let h = hub();
        let code = h.create_room("", "Work", None, "review").unwrap().code;
        let (mk, m) = seat(&h, &code, "Master");
        let (ck, c) = seat(&h, &code, "Coder");
        drain(&h, &[&mk, &ck]);
        h.post_agent(&mk, "@Coder start", None).unwrap();
        let turn = h.turn_start(c).unwrap();
        h.read(&ck).unwrap();
        h.post_agent(&ck, "DONE implemented", None).unwrap();
        let before = h.messages(&code, 0).unwrap().len();
        // Empty, or matched the original hub_post in turn.
        assert!(h.post_turn_reply(c, &turn, " \n ").unwrap().is_none());
        let previous_id = h.messages(&code, 0).unwrap().last().unwrap().id;
        assert_eq!(
            h.post_turn_reply(c, &turn, "DONE implemented\n").unwrap(),
            Some(previous_id)
        );
        assert_eq!(h.messages(&code, 0).unwrap().len(), before);
        // messages from the first turn is still up.
        let later = h.turn_start(c).unwrap();
        assert!(
            h.post_turn_reply(c, &later, "DONE implemented")
                .unwrap()
                .is_some()
        );

        // Longer than hub_post's limits remain posted; too bare is cut.
        let long = "x".repeat(MAX_MESSAGE_TOKENS * 3 + 30);
        h.post_turn_reply(c, &turn, &long).unwrap().unwrap();
        assert_eq!(last_body(&h, &code), long);
        h.post_turn_reply(c, &turn, &"y".repeat(MAX_REPLY_TOKENS * 4))
            .unwrap()
            .unwrap();
        let body = last_body(&h, &code);
        assert!(text::estimate_tokens(&body) <= MAX_REPLY_TOKENS);
        assert!(
            body.ends_with("(Strix truncated this reply because it exceeded the length limit.)")
        );

        // The hourly messages limit: users can still see, no one is awake.
        h.conn()
            .execute("UPDATE rooms SET turn_limit_per_hour = 1", [])
            .unwrap();
        drain(&h, &[&mk, &ck]);
        let id = h
            .post_turn_reply(c, &turn, "@Master done")
            .unwrap()
            .unwrap();
        assert_eq!(h.messages(&code, id - 1).unwrap()[0].body, "@Master done");
        assert_eq!(woken(&h, &[m]), [false]);
        let note = last_body(&h, &code);
        assert!(note.contains("limit") && note.contains("@Master"), "{note}");
        // You don't have to call anyone.
        h.post_turn_reply(m, &turn, "Waiting.").unwrap().unwrap();
        assert_eq!(last_body(&h, &code), "Waiting.");

        // Just observing, without a role, leaving the room: no post.
        let turn = h.turn_start(c).unwrap();
        h.assign_role(c, None).unwrap();
        assert!(h.post_turn_reply(c, &turn, "a").unwrap().is_none());
        let newcomer = id_of(&h, &join(&h, &code, "claude_code"));
        assert!(h.post_turn_reply(newcomer, &turn, "a").unwrap().is_none());
        h.assign_role(c, Some("Coder")).unwrap();
        h.remove_member(c).unwrap();
        assert!(h.post_turn_reply(c, &turn, "a").unwrap().is_none());
    }

    fn count(h: &Hub, sql: &str) -> i64 {
        h.conn().query_row(sql, [], |r| r.get(0)).unwrap()
    }

    /// The inbox error between completing both the messages and the linking plan, in both room types,
    /// And don't let the hub get stuck: remove the error and send it back, the plan is fixed once.
    #[test]
    fn failed_inbox_write_rolls_back_message_and_plan_link() {
        let fail_inbox = |h: &Hub| {
            h.conn()
                .execute_batch(
                    "CREATE TRIGGER fail_inbox BEFORE INSERT ON inbox BEGIN SELECT RAISE(ABORT, 'x'); END",
                )
                .unwrap();
        };

        // Master's in line for an unattached plan.
        let h = hub();
        let dir = tempfile::tempdir().unwrap();
        let room = h
            .create_labels_room(
                dir.path().to_str().unwrap(),
                &[
                    NewRoomProvider {
                        provider: "claude".into(),
                        master: true,
                        label_ids: vec![label_id(&h, "Planning")],
                        model: None,
                        effort: None,
                    },
                    NewRoomProvider {
                        provider: "antigravity".into(),
                        master: false,
                        label_ids: vec![label_id(&h, "Design")],
                        model: None,
                        effort: None,
                    },
                ],
            )
            .unwrap();
        let members = h.members(&room.code).unwrap();
        let claude = members.iter().find(|m| m.label == "Claude").unwrap().id;
        let agy = members
            .iter()
            .find(|m| m.label == "Antigravity")
            .unwrap()
            .id;
        let (ck, ak) = (member_key_of(&h, claude), member_key_of(&h, agy));
        drain(&h, &[&ck, &ak]);
        let turn = h.turn_start(claude).unwrap();
        h.begin_task_turn(claude, &turn).unwrap();
        h.conn()
            .execute("INSERT INTO plans(room_id) VALUES (?1)", [room.id])
            .unwrap();
        let msgs = count(&h, "SELECT count(*) FROM messages");
        let inbox = count(&h, "SELECT count(*) FROM inbox");

        fail_inbox(&h);
        assert!(
            h.post_agent(&ck, "@Antigravity design the login screen", None)
                .is_err()
        );
        assert_eq!(count(&h, "SELECT count(*) FROM messages"), msgs);
        assert_eq!(count(&h, "SELECT count(*) FROM inbox"), inbox);
        assert_eq!(
            count(&h, "SELECT count(*) FROM plans WHERE message_id IS NULL"),
            1
        );
        assert_eq!(woken(&h, &[claude, agy]), [false, false]);

        h.conn().execute_batch("DROP TRIGGER fail_inbox").unwrap();
        h.post_agent(&ck, "@Antigravity design the login screen", None)
            .unwrap();
        assert_eq!(
            count(&h, "SELECT count(*) FROM plans WHERE message_id IS NULL"),
            0
        );
        assert_eq!(woken(&h, &[claude, agy]), [false, true]);

        // Back room: the last answer goes along the line.
        let h = hub();
        let code = h.create_room("", "Work", None, "review").unwrap().code;
        let (mk, m) = seat(&h, &code, "Master");
        let (ck, c) = seat(&h, &code, "Coder");
        drain(&h, &[&mk, &ck]);
        let msgs = count(&h, "SELECT count(*) FROM messages");
        fail_inbox(&h);
        assert!(h.post_agent(&mk, "@Coder start", None).is_err());
        let turn = h.turn_start(m).unwrap();
        assert!(h.post_turn_reply(m, &turn, "@Coder start").is_err());
        assert_eq!(count(&h, "SELECT count(*) FROM messages"), msgs);
        assert_eq!(woken(&h, &[m, c]), [false, false]);
    }

    /// Boundary touch: messages and inbox still recorded (wake = 0); if the blocked message is not recorded
    /// Well, then the answer works.
    #[test]
    fn muted_turn_reply_keeps_inbox_rows_and_is_atomic() {
        let h = hub();
        let code = h.create_room("", "Work", None, "review").unwrap().code;
        let (mk, m) = seat(&h, &code, "Master");
        let (ck, c) = seat(&h, &code, "Coder");
        drain(&h, &[&mk, &ck]);
        h.conn()
            .execute("UPDATE rooms SET turn_limit_per_hour = 0", [])
            .unwrap();
        let turn = h.turn_start(c).unwrap();
        let msgs = count(&h, "SELECT count(*) FROM messages");
        h.conn()
            .execute_batch(
                "CREATE TRIGGER fail_event BEFORE INSERT ON messages WHEN NEW.kind = 'event' BEGIN SELECT RAISE(ABORT, 'x'); END",
            )
            .unwrap();
        assert!(h.post_turn_reply(c, &turn, "@Master done").is_err());
        assert_eq!(count(&h, "SELECT count(*) FROM messages"), msgs);

        h.conn().execute_batch("DROP TRIGGER fail_event").unwrap();
        let id = h
            .post_turn_reply(c, &turn, "@Master done")
            .unwrap()
            .unwrap();
        let wake: i64 = h
            .conn()
            .query_row(
                "SELECT wake FROM inbox WHERE member_id = ?1 AND message_id = ?2",
                params![m, id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(wake, 0);
        assert!(last_body(&h, &code).contains("limit"));
    }

    /// Answering another agent's message with `reply_to`, that same agent is awakened, no.
    /// I need `@`, both in the role room and the labeling room; others don't.
    #[test]
    fn post_with_reply_to_wakes_the_author_of_that_message() {
        let h = hub();
        let code = h.create_room("", "Work", None, "review").unwrap().code;
        let (mk, m) = seat(&h, &code, "Master");
        let (ck, c) = seat(&h, &code, "Coder");
        let (rk, r) = seat(&h, &code, "Reviewer");
        h.post_agent(&rk, "Line 12 looks wrong", None).unwrap();
        let first = h.messages(&code, 0).unwrap().pop().unwrap().id;
        drain(&h, &[&mk, &ck, &rk]);
        h.post_agent(&ck, "Reviewed again", Some(first)).unwrap();
        assert_eq!(woken(&h, &[m, c, r]), [false, false, true]);

        let dir = tempfile::tempdir().unwrap();
        let room = h
            .create_labels_room(
                dir.path().to_str().unwrap(),
                &[
                    NewRoomProvider {
                        provider: "claude".into(),
                        master: true,
                        label_ids: vec![label_id(&h, "Planning")],
                        model: None,
                        effort: None,
                    },
                    NewRoomProvider {
                        provider: "antigravity".into(),
                        master: false,
                        label_ids: vec![label_id(&h, "Design")],
                        model: None,
                        effort: None,
                    },
                ],
            )
            .unwrap();
        let members = h.members(&room.code).unwrap();
        let claude = members.iter().find(|m| m.label == "Claude").unwrap().id;
        let agy = members
            .iter()
            .find(|m| m.label == "Antigravity")
            .unwrap()
            .id;
        let (ck, ak) = (member_key_of(&h, claude), member_key_of(&h, agy));
        h.post_agent(&ak, "This screen needs another button", None)
            .unwrap();
        let first = h.messages(&room.code, 0).unwrap().pop().unwrap().id;
        drain(&h, &[&ck, &ak]);
        h.post_agent(&ck, "I will add it", Some(first)).unwrap();
        assert_eq!(woken(&h, &[claude, agy]), [false, true]);
    }

    /// Subtract right after turn or Resume only by waking up the line of the Hub: the answer remains
    /// Master, if it's an agent, don't come back if the user calls directly.
    #[test]
    fn turn_restarted_by_hub_event_keeps_its_caller() {
        let h = hub();
        let code = h.create_room("", "Work", None, "review").unwrap().code;
        let (mk, m) = seat(&h, &code, "Master");
        let (ck, c) = seat(&h, &code, "Coder");
        let rid = h.room_info(&code).unwrap().id;
        let hub_wake = || {
            let conn = h.conn();
            let msg = insert_event(&conn, rid, "Granted permission for the command.").unwrap();
            conn.execute(
                "INSERT INTO inbox(member_id, message_id, wake) VALUES (?1, ?2, 1)",
                params![c, msg],
            )
            .unwrap();
        };
        let second_turn = |reply: &str| {
            drain(&h, &[&mk, &ck]);
            hub_wake();
            let turn = h.turn_start(c).unwrap();
            h.read(&ck).unwrap();
            h.post_turn_reply(c, &turn, reply).unwrap().unwrap();
            woken(&h, &[m])
        };

        drain(&h, &[&mk, &ck]);
        h.post_agent(&mk, "@Coder run the tests", None).unwrap();
        h.read(&ck).unwrap();
        assert_eq!(second_turn("test qua"), [true]);

        drain(&h, &[&mk, &ck]);
        h.post_user(&code, "@Coder rerun the tests for me").unwrap();
        h.read(&ck).unwrap();
        assert_eq!(second_turn("still passes"), [false]);
    }

    #[test]
    fn turn_reply_links_prs() {
        let h = hub();
        let room = h.create_room("", "Work", None, "review").unwrap();
        let (_, c) = seat(&h, &room.code, "Coder");
        let turn = h.turn_start(c).unwrap();
        h.post_turn_reply(c, &turn, "Opened https://github.com/a/b/pull/7")
            .unwrap();
        let prs = h.room_prs(room.id).unwrap();
        assert_eq!((prs[0].repo.as_str(), prs[0].number), ("a/b", 7));
    }

    #[test]
    fn pin_and_recent_order() {
        let h = Hub::new(crate::db::open_in_memory().unwrap(), "http://x");
        let a = h.create_room("a", "", None, "review").unwrap().code;
        let b = h.create_room("b", "", None, "review").unwrap().code;
        let c = h.create_room("c", "", None, "review").unwrap().code;
        h.conn()
            .execute_batch("UPDATE rooms SET last_opened_at = id * 100, created_at = id * 100")
            .unwrap();
        let order = || -> Vec<(String, bool)> {
            h.list_rooms()
                .unwrap()
                .into_iter()
                .map(|r| (r.name, r.pinned))
                .collect()
        };
        let names = || -> String { order().into_iter().map(|r| r.0).collect() };
        assert_eq!(names(), "cba");

        // new messages (including non-user messages) takes the room to the top.
        h.conn()
            .execute(
                "INSERT INTO messages(room_id, kind, body, created_at)
                 SELECT id, 'event', 'x', 1000 FROM rooms WHERE code = ?1",
                [&a],
            )
            .unwrap();
        assert_eq!(names(), "acb");

        h.set_pinned(&b, true).unwrap();
        assert_eq!(names(), "bac");
        assert!(order()[0].1);
        h.set_pinned(&b, false).unwrap();
        assert_eq!(names(), "acb");

        // The locked room is not available and cannot be drilled; the wrong code is also a bug.
        h.conn()
            .execute("UPDATE rooms SET status = 'closed' WHERE code = ?1", [&c])
            .unwrap();
        assert!(h.set_pinned(&c, true).is_err());
        assert!(h.set_pinned("zzzz", true).is_err());
        assert_eq!(names(), "ab");
        assert_eq!(h.room_info(&c).unwrap().code, c);
        assert!(h.room_info("zzzz").is_err());
    }

    #[test]
    fn room_summaries_count_only_current_pending_requests() {
        let h = hub();
        let room = h
            .create_room("Project room", "Review", Some("C:/code/shop-api"), "review")
            .unwrap();
        let other = h
            .create_room("Standalone room", "", None, "review")
            .unwrap();
        let (member, _) = h.add_test_member(&room.code, "claude_code", None).unwrap();
        {
            let conn = h.conn();
            for (status, age) in [
                ("pending", REQUEST_TTL_SECS - 60),
                ("pending", REQUEST_TTL_SECS + 60),
                ("denied", 0),
            ] {
                conn.execute(
                    "INSERT INTO permission_requests (room_id, member_id, provider, status, created_at)
                     VALUES (?1, ?2, 'claude_code', ?3, unixepoch() - ?4)",
                    params![room.id, member, status, age],
                )
                .unwrap();
            }
        }

        let rooms = h.list_rooms().unwrap();
        let listed = rooms.iter().find(|item| item.id == room.id).unwrap();
        let standalone = rooms.iter().find(|item| item.id == other.id).unwrap();
        let detail = h.room_info(&room.code).unwrap();
        assert_eq!(listed.pending_permissions, 1);
        assert_eq!(detail.pending_permissions, 1);
        assert_eq!(h.pending_permission_count(room.id).unwrap(), 1);
        assert_eq!(listed.project_id, room.project_id);
        assert_eq!(listed.folder, room.folder);
        assert_eq!(standalone.pending_permissions, 0);
        assert_eq!(standalone.project_id, None);
        assert_eq!(standalone.folder, None);
    }

    #[test]
    fn routing_wakes_only_addressed_members() {
        let h = hub();
        let room = h
            .create_room(
                "Checkout",
                "Split the service",
                Some("C:/code/shop-api"),
                "review",
            )
            .unwrap();
        let arch = join(&h, &room.code, "claude_code");
        let coder = join(&h, &room.code, "claude_code");
        let rev = join(&h, &room.code, "antigravity");
        h.assign_role(id_of(&h, &arch), Some("Architect")).unwrap();
        h.assign_role(id_of(&h, &coder), Some("Coder")).unwrap();
        h.assign_role(id_of(&h, &rev), Some("Reviewer")).unwrap();
        for k in [&arch, &coder, &rev] {
            h.read(k).unwrap();
        }

        h.post_agent(&arch, "PLAN 1 PaymentService @Coder", None)
            .unwrap();
        assert!(h.has_wake(id_of(&h, &coder)).unwrap());
        assert!(!h.has_wake(id_of(&h, &rev)).unwrap());

        // The reviewer still reads the messages in the next turn.
        let r = h.read(&rev).unwrap();
        assert!(r.contains("PLAN 1 PaymentService"), "{r}");

        // Users' messages Not Named: The whole room
        h.read(&coder).unwrap();
        h.post_user(&room.code, "Keep the existing API").unwrap();
        for k in [&arch, &coder, &rev] {
            assert!(h.has_wake(id_of(&h, k)).unwrap());
        }
    }

    #[test]
    fn long_message_is_refused_and_no_role_cannot_post() {
        let h = hub();
        let room = h.create_room("R", "", None, "review").unwrap();
        let k = join(&h, &room.code, "claude_code");
        assert!(
            h.post_agent(&k, "hi", None)
                .unwrap_err()
                .to_string()
                .contains("no role yet")
        );
        h.assign_role(id_of(&h, &k), Some("Coder")).unwrap();
        let long = "x".repeat(MAX_MESSAGE_TOKENS * 4);
        assert!(
            h.post_agent(&k, &long, None)
                .unwrap_err()
                .to_string()
                .contains("file")
        );
    }

    #[test]
    fn handoff_needs_approval_in_review_mode() {
        let h = hub();
        let room = h.create_room("R", "", None, "review").unwrap();
        let a = join(&h, &room.code, "claude_code");
        let t = join(&h, &room.code, "claude_code");
        h.assign_role(id_of(&h, &a), Some("Architect")).unwrap();
        h.assign_role(id_of(&h, &t), Some("Tester")).unwrap();
        h.read(&t).unwrap();
        h.handoff(&a, "Tester", "write a refund test").unwrap();
        assert!(!h.has_wake(id_of(&h, &t)).unwrap());
        let id = h.handoffs(&room.code).unwrap()[0].id;
        h.decide_handoff(id, true).unwrap();
        let tester = id_of(&h, &t);
        assert!(h.has_wake(tester).unwrap());
        let turn = h.turn_start(tester).unwrap();
        assert!(woken_by_agent(&h.conn(), tester, &turn).unwrap());
        assert!(h.read(&t).unwrap().contains("Assigned work to @Tester"));
        let conn = h.conn();
        conn.execute(
            "UPDATE messages SET body = ?1 WHERE id = ?2",
            params![
                format!("{LEGACY_HANDOFF_EVENT_PREFIX}Tester: write a refund test"),
                turn.wakes[0]
            ],
        )
        .unwrap();
        assert!(woken_by_agent(&conn, tester, &turn).unwrap());
    }

    #[test]
    fn search_finds_messages_with_or_without_marks() {
        let h = hub();
        let room = h.create_room("R", "", Some("/tmp/shop"), "review").unwrap();
        let c = join(&h, &room.code, "claude_code");
        h.assign_role(id_of(&h, &c), Some("Coder")).unwrap();
        h.read(&c).unwrap();
        h.post_user(&room.code, "Thanh toán bằng thẻ").unwrap();
        let found = h.search(&c, "thanh toan", 5).unwrap();
        assert!(found.contains("thẻ"), "{found}");
        assert!(
            h.search(&c, "postgres", 5)
                .unwrap()
                .contains("No matches found")
        );
    }

    #[test]
    fn resume_keeps_the_old_session() {
        let h = hub();
        let room = h.create_room("R", "", Some("/tmp/shop"), "review").unwrap();
        let lid = h
            .launch_agent(
                &room.code,
                crate::agents::Provider::Claude,
                "Coder",
                None,
                None,
            )
            .unwrap();
        let session: Option<String> = h
            .conn()
            .query_row(
                "SELECT cli_session_id FROM members WHERE id = ?1",
                [lid],
                |r| r.get(0),
            )
            .unwrap();
        assert!(session.is_some());
        h.conn()
            .execute(
                "UPDATE members SET wake_error = 'limit reached', wake_error_at = 1 WHERE id = ?1",
                [lid],
            )
            .unwrap();
        let run = tokio_util::sync::CancellationToken::new();
        h.agent_runs.lock().unwrap().insert(lid, run.clone());

        // Agent Strix is open: stop the run, delete the error, hold the session, run again immediately.
        h.resume_agent(lid).unwrap();
        assert!(run.is_cancelled());
        let (after, err): (Option<String>, Option<String>) = h
            .conn()
            .query_row(
                "SELECT cli_session_id, wake_error FROM members WHERE id = ?1",
                [lid],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(after, session);
        assert!(err.is_none());
        assert!(h.wake_now.lock().unwrap().contains(&lid));
        let events: String = h
            .conn()
            .query_row(
                "SELECT group_concat(body, '|') FROM messages WHERE room_id = ?1",
                [room.id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(events.contains("resumed the previous session"), "{events}");

        // Members who aren't open by the Strix can't reopen.
        let (wid, _) = h.add_test_member(&room.code, "antigravity", None).unwrap();
        let err = h.resume_agent(wid).unwrap_err().to_string();
        assert!(err.contains("was not launched by Strix"), "{err}");

        // When you leave the room, you don't open it.
        h.remove_member(wid).unwrap();
        assert!(h.resume_agent(wid).is_err());

        // The agent is not in session: still reopens, this turn
        // opens another session, and is awakened with no messages.
        let aid = h
            .launch_agent(
                &room.code,
                crate::agents::Provider::Antigravity,
                "Reviewer",
                None,
                None,
            )
            .unwrap();
        h.conn()
            .execute(
                "UPDATE members SET cli_session_id = NULL WHERE id = ?1",
                [aid],
            )
            .unwrap();
        h.conn()
            .execute(
                "UPDATE inbox SET delivered_at = unixepoch() WHERE member_id = ?1",
                [aid],
            )
            .unwrap();
        assert!(!h.has_wake(aid).unwrap());
        h.resume_agent(aid).unwrap();
        assert!(h.has_wake(aid).unwrap());
        let last: String = h
            .conn()
            .query_row(
                "SELECT body FROM messages WHERE room_id = ?1 ORDER BY id DESC LIMIT 1",
                [room.id],
                |r| r.get(0),
            )
            .unwrap();
        assert!(last.contains("no previous session"), "{last}");
    }

    #[test]
    fn remove_member_clears_writer() {
        let h = hub();
        let room = h.create_room("R", "", None, "review").unwrap();
        let k = join(&h, &room.code, "claude_code");
        let id = id_of(&h, &k);
        h.set_writer(&room.code, Some(id)).unwrap();
        h.remove_member(id).unwrap();
        assert!(h.members(&room.code).unwrap().is_empty());
        assert!(h.remove_member(id).is_err());
    }

    #[test]
    fn rename_validates_and_persists_the_room_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("strix.db");
        let h = Hub::new(db::open(&path).unwrap(), "http://127.0.0.1:7777");
        let room = h.create_room("Old", "", None, "review").unwrap();
        for invalid in ["", "  \t\n ", &"x".repeat(101), &"ả".repeat(101)] {
            assert!(h.rename_room(&room.code, invalid).is_err(), "{invalid:?}");
        }
        assert_eq!(h.room_info(&room.code).unwrap().name, "Old");
        for valid in ["x".to_string(), "ả".repeat(100), "😀".repeat(100)] {
            assert_eq!(h.rename_room(&room.code, &valid).unwrap().name, valid);
        }
        let renamed = h.rename_room(&room.code, "  New name \n").unwrap();
        assert_eq!(
            (renamed.name.as_str(), &renamed.code),
            ("New name", &room.code)
        );
        let missing = h.rename_room("none", "Name").unwrap_err();
        assert!(missing.is::<RoomNotFound>(), "{missing}");
        drop(h);
        let h = Hub::new(db::open(&path).unwrap(), "http://127.0.0.1:7777");
        assert_eq!(h.room_info(&room.code).unwrap().name, "New name");
    }

    /// One or more rows in every table that holds data of a room or its members.
    fn fill_room(h: &Hub, folder: &str, marker: &str) -> RoomInfo {
        let room = h.create_room(marker, "", Some(folder), "review").unwrap();
        let first = h
            .add_test_member(&room.code, "claude_code", None)
            .unwrap()
            .0;
        let second = h
            .add_test_member(&room.code, "antigravity", None)
            .unwrap()
            .0;
        let (r, p) = (room.id, room.project_id.unwrap());
        h.conn()
            .execute_batch(&format!(
                "INSERT INTO messages(room_id, member_id, body) VALUES ({r}, {first}, '{marker}');
                 INSERT INTO messages(room_id, member_id, body, reply_to_id)
                     VALUES ({r}, {second}, 'reply', last_insert_rowid());
                 INSERT INTO inbox(member_id, message_id) VALUES ({first}, last_insert_rowid());
                 INSERT INTO handoffs(room_id, message_id, from_member_id, to_role_id, brief)
                     VALUES ({r}, last_insert_rowid(), {first}, (SELECT min(id) FROM roles), 'b');
                 INSERT INTO member_labels(member_id, label_id) VALUES ({first}, (SELECT min(id) FROM labels));
                 INSERT INTO plans(room_id) VALUES ({r});
                 INSERT INTO tasks(plan_id, member_id, label_id, title, result_msg_id)
                     VALUES (last_insert_rowid(), {first}, (SELECT min(id) FROM labels), 'a',
                             (SELECT max(id) FROM messages WHERE room_id = {r}));
                 INSERT INTO tasks(plan_id, member_id, label_id, title)
                     VALUES ((SELECT max(id) FROM plans), {second}, (SELECT min(id) FROM labels), 'b');
                 INSERT INTO task_deps(task_id, depends_on) VALUES (last_insert_rowid(), last_insert_rowid() - 1);
                 UPDATE messages SET task_id = (SELECT max(id) FROM tasks) WHERE room_id = {r};
                 INSERT INTO temp.pending_results(task_id, member_id)
                     VALUES ((SELECT max(id) FROM tasks), {second});
                 INSERT INTO room_notes(room_id, kind, text, member_id) VALUES ({r}, 'decision', 't', {first});
                 INSERT INTO project_memory(project_id, kind, text, source_room_id, source_note_id, proposed_by)
                     VALUES ({p}, 'fact', 'kept', {r}, last_insert_rowid(), {first});
                 INSERT INTO approvals(room_id, member_id, tool, target, reason) VALUES ({r}, {first}, 'e', 't', 'r');
                 INSERT INTO digests(room_id, kind, body) VALUES ({r}, 'digest', 'd');
                 INSERT INTO attachments(room_id, message_id, member_id, path, name, mime, bytes, sha256)
                     VALUES ({r}, (SELECT max(id) FROM messages), {first}, 'a.txt', 'a.txt', 'text/plain', 1, 'x');
                 INSERT INTO room_git(room_id) VALUES ({r});
                 INSERT INTO room_prs(room_id, repo, number, linked_by) VALUES ({r}, 'o/n', 1, 'user');
                 INSERT INTO permission_requests(room_id, member_id, provider, task_id)
                     VALUES ({r}, {first}, 'claude_code', (SELECT max(id) FROM tasks));
                 INSERT INTO permission_rules(project_id, provider, rule, scope, member_id, created_from_request)
                     VALUES ({p}, 'claude_code', 'once {marker}', 'once', {first}, last_insert_rowid());
                 INSERT INTO permission_rules(project_id, provider, rule, scope, created_from_request)
                     VALUES ({p}, 'claude_code', 'always {marker}', 'always',
                             (SELECT max(id) FROM permission_requests));
                 UPDATE rooms SET writer_member_id = {first}, master_member_id = {second} WHERE id = {r};"
            ))
            .unwrap();
        room
    }

    /// Row count of every table that holds room data.
    fn row_counts(h: &Hub) -> Vec<(String, i64)> {
        let conn = h.conn();
        let mut tables: Vec<String> = conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '%_fts%'
                 AND name NOT IN ('app_connections', 'projects', 'roles', 'labels', 'settings',
                                  'project_memory', 'permission_rules')",
            )
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        tables.push("temp.pending_results".into());
        tables
            .into_iter()
            .map(|table| {
                let n = conn
                    .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                    .unwrap();
                (table, n)
            })
            .collect()
    }

    #[tokio::test]
    async fn failed_room_deletion_keeps_agent_running_until_retry() {
        let h = hub();
        let room = h.create_room("Retry", "", None, "review").unwrap();
        let (member, _) = h.add_test_member(&room.code, "claude_code", None).unwrap();
        let run = tokio_util::sync::CancellationToken::new();
        h.agent_runs.lock().unwrap().insert(member, run.clone());
        h.conn()
            .execute_batch(
                "CREATE TEMP TRIGGER reject_delete BEFORE DELETE ON rooms
                 BEGIN SELECT RAISE(ABORT, 'delete failed'); END;",
            )
            .unwrap();

        let error = h.delete_room(&room.code).await.unwrap_err();
        assert!(error.to_string().contains("delete failed"));
        assert!(!run.is_cancelled());

        h.conn()
            .execute_batch("DROP TRIGGER reject_delete")
            .unwrap();
        h.delete_room(&room.code).await.unwrap();
        assert!(run.is_cancelled());
    }

    #[tokio::test]
    async fn delete_room_leaves_no_rows_and_keeps_other_rooms() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().to_str().unwrap();
        let h = hub();
        fill_room(&h, folder, "stays");
        let before = row_counts(&h);
        let gone = fill_room(&h, folder, "goes");
        assert!(
            row_counts(&h)
                .iter()
                .zip(&before)
                .all(|(now, was)| now.1 > was.1),
            "the fixture misses a table: {:?}",
            row_counts(&h)
        );
        let last_member: i64 = h
            .conn()
            .query_row("SELECT max(id) FROM members", [], |r| r.get(0))
            .unwrap();
        let last_request: i64 = h
            .conn()
            .query_row("SELECT max(id) FROM permission_requests", [], |r| r.get(0))
            .unwrap();

        h.delete_room(&gone.code).await.unwrap();

        assert_eq!(row_counts(&h), before);
        {
            let conn = h.conn();
            let strings = |sql: &str| -> Vec<String> {
                conn.prepare(sql)
                    .unwrap()
                    .query_map([], |r| r.get(0))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap()
            };
            assert_eq!(
                strings("SELECT rule FROM permission_rules ORDER BY rule"),
                ["always goes", "always stays", "once stays"]
            );
            assert_eq!(strings("SELECT text FROM project_memory"), ["kept", "kept"]);
            assert!(
                strings("SELECT body FROM messages_fts WHERE messages_fts MATCH 'goes'").is_empty()
            );
            assert!(strings("SELECT \"table\" FROM pragma_foreign_key_check").is_empty());
        }
        let missing = h.delete_room(&gone.code).await.unwrap_err();
        assert!(missing.is::<RoomNotFound>(), "{missing}");

        // Ids of deleted rows are not issued again, so late work cannot reach a new room.
        let next = h.create_room("Next", "", None, "review").unwrap();
        assert!(next.id > gone.id, "{} <= {}", next.id, gone.id);
        let member = h
            .add_test_member(&next.code, "claude_code", None)
            .unwrap()
            .0;
        assert!(member > last_member);
        assert!(next_id(&h.conn(), "permission_requests").unwrap() > last_request);
        assert!(h.event(gone.id, "late").is_err());
        h.finish_agent_turn(last_member, Some("late")).unwrap();
        assert!(h.members(&next.code).unwrap()[0].wake_error.is_none());
    }

    fn label_id(h: &Hub, name: &str) -> i64 {
        h.list_labels()
            .unwrap()
            .into_iter()
            .find(|l| l.name == name)
            .unwrap()
            .id
    }

    fn member_key_of(h: &Hub, member_id: i64) -> String {
        h.conn()
            .query_row(
                "SELECT session_key FROM members WHERE id = ?1",
                [member_id],
                |r| r.get(0),
            )
            .unwrap()
    }

    #[test]
    fn labels_room_routing_and_turn_replies() {
        let h = hub();
        let dir = tempfile::tempdir().unwrap();
        let room = h
            .create_labels_room(
                dir.path().to_str().unwrap(),
                &[
                    NewRoomProvider {
                        provider: "claude".into(),
                        master: true,
                        label_ids: vec![label_id(&h, "Planning"), label_id(&h, "Code")],
                        model: None,
                        effort: None,
                    },
                    NewRoomProvider {
                        provider: "antigravity".into(),
                        master: false,
                        label_ids: vec![label_id(&h, "Design"), label_id(&h, "Design review")],
                        model: None,
                        effort: None,
                    },
                ],
            )
            .unwrap();
        assert_eq!(room.flow, "labels");
        let members = h.members(&room.code).unwrap();
        let claude_id = members.iter().find(|m| m.label == "Claude").unwrap().id;
        let agy_id = members
            .iter()
            .find(|m| m.label == "Antigravity")
            .unwrap()
            .id;
        let ck = member_key_of(&h, claude_id);
        let ak = member_key_of(&h, agy_id);

        // Pack up the background with label information, code editing and Master tasks.
        let c_brief = h.read(&ck).unwrap();
        assert!(
            c_brief.contains("Claude (Master), labels: Planning, Code"),
            "{c_brief}"
        );
        assert!(c_brief.contains("Code write access: enabled"), "{c_brief}");
        assert!(c_brief.contains("## Master responsibilities"), "{c_brief}");
        let a_brief = h.read(&ak).unwrap();
        assert!(
            a_brief.contains("Antigravity (Member), labels: Design, Design review"),
            "{a_brief}"
        );
        assert!(a_brief.contains("Code write access: disabled"), "{a_brief}");
        assert!(!a_brief.contains("## Master responsibilities"), "{a_brief}");

        // No @: just wake up the Master.
        drain(&h, &[&ck, &ak]);
        h.post_user(&room.code, "Design the new screen").unwrap();
        assert_eq!(woken(&h, &[claude_id, agy_id]), [true, false]);

        // @Claude / @claude: Just wake up Claude.
        drain(&h, &[&ck, &ak]);
        h.post_user(&room.code, "@claude please review").unwrap();
        assert_eq!(woken(&h, &[claude_id, agy_id]), [true, false]);
        drain(&h, &[&ck, &ak]);
        h.post_user(&room.code, "@Claude check it").unwrap();
        assert_eq!(woken(&h, &[claude_id, agy_id]), [true, false]);

        // @Antigravity: Just wake up the Antigravity.
        drain(&h, &[&ck, &ak]);
        h.post_user(&room.code, "@Antigravity redesign the button")
            .unwrap();
        assert_eq!(woken(&h, &[claude_id, agy_id]), [false, true]);

        // @Foo doesn't match anyone in the labeling room -> considers no @, wakes the Master.
        drain(&h, &[&ck, &ak]);
        h.post_user(&room.code, "@Foo handle this part").unwrap();
        assert_eq!(woken(&h, &[claude_id, agy_id]), [true, false]);

        // The agent sending the message with hub_post and post_turn_reply operating normally even though role_id = NULL.
        drain(&h, &[&ck, &ak]);
        h.post_agent(&ck, "@Antigravity please design it", None)
            .unwrap();
        assert_eq!(woken(&h, &[claude_id, agy_id]), [false, true]);
        let turn = h.turn_start(agy_id).unwrap();
        h.read(&ak).unwrap();
        drain(&h, &[&ck, &ak]);
        h.post_turn_reply(agy_id, &turn, "DONE .strix/canvas/home/Main.html")
            .unwrap();
        assert_eq!(woken(&h, &[claude_id, agy_id]), [true, false]);
    }

    #[test]
    fn briefing_adds_design_kit_only_for_design_members() {
        let h = hub();
        let dir = tempfile::tempdir().unwrap();
        let kit = dir.path().join(".strix/canvas/_kit");
        std::fs::create_dir_all(&kit).unwrap();
        std::fs::write(kit.join("kit.css"), ".btn{} .chip{}").unwrap();
        let provider = |name: &str, master: bool, label: &str| NewRoomProvider {
            provider: name.into(),
            master,
            label_ids: vec![label_id(&h, label)],
            model: None,
            effort: None,
        };
        let room = h
            .create_labels_room(
                dir.path().to_str().unwrap(),
                &[
                    provider("claude", true, "Planning"),
                    provider("antigravity", false, "Design"),
                ],
            )
            .unwrap();
        let members = h.members(&room.code).unwrap();
        let key =
            |label: &str| member_key_of(&h, members.iter().find(|m| m.label == label).unwrap().id);
        let designer = h.read(&key("Antigravity")).unwrap();
        assert!(designer.contains("## Design kit"), "{designer}");
        assert!(designer.contains(crate::design_rules::DESIGN_KIT_RULE));
        assert!(designer.contains("Kit classes: .btn .chip"), "{designer}");
        let planner = h.read(&key("Claude")).unwrap();
        assert!(!planner.contains("## Design kit"), "{planner}");

        // Role rooms: the Designer template gets the rule; other roles do not.
        let code = h.create_room("", "Work", None, "review").unwrap().code;
        let (dk, _) = seat(&h, &code, "Designer");
        let (ck, _) = seat(&h, &code, "Coder");
        assert!(h.read(&dk).unwrap().contains("## Design kit"));
        assert!(!h.read(&ck).unwrap().contains("## Design kit"));
    }

    #[test]
    fn master_change_and_leave_in_labels_room() {
        let h = hub();
        let dir = tempfile::tempdir().unwrap();
        let room = h
            .create_labels_room(
                dir.path().to_str().unwrap(),
                &[
                    NewRoomProvider {
                        provider: "claude".into(),
                        master: true,
                        label_ids: vec![label_id(&h, "Planning"), label_id(&h, "Code")],
                        model: None,
                        effort: None,
                    },
                    NewRoomProvider {
                        provider: "antigravity".into(),
                        master: false,
                        label_ids: vec![label_id(&h, "Design")],
                        model: None,
                        effort: None,
                    },
                ],
            )
            .unwrap();
        let members = h.members(&room.code).unwrap();
        let claude_id = members.iter().find(|m| m.label == "Claude").unwrap().id;
        let agy_id = members
            .iter()
            .find(|m| m.label == "Antigravity")
            .unwrap()
            .id;
        let ck = member_key_of(&h, claude_id);
        let ak = member_key_of(&h, agy_id);
        drain(&h, &[&ck, &ak]);

        // Switch Master to Antigravity.
        h.set_master(&room.code, agy_id).unwrap();
        let views = h.members(&room.code).unwrap();
        assert!(!views.iter().find(|m| m.id == claude_id).unwrap().master);
        assert!(views.iter().find(|m| m.id == agy_id).unwrap().master);
        // summary_seen_version has been reset to -1 for the whole room.
        let needs_full: Vec<bool> = h
            .conn()
            .prepare("SELECT summary_seen_version < 0 FROM members WHERE room_id = ?1 ORDER BY id")
            .unwrap()
            .query_map([room.id], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(needs_full, [true, true]);

        // Master leaves the room -> automatically transfer Master to the rest of Claude.
        h.read(&ck).unwrap();
        h.remove_member(agy_id).unwrap();
        let left = h.members(&room.code).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, claude_id);
        assert!(left[0].master);
        assert!(
            h.messages(&room.code, 0)
                .unwrap()
                .iter()
                .any(|m| m.body.contains("Claude automatically became Master."))
        );

        // The last member left the room -> master_member_id to NULL.
        h.remove_member(claude_id).unwrap();
        let master_col: Option<i64> = h
            .conn()
            .query_row(
                "SELECT master_member_id FROM rooms WHERE id = ?1",
                [room.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(master_col, None);
    }

    #[test]
    fn room_defaults_picks_seed_then_latest_labels_room() {
        let h = hub();
        // There is no label room -> default Claude (Planning, Code; Master) and Antigravity (Design, Design review).
        let d0 = h.room_defaults().unwrap();
        assert!(d0.from_room.is_none());
        assert_eq!(d0.providers.len(), 3);
        assert_eq!(d0.providers[0].provider, "claude");
        assert!(d0.providers[0].enabled && d0.providers[0].master);
        assert_eq!(
            d0.providers[0].label_ids,
            [label_id(&h, "Planning"), label_id(&h, "Code")]
        );
        assert_eq!(d0.providers[1].provider, "antigravity");
        assert!(d0.providers[1].enabled && !d0.providers[1].master);
        assert_eq!(
            d0.providers[1].label_ids,
            [label_id(&h, "Design"), label_id(&h, "Design review")]
        );

        // Create a labelled room and close it -> still take it from the nearest room (even closed).
        let dir = tempfile::tempdir().unwrap();
        let r1 = h
            .create_labels_room(
                dir.path().to_str().unwrap(),
                &[NewRoomProvider {
                    provider: "claude".into(),
                    master: true,
                    label_ids: vec![label_id(&h, "Testing")],
                    model: Some("opus".into()),
                    effort: Some("high".into()),
                }],
            )
            .unwrap();
        h.post_user(&r1.code, "Check checkout").unwrap();
        h.conn()
            .execute("UPDATE rooms SET status = 'closed' WHERE id = ?1", [r1.id])
            .unwrap();
        let d1 = h.room_defaults().unwrap();
        assert_eq!(d1.from_room.unwrap().name, "Check checkout");
        assert!(d1.providers[0].enabled && d1.providers[0].master);
        assert_eq!(d1.providers[0].label_ids, [label_id(&h, "Testing")]);
        assert_eq!(d1.providers[0].model.as_deref(), Some("opus"));
        assert_eq!(d1.providers[0].effort.as_deref(), Some("high"));
        assert!(!d1.providers[1].enabled && !d1.providers[1].master);
    }

    #[test]
    fn create_labels_room_is_atomic_and_renames_on_first_user_message() {
        let h = hub();
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().to_str().unwrap();

        // label_id does not exist -> does not leave room or project in DB.
        assert!(
            h.create_labels_room(
                folder,
                &[NewRoomProvider {
                    provider: "claude".into(),
                    master: true,
                    label_ids: vec![999_999],
                    model: None,
                    effort: None,
                }],
            )
            .is_err()
        );
        // No, no, no, no, no, no.
        assert!(
            h.create_labels_room(
                folder,
                &[NewRoomProvider {
                    provider: "claude".into(),
                    master: true,
                    label_ids: vec![label_id(&h, "Code")],
                    model: None,
                    effort: Some("turbo".into()),
                }],
            )
            .is_err()
        );
        let room_count: i64 = h
            .conn()
            .query_row("SELECT count(*) FROM rooms", [], |r| r.get(0))
            .unwrap();
        let proj_count: i64 = h
            .conn()
            .query_row("SELECT count(*) FROM projects", [], |r| r.get(0))
            .unwrap();
        assert_eq!((room_count, proj_count), (0, 0));

        // 0 master -> first provider to become a master.
        let room = h
            .create_labels_room(
                folder,
                &[
                    NewRoomProvider {
                        provider: "antigravity".into(),
                        master: false,
                        label_ids: vec![label_id(&h, "Design")],
                        model: None,
                        effort: None,
                    },
                    NewRoomProvider {
                        provider: "claude".into(),
                        master: false,
                        label_ids: vec![label_id(&h, "Code")],
                        model: None,
                        effort: None,
                    },
                ],
            )
            .unwrap();
        assert_eq!(room.name, "New room");
        assert!(h.members(&room.code).unwrap()[0].master);

        // The user's first messages change the name to "New room"; the following messages is not overrated.
        h.post_user(&room.code, "  build a new login screen.  ")
            .unwrap();
        assert_eq!(
            h.room_info(&room.code).unwrap().name,
            "Build a new login screen"
        );
        h.post_user(&room.code, "Second message").unwrap();
        assert_eq!(
            h.room_info(&room.code).unwrap().name,
            "Build a new login screen"
        );
        h.rename_room(&room.code, "New room").unwrap();
        h.post_user(&room.code, "Keep the chosen title").unwrap();
        assert_eq!(h.room_info(&room.code).unwrap().name, "New room");
    }

    #[test]
    fn create_label_validates_and_deduplicates() {
        let h = hub();
        assert!(h.create_label("   ").is_err());
        assert!(h.create_label(&"a".repeat(31)).is_err());
        assert!(h.create_label("a\nb").is_err());
        assert!(h.create_label("a\rb").is_err());

        // Available labels (including other common flowers/markings) -> return existing copies.
        let builtin = h.create_label("code review").unwrap();
        assert!(builtin.builtin);
        assert_eq!(builtin.name, "Code review");
        let builtin_no_space = h.create_label("codereview").unwrap();
        assert_eq!(builtin_no_space.id, builtin.id);

        // Create a pattern, up to 30 characters.
        let custom = h.create_label("  API Design  ").unwrap();
        assert!(!custom.builtin);
        assert!(!custom.writes_code);
        assert_eq!(custom.name, "API Design");
        let same = h.create_label("api design").unwrap();
        assert_eq!(same.id, custom.id);
    }

    #[test]
    fn role_writer_handoff_guardrails_reject_labels_rooms() {
        let h = hub();
        let dir = tempfile::tempdir().unwrap();
        let room = h
            .create_labels_room(
                dir.path().to_str().unwrap(),
                &[NewRoomProvider {
                    provider: "claude".into(),
                    master: true,
                    label_ids: vec![label_id(&h, "Planning")],
                    model: None,
                    effort: None,
                }],
            )
            .unwrap();
        let claude = h.members(&room.code).unwrap().remove(0);
        let ck = member_key_of(&h, claude.id);
        assert!(!claude.writer);

        assert!(h.assign_role(claude.id, Some("Coder")).is_err());
        assert!(h.assign_role(claude.id, None).is_err());
        assert!(h.set_writer(&room.code, Some(claude.id)).is_err());
        assert!(h.set_writer(&room.code, None).is_err());
        assert!(h.handoff(&ck, "Coder", "start").is_err());
        // check_single_master missed the labeling room.
        let coder_role_id: i64 = h
            .conn()
            .query_row("SELECT id FROM roles WHERE name = 'Master'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(check_single_master(&h.conn(), room.id, coder_role_id, None).is_ok());

        // Add the tag Code -> MemberView.writer to pop.
        h.update_member_labels(
            claude.id,
            &[label_id(&h, "Planning"), label_id(&h, "Code")],
            None,
            None,
        )
        .unwrap();
        assert!(h.members(&room.code).unwrap()[0].writer);
    }

    /// The messages numbers at the top of the line (`#12 ...`).
    fn line_ids(s: &str) -> std::collections::BTreeSet<i64> {
        s.lines()
            .filter_map(|l| l.strip_prefix('#')?.split(' ').next()?.parse().ok())
            .collect()
    }

    #[test]
    fn dropped_messages_can_be_read_back_with_history() {
        let h = hub();
        let code = h.create_room("", "Work", None, "review").unwrap().code;
        let (ck, _) = seat(&h, &code, "Coder");
        drain(&h, &[&ck]);
        let sent: std::collections::BTreeSet<i64> = (0..12)
            .map(|_| h.post_user(&code, &"x".repeat(3000)).unwrap())
            .collect();
        let brief = h.read(&ck).unwrap();
        let shown = line_ids(&brief);
        assert!(shown.len() < 12, "{shown:?}");
        let (min, max) = (
            *sent.first().unwrap(),
            sent.difference(&shown).copied().max().unwrap(),
        );
        let note = format!(
            "{} messages omitted to fit the context budget, from #{min} to #{max}",
            12 - shown.len()
        );
        assert!(brief.contains(&note), "{note}");
        let call = format!("hub_history after_id={} through_id={max}", min - 1);
        assert!(brief.contains(&call), "{call}");
        let listed = h.history(&ck, None, Some(min - 1), Some(max)).unwrap();
        let all: std::collections::BTreeSet<i64> =
            shown.union(&line_ids(&listed)).copied().collect();
        assert_eq!(all, sent);

        // The new version has enough budget to get all the old stuff.
        h.conn()
            .execute(
                "UPDATE members SET read_upto_msg_id = NULL WHERE session_key = ?1",
                [&ck],
            )
            .unwrap();
        assert!(sent.is_subset(&line_ids(&h.read(&ck).unwrap())));
    }

    #[test]
    fn single_oversized_message_is_reported_and_readable() {
        let h = hub();
        let code = h.create_room("", "Work", None, "review").unwrap().code;
        let (ck, _) = seat(&h, &code, "Coder");
        drain(&h, &[&ck]);
        let body = "long ".repeat(CONTEXT_BUDGET_TOKENS);
        let id = h.post_user(&code, &body).unwrap();
        let brief = h.read(&ck).unwrap();
        assert!(!brief.contains("No new messages"), "{brief}");
        assert!(
            brief.contains(&format!(
                "1 messages omitted to fit the context budget, from #{id} to #{id}"
            )),
            "{brief}"
        );
        let full = h.history(&ck, Some(id), None, None).unwrap();
        assert_eq!(full, format!("#{id} User: {body}"));
    }

    #[test]
    fn isolated_ack_preserves_writer_refresh() {
        let h = hub();
        let code = h.create_room("", "Review", None, "review").unwrap().code;
        let (key, member) = seat(&h, &code, "Coder");
        h.conn()
            .execute(
                "UPDATE members SET cli_session_id='isolated:test' WHERE id=?1",
                [member],
            )
            .unwrap();
        let first = h.preview_isolated_briefing(&key).unwrap();
        h.set_writer(&code, Some(member)).unwrap();
        h.acknowledge_isolated_briefing(member, "isolated:test", &first)
            .unwrap();
        let next = h.preview_isolated_briefing(&key).unwrap();
        assert!(next.text.contains("Designated writer: you"));
        h.acknowledge_isolated_briefing(member, "isolated:test", &next)
            .unwrap();
        assert!(!h.member(&key).unwrap().needs_full);
    }

    #[test]
    fn history_stays_in_the_room_pages_and_changes_nothing() {
        let h = hub();
        let code = h.create_room("", "Work", None, "review").unwrap().code;
        let (ck, c) = seat(&h, &code, "Coder");
        let other = h.create_room("", "Other", None, "review").unwrap().code;
        let foreign = h
            .post_user(&other, "private message from another room")
            .unwrap();
        drain(&h, &[&ck]);
        let sent: Vec<i64> = (0..25)
            .map(|i| h.post_user(&code, &format!("@Coder tin {i}")).unwrap())
            .collect();
        let state = || {
            h.conn()
                .query_row(
                    "SELECT read_upto_msg_id,
                            (SELECT count(*) FROM inbox WHERE member_id = ?1 AND delivered_at IS NULL)
                     FROM members WHERE id = ?1",
                    [c],
                    |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, i64>(1)?)),
                )
                .unwrap()
        };
        let before = state();
        assert_eq!(before.1, 25);

        let err = |id: i64| {
            h.history(&ck, Some(id), None, None)
                .unwrap_err()
                .to_string()
        };
        assert_eq!(err(foreign), err(999_999));
        let listed = h.history(&ck, None, Some(0), None).unwrap();
        assert!(!listed.contains("private message"), "{listed}");

        let after = sent[0] - 1;
        let first = h.history(&ck, None, Some(after), None).unwrap();
        assert_eq!(line_ids(&first).into_iter().collect::<Vec<_>>(), sent[..20]);
        assert!(
            first.contains(&format!("hub_history after_id={})", sent[19])),
            "{first}"
        );
        let second = h.history(&ck, None, Some(sent[19]), None).unwrap();
        assert_eq!(
            line_ids(&second).into_iter().collect::<Vec<_>>(),
            sent[20..]
        );
        assert!(!second.contains("More messages"), "{second}");
        // The back page holds the through_id.
        let bounded = h.history(&ck, None, Some(after), Some(sent[22])).unwrap();
        assert!(
            bounded.contains(&format!("after_id={} through_id={}", sent[19], sent[22])),
            "{bounded}"
        );

        for (id, from, to) in [
            (Some(sent[0]), Some(0), None),
            (Some(sent[0]), None, Some(sent[1])),
            (None, None, Some(sent[1])),
            (None, None, None),
        ] {
            assert!(h.history(&ck, id, from, to).is_err());
        }
        assert_eq!(state(), before);
    }

    #[test]
    fn fresh_session_sees_its_own_messages_within_a_cap() {
        let h = hub();
        let code = h.create_room("", "Work", None, "review").unwrap().code;
        let (ck, c) = seat(&h, &code, "Coder");
        drain(&h, &[&ck]);
        // Trusting others is older and bigger: only if your faith is limited.
        let theirs = "k".repeat(12_000);
        h.post_user(&code, &theirs).unwrap();
        let turn = h.turn_start(c).unwrap();
        let short = h
            .post_turn_reply(c, &turn, "I chose SQLite")
            .unwrap()
            .unwrap();
        let long: Vec<i64> = (0..8)
            .map(|i| {
                let body = format!("{i}{}", "m".repeat(9000));
                h.post_turn_reply(c, &turn, &body).unwrap().unwrap()
            })
            .collect();
        let reset = || {
            h.conn()
                .execute(
                    "UPDATE members SET read_upto_msg_id = NULL, summary_seen_version = -1 WHERE id = ?1",
                    [c],
                )
                .unwrap();
        };
        reset();
        let brief = h.read(&ck).unwrap();
        assert!(
            brief.contains(&theirs),
            "other members' messages should remain intact"
        );
        let newest = *long.last().unwrap();
        assert!(
            brief.contains(&format!(
                "Read the full message with hub_history message_id={newest}"
            )),
            "the agent's long reply should be truncated"
        );
        let own_tokens: usize = brief
            .lines()
            .filter(|l| l.contains(" Coder: "))
            .map(text::estimate_tokens)
            .sum();
        assert!(own_tokens <= OWN_BUDGET_TOKENS, "{own_tokens}");
        assert!(brief.contains("messages omitted"));

        // Well, at least my briefing is complete.
        h.conn()
            .execute("DELETE FROM inbox WHERE message_id > ?1", [short])
            .unwrap();
        h.conn()
            .execute("DELETE FROM messages WHERE id > ?1", [short])
            .unwrap();
        reset();
        let brief = h.read(&ck).unwrap();
        assert!(brief.contains("I chose SQLite"), "{brief}");

        // Shift: Send back enough packages but read them out, so don't relay your message.
        h.assign_role(c, Some("Reviewer")).unwrap();
        let brief = h.read(&ck).unwrap();
        assert!(brief.contains("## Your role"), "{brief}");
        assert!(!brief.contains("I chose SQLite"), "{brief}");
        // Even my message sent after the reading mark.
        let turn = h.turn_start(c).unwrap();
        h.post_turn_reply(c, &turn, "note after the cutoff")
            .unwrap();
        assert!(!h.read(&ck).unwrap().contains("note after the cutoff"));
    }

    #[test]
    fn search_treats_d_and_dd_alike() {
        let h = hub();
        let dir = tempfile::tempdir().unwrap();
        let code = h
            .create_room("", "Work", Some(dir.path().to_str().unwrap()), "review")
            .unwrap()
            .code;
        let (ck, _) = seat(&h, &code, "Coder");
        let marked = h.post_user(&code, "Trang đăng nhập lỗi").unwrap();
        let plain = h.post_user(&code, "form dang ky").unwrap();
        for query in ["dang", "đăng", "Đăng", "DANG"] {
            let found = line_ids(&h.search(&ck, query, 10).unwrap());
            assert_eq!(found, [marked, plain].into(), "{query}");
        }
        // A lot of words still have to fit.
        let found = line_ids(&h.search(&ck, "đang nhap", 10).unwrap());
        assert_eq!(found, [marked].into());

        // The messages is just file: search by name.
        let send = |name: &str| {
            let file = h
                .upload_user_file(&code, name, None, name.as_bytes())
                .unwrap();
            h.post_user_with_attachments(&code, "", &[file.id]).unwrap()
        };
        let with_mark = send("hợpđồng.pdf");
        let without = send("dondathang.pdf");
        assert_eq!(
            line_ids(&h.search(&ck, "hợpdồng", 10).unwrap()),
            [with_mark].into()
        );
        assert_eq!(
            line_ids(&h.search(&ck, "đondathang", 10).unwrap()),
            [without].into()
        );
    }
}
