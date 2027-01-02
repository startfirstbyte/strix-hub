use super::{AGENT_BATCH_SECS, AgentJob, Provider, initial_cli_session, normalize_provider_opts};
use crate::hub::MemberStatus;
use crate::hub::{Hub, insert_event, next_id, random_code};
use crate::permissions::RoomPermissionMode;
use crate::tasks::{WaitReason, record_member_wait};
use anyhow::{Result, bail};
use rusqlite::{OptionalExtension, params};
use std::path::PathBuf;

impl Hub {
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
        let (rid, folder, master_member_id): (i64, Option<String>, Option<i64>) = conn
            .query_row(
                "SELECT r.id, COALESCE(r.folder, p.folder), r.master_member_id
                 FROM rooms r LEFT JOIN projects p ON p.id = r.project_id
                 WHERE r.code = ?1",
                [code],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or_else(|| anyhow::anyhow!("Room {code} does not exist"))?;
        let Some(folder) = folder.filter(|f| !f.trim().is_empty()) else {
            bail!("Choose a project folder before launching an agent");
        };
        self.ensure_room_scratch(&conn, rid)?;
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
            "INSERT INTO members(id, room_id, app, label, model, effort, folder, session_key, launched_by_hub, status, last_seen_at, summary_seen_version, cli_session_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, 'waiting', unixepoch(), -1, ?9)",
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

    /// Just for testing: launch an agent for `provider` that holds the labels named in `labels`.
    /// The first agent of a room becomes its Master.
    #[cfg(any(test, feature = "test-util"))]
    #[doc(hidden)]
    pub fn launch_test_agent(
        &self,
        code: &str,
        provider: Provider,
        labels: &[&str],
    ) -> Result<i64> {
        let label_ids = {
            let conn = self.conn();
            labels
                .iter()
                .map(|name| {
                    conn.query_row("SELECT id FROM labels WHERE name = ?1", [name], |r| {
                        r.get(0)
                    })
                    .map_err(|e| anyhow::anyhow!("Label {name}: {e}"))
                })
                .collect::<Result<Vec<i64>>>()?
        };
        self.launch_labels_agent(code, provider, &label_ids, None, None)
    }

    /// Strix-launched agents with a wake message that is due, the longest waiting first so a busy
    /// member cannot keep taking the free slot.
    pub fn agents_with_work(&self) -> Result<Vec<i64>> {
        self.agents_with_work_after(AGENT_BATCH_SECS)
    }

    /// Like `agents_with_work`, with another agent's cluster number being `batch_secs`.
    pub(crate) fn agents_with_work_after(&self, batch_secs: i64) -> Result<Vec<i64>> {
        let conn = self.conn();
        let mut stmt = conn.prepare_cached(
            "SELECT m.id FROM members m JOIN inbox i ON i.member_id = m.id
             JOIN messages msg ON msg.id = i.message_id
             JOIN rooms r ON r.id = m.room_id
             WHERE m.launched_by_hub = 1 AND m.app IN ('claude_code','antigravity','gemini_cli','codex')
               AND m.status IN ('waiting','offline') AND r.status = 'open'
               AND i.wake = 1 AND i.delivered_at IS NULL
               AND (msg.member_id IS NULL OR msg.created_at <= unixepoch() - ?1)
               AND (m.wake_after IS NULL OR m.wake_after <= unixepoch())
               AND (m.quota_until IS NULL OR m.quota_until <= unixepoch())
             GROUP BY m.id ORDER BY min(msg.id)",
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

    #[cfg(test)]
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
        // Only the table: listing the servers would read the OS credential store.
        let mcp_tools = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM mcp_servers WHERE enabled = 1 AND (NOT ?1 OR shared = 1))",
            [row.is_general],
            |r| r.get(0),
        )?;
        Ok(Some(AgentJob {
            member_id: row.member_id,
            room_id: row.room_id,
            room_code: row.room_code,
            key: row.key,
            label: row.label,
            labels,
            is_master,
            provider,
            model: row.model,
            effort: row.effort,
            session: row.session,
            folder: PathBuf::from(row.folder),
            protected_folder: row.protected_folder.map(PathBuf::from),
            mode: row.mode,
            permission_mode: row.permission_mode,
            turn_access: None,
            can_write,
            can_request_write: false,
            turn_rules: Vec::new(),
            handoff_due: false,
            claude_rules: Vec::new(),
            is_general: row.is_general,
            mcp_tools,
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
    master_member_id: Option<i64>,
    key: String,
    label: String,
    app: String,
    model: Option<String>,
    effort: Option<String>,
    session: Option<String>,
    folder: String,
    mode: String,
    status: MemberStatus,
    permission_mode: Option<RoomPermissionMode>,
    protected_folder: Option<String>,
    is_general: bool,
}

/// Read the stored settings of a member who is still in the room.
fn load_job_row(conn: &rusqlite::Connection, member_id: i64) -> Result<Option<JobRow>> {
    Ok(conn
        .query_row(
            "SELECT m.id, r.id, r.code, r.master_member_id, m.session_key, m.label,
                    m.app, m.model, m.effort, m.cli_session_id,
                    m.folder, r.mode, m.status, r.permission_mode,
                    CASE WHEN r.worktree IS NOT NULL THEN p.folder END,
                    r.project_id IS NULL AND r.folder IS NOT NULL
             FROM members m JOIN rooms r ON r.id = m.room_id
             LEFT JOIN projects p ON p.id = r.project_id
             WHERE m.id = ?1",
            [member_id],
            |r| {
                Ok(JobRow {
                    member_id: r.get(0)?,
                    room_id: r.get(1)?,
                    room_code: r.get(2)?,
                    master_member_id: r.get(3)?,
                    key: r.get(4)?,
                    label: r.get(5)?,
                    app: r.get(6)?,
                    model: r.get(7)?,
                    effort: r.get(8)?,
                    session: r.get(9)?,
                    folder: r.get::<_, Option<String>>(10)?.unwrap_or_default(),
                    mode: r.get(11)?,
                    status: r.get(12)?,
                    permission_mode: r.get(13)?,
                    protected_folder: r.get(14)?,
                    is_general: r.get(15)?,
                })
            },
        )
        .optional()?
        .filter(|row| row.status != MemberStatus::Removed))
}
