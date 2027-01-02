//! Hub core: rooms, members, messages, routing, and context packs.
//!
//! All database writes go through this layer. MCP tools and the management API call
//! public methods on [`Hub`].

/// Log target shared by the Hub submodules, matching the target before the split.
const LOG_TARGET: &str = module_path!();

pub(crate) mod answer;
mod briefing;
mod digest;
mod general;
mod handoff;
mod labels;
mod maintenance;
mod master;
mod members;
mod messages;
mod projects;
mod room_folder;
mod rooms;
mod skill_list;
#[cfg(test)]
mod skill_tests;
mod stored;
#[cfg(test)]
mod tests;
mod turns;
mod usage;
mod worktree;

use briefing::*;
pub(crate) use general::is_general;
pub(crate) use master::{TurnMarks, hand_off_after_failure, record_failed_turn};
pub(crate) use members::{
    RoomMember, find_member, member_by_id, remove_window_members, room_members,
};
pub(crate) use messages::*;
pub(crate) use projects::ProjectChange;
pub(crate) use turns::{TurnStart, inbox_mark_in, starts_with_keyword};

pub use stored::{MemberStatus, MessageKind};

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
    tasks::{open_task_for_member, settle_inbox_through},
    text,
};

/// Reject messages above this estimated token limit.
pub(crate) const MAX_MESSAGE_TOKENS: usize = 1500;
/// Strix posts the turn's final reply and truncates it at this limit. Keep it below
/// [`CONTEXT_BUDGET_TOKENS`] so another agent can receive the message.
pub(crate) const MAX_REPLY_TOKENS: usize = 6000;
/// Fallback and minimum message budget for a fresh session.
pub(crate) const CONTEXT_BUDGET_TOKENS: usize = 32_000;
/// Fallback and minimum message budget for a resumed session.
const RESUMED_CONTEXT_BUDGET_TOKENS: usize = 8_000;
/// Maximum tokens per own message in a fresh briefing.
const OWN_MESSAGE_TOKENS: usize = 2_000;
/// Maximum tokens per peer message in a briefing unless it woke the recipient.
const PEER_MESSAGE_TOKENS: usize = 2_000;
/// The token describes the final answer of a dependence, and of everything dependent combined.
const DEP_REPLY_TOKENS: usize = 2000;
const DEP_TOTAL_TOKENS: usize = 8000;
/// Maximum number of messages per listing page of `hub_history`, and number of characters per line.
const HISTORY_PAGE: usize = 20;
const HISTORY_LINE_CHARS: usize = 160;
/// An earlier claim is deleted. The rule of thumb is still valid.
pub(crate) const PERMISSION_REQUEST_RETENTION_SECS: i64 = 90 * 86_400;
/// The older inbox line is deleted: only the message book, the message is still in `messages`.
pub(crate) const DELIVERED_INBOX_RETENTION_SECS: i64 = 14 * 86_400;
pub struct Hub {
    db: Mutex<Connection>,
    general_root: PathBuf,
    /// Wakes the agent loop to look for work before its next tick.
    pub(crate) scheduler_wake: Notify,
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
    /// Agents whose queued-turn notice is already in the room, so it posts once per wait.
    pub(crate) queued_notice: Mutex<std::collections::HashSet<i64>>,
    /// The other room that blocked each member at its last admission attempt.
    pub(crate) blocked_by: Mutex<HashMap<i64, i64>>,
    /// Unix second until which a failed agent is not retried, for the queued strip.
    pub(crate) retry_until: Mutex<HashMap<i64, i64>>,
    /// The most recent user resumption (resume, restart) of each agent: first start turn
    /// If this mark breaks, it won't fail, it won't turn back.
    pub(crate) resumed_at: Mutex<HashMap<i64, std::time::Instant>>,
    /// The time Claude Code is waiting for the user to decide on a permission card in the middle of the turn (see
    /// `permissions/prompt_waits.rs`).
    pub(crate) prompt_waits: crate::permissions::PromptWaits,
    /// Skill scripts running now, as (member id, script id). See `skills/run.rs`.
    pub(crate) running_scripts: Mutex<HashSet<(i64, i64)>>,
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
    /// (member id, message id) of the user requests that a turn with write access must run.
    /// Kept in memory only: after a restart the request reads first and asks again.
    pub(crate) write_requests: Mutex<HashSet<(i64, i64)>>,
    pub(crate) full_access_grants: Mutex<HashMap<i64, FullAccessGrant>>,
    pub(crate) mcp_clients: crate::mcp_servers::client::Manager,
    pub(crate) mcp_secrets: std::sync::OnceLock<crate::mcp_servers::Secrets>,
    /// Hash of the desktop app's in-memory key, required to enable Full access.
    pub(crate) owner_key_hash: std::sync::OnceLock<String>,
    /// `hub_task_update` is updated in the running order (`member_id` → `task_id`).
    pub(crate) task_updated_in_turn: Mutex<HashMap<i64, HashSet<i64>>>,
    /// Keep from recording (or receiving) the attachment file until the recording is in the DB, and during deletion:
    /// Do not delete the uploaded file or `hub_attach`.
    pub(crate) files: Mutex<()>,
    /// Held while a room worktree is created, so creations clean up only after themselves.
    worktree_creation: tokio::sync::Mutex<()>,
    /// Per member: cancelled once the agent loop task of its latest turn has ended.
    pub(crate) turn_exits: Mutex<HashMap<i64, tokio_util::sync::CancellationToken>>,
    /// Active answer runs by member. Kept apart from `agent_runs`: a run is not a turn.
    pub(crate) answer_runs: Mutex<HashMap<i64, answer::ActiveRun>>,
    /// Admitted answer runs that the agent loop has not started yet.
    pub(crate) answer_queue: Mutex<Vec<crate::agents::AnswerJob>>,
}

/// An unknown room code. The management API answers it with HTTP 404 on routes that return it.
#[derive(Debug)]
pub(crate) struct RoomNotFound(pub String);

impl std::fmt::Display for RoomNotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Room {} does not exist", self.0)
    }
}

impl std::error::Error for RoomNotFound {}

/// An unknown project id. The management API answers it with HTTP 404.
#[derive(Debug)]
pub(crate) struct ProjectNotFound(pub i64);

impl std::fmt::Display for ProjectNotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Project #{} does not exist", self.0)
    }
}

impl std::error::Error for ProjectNotFound {}

/// Maximum length of a room name set by renaming, in Unicode scalar values.
const MAX_ROOM_NAME_CHARS: usize = 100;
/// How long a deletion waits for a cancelled turn to end before it continues.
const TURN_EXIT_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// What is left to do after the rows of a deleted room are gone.
struct PurgedRoom {
    general_dir: Option<PathBuf>,
    exits: Vec<tokio_util::sync::CancellationToken>,
    uploads: crate::files::RoomUploads,
    /// One-time Antigravity rules that Strix added to the CLI settings for this room.
    agy_rules: Vec<String>,
    worktree: Option<worktree::RoomWorktree>,
}

#[derive(Debug, Clone)]
pub(crate) struct Member {
    pub(crate) id: i64,
    pub(crate) room_id: i64,
    pub(crate) label: String,
    pub(crate) app: String,
    pub(crate) read_upto: Option<i64>,
    pub(crate) key: String,
    pub(crate) status: MemberStatus,
    pub(crate) is_master: bool,
    pub(crate) session_context_window: Option<i64>,
    /// You need to get the full context packet at the next reading (column `summary_seen_version` = -1).
    needs_full: bool,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct LabelView {
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) builtin: bool,
    pub(crate) writes_code: bool,
    pub(crate) instructions: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct MemberLabelView {
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) writes_code: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct NewRoomProvider {
    pub(crate) provider: String,
    #[serde(default)]
    pub(crate) master: bool,
    #[serde(default)]
    pub(crate) label_ids: Vec<i64>,
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct RoomDefaultSource {
    pub(crate) name: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct RoomDefaultProvider {
    pub(crate) provider: String,
    pub(crate) enabled: bool,
    pub(crate) master: bool,
    pub(crate) label_ids: Vec<i64>,
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RoomScope {
    #[default]
    Project,
    General,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct RoomDefaults {
    pub(crate) from_room: Option<RoomDefaultSource>,
    pub(crate) providers: Vec<RoomDefaultProvider>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoomInfo {
    pub id: i64,
    pub code: String,
    pub(crate) name: String,
    pub(crate) goal: String,
    pub(crate) mode: String,
    pub(crate) permission_mode: Option<RoomPermissionMode>,
    pub(crate) project: Option<String>,
    /// Project permission scope. General rooms have no project.
    pub(crate) project_id: Option<i64>,
    pub(crate) folder: Option<String>,
    /// Only Git worktrees expose a separate working folder.
    pub(crate) work_folder: Option<String>,
    /// The agent's authorization number is waiting for the user's approval.
    pub(crate) pending_permissions: i64,
    /// The user has the room in the top left of the menu.
    pub(crate) pinned: bool,
    /// The project folder is gone from disk, for example after the user moved it.
    pub(crate) folder_missing: bool,
    /// The work folder is gone from disk. The project folder may still be there.
    pub(crate) work_folder_missing: bool,
    pub(crate) general: bool,
}

impl RoomInfo {
    fn select_sql() -> String {
        format!(
            "SELECT r.id, r.code, r.name, r.goal, r.mode,
                    p.name, p.folder, r.project_id, r.pinned,
                    (SELECT count(*) FROM permission_requests
                     WHERE room_id = r.id AND {PENDING_REQUEST_FILTER}), r.permission_mode,
                    CASE WHEN r.worktree IS NOT NULL THEN r.folder END,
                    r.project_id IS NULL AND r.folder IS NOT NULL
             FROM rooms r LEFT JOIN projects p ON p.id = r.project_id"
        )
    }

    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        let folder: Option<String> = row.get(6)?;
        Ok(Self {
            folder_missing: false,
            id: row.get(0)?,
            code: row.get(1)?,
            name: row.get(2)?,
            goal: row.get(3)?,
            mode: row.get(4)?,
            project: row.get(5)?,
            folder,
            project_id: row.get(7)?,
            pinned: row.get(8)?,
            pending_permissions: row.get(9)?,
            permission_mode: row.get(10)?,
            work_folder: row.get(11)?,
            general: row.get(12)?,
            work_folder_missing: false,
        })
    }

    /// Check whether the room's folders exist on disk. Call after releasing `Hub::conn()`.
    pub(crate) fn check_folder_missing(&mut self) {
        let missing =
            |folder: &Option<String>| folder.as_deref().is_some_and(|f| !Path::new(f).is_dir());
        self.folder_missing = missing(&self.folder);
        self.work_folder_missing = missing(&self.work_folder);
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MessageView {
    pub(crate) id: i64,
    pub kind: MessageKind,
    pub(crate) from: String,
    /// The sender is an agent, so `from` is its label.
    #[serde(skip)]
    pub from_agent: bool,
    pub body: String,
    pub(crate) reply_to: Option<i64>,
    pub(crate) created_at: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) attachments: Vec<crate::files::AttachmentView>,
    pub(crate) task_id: Option<i64>,
    /// Skills the agent followed for this reply, as the revisions it loaded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) skills: Vec<MessageSkill>,
}

/// A skill revision recorded on a reply. The name and revision are those of the revision the agent
/// loaded, not the skill's current ones.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct MessageSkill {
    pub(crate) skill_id: i64,
    pub(crate) revision: i64,
    pub(crate) name: String,
    /// Names of the revision's documents the agent received, whole or in part.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) documents: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemberView {
    pub id: i64,
    pub(crate) label: String,
    pub(crate) app: String,
    pub status: MemberStatus,
    /// The Strix will open and run this agent on its own.
    pub launched: bool,
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<String>,
    /// Agent Strix opens: the last lap is broken due to this error (sleep awaiting rehearsal); `None` = normal.
    pub wake_error: Option<String>,
    /// The only one who recorded the room.
    pub(crate) writer: bool,
    /// Playing the Master.
    pub(crate) master: bool,
    /// The tag is attached to the member (in the labeling room).
    pub(crate) labels: Vec<MemberLabelView>,
    /// Work is in progress; only when agent Strix is open is `working`.
    pub(crate) activity: Option<crate::activity::Activity>,
}

/// A member row before its labels and provider state are filled in.
type MemberRow = (MemberView, Option<i64>);

impl Hub {
    pub fn new(conn: Connection) -> Self {
        #[cfg(not(test))]
        let data = crate::data_dir();
        #[cfg(test)]
        let data = std::env::temp_dir().join(random_code(16));
        Self::for_data_dir(conn, &data)
    }

    pub(crate) fn for_data_dir(conn: Connection, data: &Path) -> Self {
        Self {
            db: Mutex::new(conn),
            general_root: general::general_root_for(data),
            scheduler_wake: Notify::new(),
            canvas: Mutex::new(HashMap::new()),
            canvas_files: Mutex::new(HashMap::new()),
            git_kicked: Mutex::new(Default::default()),
            git_kick: Notify::new(),
            agent_runs: Mutex::new(HashMap::new()),
            answer_runs: Mutex::new(HashMap::new()),
            answer_queue: Mutex::new(Vec::new()),
            wake_now: Mutex::new(Default::default()),
            queued_notice: Mutex::new(Default::default()),
            blocked_by: Mutex::default(),
            retry_until: Mutex::new(HashMap::new()),
            resumed_at: Mutex::new(HashMap::new()),
            prompt_waits: Default::default(),
            running_scripts: Mutex::default(),
            codex_rollouts: Default::default(),
            answered_in_turn: Mutex::new(Default::default()),
            memory: Mutex::new(crate::memguard::MemoryGuard::off()),
            activity: Mutex::new(HashMap::new()),
            active_turns: Mutex::new(HashMap::new()),
            write_requests: Mutex::default(),
            full_access_grants: Mutex::new(HashMap::new()),
            mcp_clients: Default::default(),
            mcp_secrets: std::sync::OnceLock::new(),
            owner_key_hash: std::sync::OnceLock::new(),
            task_updated_in_turn: Mutex::new(HashMap::new()),
            files: Mutex::new(()),
            worktree_creation: tokio::sync::Mutex::new(()),
            turn_exits: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        crate::lock_or_recover(&self.db, "db")
    }

    /// Run synchronous database or filesystem work on Tokio's blocking pool, preserving the
    /// current tracing dispatcher and span so logs and tests see the same context.
    pub(crate) async fn run_blocking<T, F>(self: &Arc<Self>, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Hub) -> Result<T> + Send + 'static,
    {
        let hub = Arc::clone(self);
        let dispatch = tracing::dispatcher::get_default(Clone::clone);
        let span = tracing::Span::current();
        tokio::task::spawn_blocking(move || {
            tracing::dispatcher::with_default(&dispatch, || {
                let _entered = span.enter();
                work(&hub)
            })
        })
        .await
        .map_err(anyhow::Error::from)?
    }

    #[cfg(test)]
    pub(crate) fn take_wake_for_test(&self) -> bool {
        std::pin::pin!(self.scheduler_wake.notified()).enable()
    }

    /// Tell the agent loop that these members have work. Call it after the commit.
    pub(crate) fn wake(&self, ids: &[i64]) {
        if !ids.is_empty() {
            self.scheduler_wake.notify_one();
        }
    }

    /// Like [`Hub::wake`], after the user acted: end the retry wait and start a new count of
    /// failed attempts.
    pub(crate) fn wake_for_user(&self, ids: &[i64]) {
        crate::lock_or_recover(&self.wake_now, "wake_now").extend(ids);
        self.wake(ids);
    }

    // ---------------------------------------------------------------- Rooms
}
// ------------------------------------------------------------------ helpers

pub(crate) fn random_code(n: usize) -> String {
    const CHARS: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut rng = rand::rng();
    (0..n)
        .map(|_| CHARS[rng.random_range(0..CHARS.len())] as char)
        .collect()
}

pub(crate) fn provider_display(app: &str) -> &str {
    match crate::agents::Provider::known_app(app) {
        Some(provider) => provider.display_name(),
        None => app,
    }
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
