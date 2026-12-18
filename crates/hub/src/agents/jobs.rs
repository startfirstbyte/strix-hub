use super::{AGENT_BATCH_SECS, AgentJob, Provider, initial_cli_session, normalize_provider_opts};
use crate::hub::{
    Hub, MASTER_TEMPLATE, check_single_master, insert_event, next_id, random_code, room_id,
};
use crate::permissions::RoomPermissionMode;
use crate::tasks::{WaitReason, record_member_wait};
use anyhow::{Result, bail};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use std::path::PathBuf;

impl Hub {
    /// Open a new agent in the room: Strix will run it when it's on.
    pub fn launch_agent(
        &self,
        code: &str,
        provider: Provider,
        role: &str,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> Result<i64> {
        let (model, effort) = normalize_provider_opts(provider, model, effort)?;
        let conn = self.conn();
        let rid = room_id(&conn, code)?;
        let flow: String =
            conn.query_row("SELECT flow FROM rooms WHERE id = ?1", [rid], |r| r.get(0))?;
        if flow == "labels" {
            bail!("Label-based rooms require a provider and labels");
        }
        crate::permissions::validate_room_provider(&conn, rid, provider)?;
        insert_launched_agent(
            &conn,
            rid,
            provider,
            role,
            model.as_deref(),
            effort.as_deref(),
        )
    }

    /// Open a new agent in the labeling room: each provider has only one session of operation.
    pub(crate) fn launch_labels_agent(
        &self,
        code: &str,
        provider: Provider,
        label_ids: &[i64],
        model: Option<&str>,
        effort: Option<&str>,
    ) -> Result<i64> {
        let (model, effort) = normalize_provider_opts(provider, model, effort)?;
        let mut conn = self.conn();
        let (rid, flow, folder, master_member_id): (i64, String, Option<String>, Option<i64>) =
            conn.query_row(
                "SELECT r.id, r.flow, p.folder, r.master_member_id
                 FROM rooms r LEFT JOIN projects p ON p.id = r.project_id
                 WHERE r.code = ?1",
                [code],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?
            .ok_or_else(|| anyhow::anyhow!("Room {code} does not exist"))?;
        if flow != "labels" {
            bail!("Choose an agent role in this role-based room");
        }
        crate::permissions::validate_room_provider(&conn, rid, provider)?;
        let Some(folder) = folder.filter(|f| !f.trim().is_empty()) else {
            bail!("Choose a project folder before launching an agent");
        };
        let app = provider.app();
        let label = crate::hub::provider_display(app);
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM members WHERE room_id = ?1 AND app = ?2 AND status != 'removed')",
            params![rid, app],
            |r| r.get(0),
        )?;
        if exists {
            bail!("{label} is already in the room. Use Replace to switch sessions");
        }
        let mut unique_labels: Vec<(i64, String)> = Vec::with_capacity(label_ids.len());
        for &lid in label_ids {
            if unique_labels.iter().any(|(id, _)| *id == lid) {
                continue;
            }
            let name: String = conn
                .query_row("SELECT name FROM labels WHERE id = ?1", [lid], |r| r.get(0))
                .optional()?
                .ok_or_else(|| anyhow::anyhow!("Label #{lid} does not exist"))?;
            unique_labels.push((lid, name));
        }
        let key = format!("mk_{}", random_code(10));
        let session = initial_cli_session(provider);
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO members(id, room_id, app, label, model, effort, folder, session_key, role_id, launched_by_hub, wake_mode, status, last_seen_at, summary_seen_version, cli_session_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, 1, 'resume', 'waiting', unixepoch(), -1, ?9)",
            params![next_id(&tx, "members")?, rid, app, label, model, effort, folder, key, session],
        )?;
        let id = tx.last_insert_rowid();
        for (lid, _) in &unique_labels {
            tx.execute(
                "INSERT INTO member_labels(member_id, label_id) VALUES (?1, ?2)",
                params![id, lid],
            )?;
        }
        let became_master = master_member_id.is_none();
        if became_master {
            tx.execute(
                "UPDATE rooms SET master_member_id = ?2 WHERE id = ?1 AND master_member_id IS NULL",
                params![rid, id],
            )?;
        }
        tx.execute(
            "UPDATE members SET summary_seen_version = -1 WHERE room_id = ?1 AND id != ?2 AND status != 'removed'",
            params![rid, id],
        )?;
        let mut detail = Vec::new();
        if !unique_labels.is_empty() {
            detail.push(
                unique_labels
                    .iter()
                    .map(|(_, name)| name.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }
        if became_master {
            detail.push("Master".to_string());
        }
        if let Some(m) = &model {
            detail.push(m.clone());
        }
        if let Some(e) = &effort {
            detail.push(e.clone());
        }
        let event = if detail.is_empty() {
            format!("Strix launched {label}.")
        } else {
            format!("Strix launched {label} ({}).", detail.join(", "))
        };
        insert_event(&tx, rid, &event)?;
        let woken = crate::tasks::on_member_added(&tx, rid)?;
        tx.commit()?;
        drop(conn);
        self.wake(&woken);
        Ok(id)
    }

    /// Agent Strix has an unreadable wake-up call, deadline.
    pub fn agents_with_work(&self) -> Result<Vec<i64>> {
        self.agents_with_work_after(AGENT_BATCH_SECS)
    }

    /// Like `agents_with_work`, with another agent's cluster number being `batch_secs`.
    pub(crate) fn agents_with_work_after(&self, batch_secs: i64) -> Result<Vec<i64>> {
        let conn = self.conn();
        let mut stmt = conn.prepare_cached(
            "SELECT DISTINCT m.id FROM members m JOIN inbox i ON i.member_id = m.id
             JOIN messages msg ON msg.id = i.message_id
             JOIN rooms r ON r.id = m.room_id
             WHERE m.launched_by_hub = 1 AND m.app IN ('claude_code','antigravity','gemini_cli','codex')
               AND m.status IN ('waiting','offline') AND r.status = 'open'
               AND i.wake = 1 AND i.delivered_at IS NULL
               AND (msg.member_id IS NULL OR msg.created_at <= unixepoch() - ?1)
               AND (m.wake_after IS NULL OR m.wake_after <= unixepoch())
               AND (m.quota_until IS NULL OR m.quota_until <= unixepoch())",
        )?;
        let ready = stmt
            .query_map([batch_secs], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        if record_message_batch(&conn, batch_secs, &ready).is_err() {
            tracing::warn!(target: super::LOG_TARGET, "Could not observe batched task messages");
        }
        Ok(ready)
    }

    pub fn agent_job(&self, member_id: i64) -> Result<Option<AgentJob>> {
        let mut job = {
            let conn = self.conn();
            let Some(mut job) = Self::agent_job_from_db(&conn, member_id)? else {
                return Ok(None);
            };
            if let Some(access) = self.active_turn_access(member_id) {
                job.can_write = self.label_writer(&conn, member_id)?;
                job.turn_access = Some(access);
            }
            job
        };
        self.load_turn_rules(&mut job);
        Ok(Some(job))
    }

    pub(super) fn snapshot_agent_job(&self, member_id: i64) -> Result<Option<AgentJob>> {
        Self::agent_job_from_db(&self.conn(), member_id)
    }

    pub(crate) fn agent_job_from_db(
        conn: &rusqlite::Connection,
        member_id: i64,
    ) -> Result<Option<AgentJob>> {
        // The former Gemini CLI agent runs on an agy: the Gemini CLI session id and model
        // cannot be used with an agy, so it switches to antigravity and abandons those two values.
        conn.execute(
            "UPDATE members SET app = 'antigravity', cli_session_id = NULL, model = NULL
             WHERE id = ?1 AND app = 'gemini_cli' AND launched_by_hub = 1",
            [member_id],
        )?;
        let Some(row) = load_job_row(conn, member_id)? else {
            return Ok(None);
        };
        let provider = Provider::from_stored_app(&row.app);
        let (labels, can_write, is_master, role) = if row.flow == "labels" {
            let mut stmt = conn.prepare(
                "SELECT l.name, l.writes_code FROM member_labels ml
                 JOIN labels l ON l.id = ml.label_id
                 WHERE ml.member_id = ?1
                 ORDER BY l.builtin DESC, l.id ASC",
            )?;
            let pairs: Vec<(String, i64)> = stmt
                .query_map([row.member_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<_, _>>()?;
            let can_write = pairs.iter().any(|(_, w)| *w != 0);
            let labels = pairs.into_iter().map(|(name, _)| name).collect();
            let is_master = row.master_member_id == Some(row.member_id);
            let role = row.label.clone();
            (labels, can_write, is_master, role)
        } else {
            let is_master = row.template_id.as_deref() == Some(MASTER_TEMPLATE);
            let role = row.role_name.unwrap_or_else(|| "Observer".into());
            (Vec::new(), row.role_can_write, is_master, role)
        };
        Ok(Some(AgentJob {
            member_id: row.member_id,
            room_id: row.room_id,
            room_code: row.room_code,
            flow: row.flow,
            key: row.key,
            label: row.label,
            role,
            labels,
            is_master,
            provider,
            model: row.model,
            effort: row.effort,
            session: row.session,
            folder: PathBuf::from(row.folder),
            mode: row.mode,
            permission_mode: row.permission_mode,
            turn_access: None,
            can_write,
            turn_rules: Vec::new(),
            handoff_due: false,
            claude_rules: Vec::new(),
        }))
    }
}

fn record_message_batch(conn: &rusqlite::Connection, batch_secs: i64, ready: &[i64]) -> Result<()> {
    let members: Vec<i64> = conn
        .prepare_cached(
            "SELECT DISTINCT m.id FROM tasks t JOIN members m ON m.id = t.member_id
             JOIN inbox i ON i.member_id = m.id
             JOIN messages msg ON msg.id = i.message_id
             JOIN rooms r ON r.id = m.room_id
             WHERE t.status IN ('queued','running','failed')
               AND m.launched_by_hub = 1 AND m.app IN ('claude_code','antigravity','gemini_cli','codex')
               AND m.status IN ('waiting','offline') AND r.status = 'open'
               AND i.wake = 1 AND i.delivered_at IS NULL
               AND msg.member_id IS NOT NULL AND msg.created_at > unixepoch() - ?1
               AND (m.wake_after IS NULL OR m.wake_after <= unixepoch())
               AND (m.quota_until IS NULL OR m.quota_until <= unixepoch())",
        )?
        .query_map([batch_secs], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for member in members.into_iter().filter(|member| !ready.contains(member)) {
        record_member_wait(conn, member, WaitReason::MessageBatch);
    }
    Ok(())
}

struct JobRow {
    member_id: i64,
    room_id: i64,
    room_code: String,
    flow: String,
    master_member_id: Option<i64>,
    key: String,
    label: String,
    role_name: Option<String>,
    template_id: Option<String>,
    app: String,
    model: Option<String>,
    effort: Option<String>,
    session: Option<String>,
    folder: String,
    mode: String,
    status: String,
    role_can_write: bool,
    permission_mode: Option<RoomPermissionMode>,
}

/// Read the stored settings of a member who is still in the room.
fn load_job_row(conn: &rusqlite::Connection, member_id: i64) -> Result<Option<JobRow>> {
    Ok(conn
        .query_row(
            "SELECT m.id, r.id, r.code, r.flow, r.master_member_id, m.session_key, m.label,
                    ro.name, ro.template_id, m.app, m.model, m.effort, m.cli_session_id,
                    m.folder, r.mode, m.status, r.writer_member_id IS NULL OR r.writer_member_id = m.id,
                    r.permission_mode
             FROM members m JOIN rooms r ON r.id = m.room_id LEFT JOIN roles ro ON ro.id = m.role_id
             WHERE m.id = ?1",
            [member_id],
            |r| {
                Ok(JobRow {
                    member_id: r.get(0)?,
                    room_id: r.get(1)?,
                    room_code: r.get(2)?,
                    flow: r.get(3)?,
                    master_member_id: r.get(4)?,
                    key: r.get(5)?,
                    label: r.get(6)?,
                    role_name: r.get(7)?,
                    template_id: r.get(8)?,
                    app: r.get(9)?,
                    model: r.get(10)?,
                    effort: r.get(11)?,
                    session: r.get(12)?,
                    folder: r.get::<_, Option<String>>(13)?.unwrap_or_default(),
                    mode: r.get(14)?,
                    status: r.get(15)?,
                    role_can_write: r.get(16)?,
                    permission_mode: r.get(17)?,
                })
            },
        )
        .optional()?
        .filter(|row| row.status != "removed"))
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct RoleView {
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) icon: String,
    pub(crate) color: Option<String>,
    pub(crate) template: Option<String>,
    pub(crate) instructions: String,
    pub(crate) edited: bool,
}

impl Hub {
    /// The roles.
    pub(crate) fn roles(&self) -> Result<Vec<RoleView>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, name, icon, color, template_id, instructions, edited FROM roles ORDER BY id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(RoleView {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    icon: r.get(2)?,
                    color: r.get(3)?,
                    template: r.get(4)?,
                    instructions: r.get(5)?,
                    edited: r.get::<_, i64>(6)? != 0,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// New role. The name is unmatched, there is no way mark (to call by @Name).
    pub(crate) fn create_role(&self, name: &str, instructions: &str) -> Result<i64> {
        let name = name.trim();
        if name.is_empty() || name.contains(char::is_whitespace) || name.chars().count() > 30 {
            bail!("Role names must be 1 to 30 characters long with no spaces");
        }
        if instructions.trim().is_empty() {
            bail!("A role must have instructions");
        }
        let conn = self.conn();
        let master: Option<String> = conn
            .query_row(
                "SELECT name FROM roles WHERE template_id = ?1",
                [MASTER_TEMPLATE],
                |r| r.get(0),
            )
            .optional()?;
        if master.is_some_and(|m| crate::text::same_name(name, &m)) {
            bail!("already exists vai {name}");
        }
        conn.execute(
            "INSERT INTO roles(name, icon, color, template_id, instructions, edited) VALUES (?1, 'user', NULL, NULL, ?2, 1)",
            params![name, instructions.trim()],
        )
        .map_err(|e| if e.to_string().contains("UNIQUE") { anyhow::anyhow!("already exists vai {name}") } else { e.into() })?;
        Ok(conn.last_insert_rowid())
    }

    /// Agent receives a new copy of the next turn's context pack.
    pub(crate) fn update_role(&self, id: i64, instructions: &str) -> Result<()> {
        if instructions.trim().is_empty() {
            bail!("A role must have instructions");
        }
        let n = self.conn().execute(
            "UPDATE roles SET instructions = ?2, edited = 1 WHERE id = ?1",
            params![id, instructions.trim()],
        )?;
        if n == 0 {
            bail!("Role #{id} does not exist");
        }
        Ok(())
    }
}

/// An additional Strix agent opens into the `rid` room.
fn insert_launched_agent(
    conn: &rusqlite::Connection,
    rid: i64,
    provider: Provider,
    role: &str,
    model: Option<&str>,
    effort: Option<&str>,
) -> Result<i64> {
    let folder: Option<String> = conn.query_row(
        "SELECT p.folder FROM rooms r JOIN projects p ON p.id = r.project_id WHERE r.id = ?1",
        [rid],
        |r| r.get(0),
    )?;
    let Some(folder) = folder else {
        bail!("Choose a project folder before launching an agent");
    };
    let role_id: i64 = conn
        .query_row("SELECT id FROM roles WHERE name = ?1", [role.trim()], |r| {
            r.get(0)
        })
        .optional()?
        .ok_or_else(|| anyhow::anyhow!("Role {role} does not exist"))?;
    check_single_master(conn, rid, role_id, None)?;
    let app = provider.app();
    let n: i64 = conn.query_row(
        "SELECT count(*) FROM members WHERE room_id=?1 AND app=?2",
        params![rid, app],
        |r| r.get(0),
    )?;
    let label = format!("{} {}", crate::hub::app_display(app), n + 1);
    let key = format!("mk_{}", random_code(10));
    // Claude Code receives the session id he has set (UUID); CLI Antigravity is self-created, read at the first turn.
    let session = initial_cli_session(provider);
    conn.execute(
        "INSERT INTO members(id, room_id, app, label, model, effort, folder, session_key, role_id, launched_by_hub, wake_mode, status, last_seen_at, summary_seen_version, cli_session_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, 'resume', 'waiting', unixepoch(), -1, ?10)",
        params![next_id(conn, "members")?, rid, app, label, model, effort, folder, key, role_id, session],
    )?;
    let id = conn.last_insert_rowid();
    let detail = [
        Some(role.trim().to_string()),
        model.map(String::from),
        effort.map(String::from),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(", ");
    insert_event(conn, rid, &format!("Strix launched {label} ({detail})."))?;
    Ok(id)
}
