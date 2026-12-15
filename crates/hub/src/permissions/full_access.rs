use std::collections::HashMap;

use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use tokio_util::sync::CancellationToken;

use crate::{
    agents::AgentJob,
    hub::{Hub, RoomInfo, insert_event, room_id},
    permissions::RoomPermissionMode,
};

pub(crate) struct FullAccessGrant {
    turns: HashMap<i64, CancellationToken>,
}

impl Drop for FullAccessGrant {
    fn drop(&mut self) {
        for turn in self.turns.values() {
            turn.cancel();
        }
    }
}

pub(crate) struct FullAccessState {
    pub(crate) active: bool,
    pub(crate) eligible_member_ids: Vec<i64>,
}

impl Hub {
    /// Set once by the process that owns the Hub (the desktop app).
    pub fn set_owner_key(&self, key: &str) {
        // A later caller must keep the original owner key.
        let _ = self.owner_key_hash.set(crate::transport::auth::hash(key));
    }

    pub(crate) fn is_owner_key(&self, key: &str) -> bool {
        self.owner_key_hash
            .get()
            .is_some_and(|hash| *hash == crate::transport::auth::hash(key))
    }

    pub(crate) fn room_full_access_state(&self, code: &str) -> Result<(RoomInfo, FullAccessState)> {
        let conn = self.conn();
        let room = Self::room_info_in(&conn, code)?;
        let eligible = eligible_writers(&conn, room.id)?;
        let grants = crate::lock_or_recover(&self.full_access_grants, "full_access_grants");
        let active = !eligible.is_empty() && grants.contains_key(&room.id);
        Ok((
            room,
            FullAccessState {
                active,
                eligible_member_ids: eligible,
            },
        ))
    }

    pub(crate) fn grant_full_access(&self, code: &str) -> Result<()> {
        let conn = self.conn();
        let room = room_id(&conn, code)?;
        let eligible = eligible_writers(&conn, room)?;
        ensure!(
            !eligible.is_empty(),
            "At least one eligible writer is required in an open room. Restart an isolated Antigravity session first."
        );
        let mut grants = crate::lock_or_recover(&self.full_access_grants, "full_access_grants");
        if grants.contains_key(&room) {
            return Ok(());
        }
        insert_event(
            &conn,
            room,
            "Full access confirmed for all eligible writers in this room.",
        )?;
        grants.insert(
            room,
            FullAccessGrant {
                turns: HashMap::new(),
            },
        );
        Ok(())
    }

    pub(crate) fn revoke_room_full_access(&self, room_id: i64) {
        crate::lock_or_recover(&self.full_access_grants, "full_access_grants").remove(&room_id);
    }

    pub(crate) fn clear_full_access(&self, code: &str) -> Result<Option<RoomPermissionMode>> {
        let conn = self.conn();
        let room = Self::room_info_in(&conn, code)?;
        self.revoke_room_full_access(room.id);
        Ok(room.permission_mode)
    }

    /// Cancels only this member's running Full access turn without revoking the room grant.
    pub(crate) fn revoke_member_full_access(&self, member_id: i64) {
        let mut grants = crate::lock_or_recover(&self.full_access_grants, "full_access_grants");
        for grant in grants.values_mut() {
            if let Some(turn) = grant.turns.remove(&member_id) {
                turn.cancel();
            }
        }
    }

    pub(crate) fn revoke_ineligible_full_access(
        &self,
        conn: &Connection,
        room_id: i64,
    ) -> Result<()> {
        let mut grants = crate::lock_or_recover(&self.full_access_grants, "full_access_grants");
        let Some(grant) = grants.get_mut(&room_id) else {
            return Ok(());
        };
        let eligible = eligible_writers(conn, room_id)?;
        if eligible.is_empty() {
            grants.remove(&room_id);
            return Ok(());
        }
        grant.turns.retain(|member_id, turn| {
            if eligible.contains(member_id) {
                true
            } else {
                turn.cancel();
                false
            }
        });
        Ok(())
    }

    /// Job and mode changes are serialized on the database lock held by the caller.
    pub(crate) fn begin_full_access_turn(
        &self,
        job: &AgentJob,
        permanent_writer: bool,
        cancel: &CancellationToken,
    ) -> bool {
        let mut grants = crate::lock_or_recover(&self.full_access_grants, "full_access_grants");
        let Some(grant) = grants.get_mut(&job.room_id) else {
            return false;
        };
        let isolated = job
            .session
            .as_deref()
            .is_some_and(|session| session.starts_with("isolated:"));
        if !permanent_writer || isolated || cancel.is_cancelled() {
            return false;
        }
        grant.turns.insert(job.member_id, cancel.clone());
        true
    }

    pub(crate) fn finish_full_access_turn(&self, job: &AgentJob) {
        if job.permission_mode != Some(RoomPermissionMode::FullAccess) {
            return;
        }
        let mut grants = crate::lock_or_recover(&self.full_access_grants, "full_access_grants");
        if let Some(grant) = grants.get_mut(&job.room_id) {
            grant.turns.remove(&job.member_id);
        }
    }

    pub(crate) fn with_full_access_turn<T>(
        &self,
        job: &AgentJob,
        launch: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let grants = crate::lock_or_recover(&self.full_access_grants, "full_access_grants");
        ensure!(
            grants.get(&job.room_id).is_some_and(|grant| {
                grant
                    .turns
                    .get(&job.member_id)
                    .is_some_and(|turn| !turn.is_cancelled())
            }),
            "Full access was revoked before the provider could start"
        );
        launch()
    }
}

fn eligible_writers(conn: &Connection, room_id: i64) -> Result<Vec<i64>> {
    let mut stmt = conn.prepare(
        "SELECT m.id
         FROM members m JOIN rooms r ON r.id = m.room_id
         WHERE r.id = ?1 AND r.status = 'open'
           AND m.launched_by_hub = 1 AND m.observer = 0 AND m.status <> 'removed'
           AND (m.cli_session_id IS NULL OR m.cli_session_id NOT LIKE 'isolated:%')
           AND CASE WHEN r.flow = 'labels' THEN EXISTS(
             SELECT 1 FROM member_labels ml JOIN labels l ON l.id = ml.label_id
             WHERE ml.member_id = m.id AND l.writes_code = 1
           ) ELSE r.writer_member_id IS NULL OR r.writer_member_id = m.id END
         ORDER BY m.id",
    )?;
    Ok(stmt
        .query_map(params![room_id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}
