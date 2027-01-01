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

impl FullAccessState {
    /// The mode the room's next write turn takes. An active grant counts as Full access.
    pub(crate) fn mode_of(&self, room: &RoomInfo) -> Option<RoomPermissionMode> {
        if self.active {
            Some(RoomPermissionMode::FullAccess)
        } else {
            room.permission_mode
        }
    }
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

    #[cfg(test)]
    pub(crate) fn room_full_access_state(&self, code: &str) -> Result<(RoomInfo, FullAccessState)> {
        let (mut room, state) = {
            let conn = self.conn();
            self.room_full_access_state_in(&conn, code)?
        };
        room.check_folder_missing();
        Ok((room, state))
    }

    /// Reads room metadata and full-access eligibility under the caller's connection lock.
    /// Call `room.check_folder_missing()` after releasing `conn`.
    pub(crate) fn room_full_access_state_in(
        &self,
        conn: &Connection,
        code: &str,
    ) -> Result<(RoomInfo, FullAccessState)> {
        let room = Self::room_info_in(conn, code)?;
        let eligible = eligible_writers(conn, room.id)?;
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
            "At least one eligible writer is required in an open room."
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

    /// Whether the member's running turn still holds the room's Full access grant.
    pub(crate) fn holds_full_access(&self, room_id: i64, member_id: i64) -> bool {
        crate::lock_or_recover(&self.full_access_grants, "full_access_grants")
            .get(&room_id)
            .and_then(|grant| grant.turns.get(&member_id))
            .is_some_and(|turn| !turn.is_cancelled())
    }

    /// What `begin_full_access_turn` records, without building a turn job.
    #[cfg(test)]
    pub(crate) fn hold_test_full_access(
        &self,
        room_id: i64,
        member_id: i64,
        cancel: CancellationToken,
    ) {
        crate::lock_or_recover(&self.full_access_grants, "full_access_grants")
            .get_mut(&room_id)
            .expect("Full access was not granted")
            .turns
            .insert(member_id, cancel);
    }

    pub(crate) fn revoke_room_full_access(&self, room_id: i64) {
        crate::lock_or_recover(&self.full_access_grants, "full_access_grants").remove(&room_id);
    }

    /// End the room grant when no eligible writer is left, so a writer added later needs a new
    /// confirmation. Eligibility follows membership, not labels. Call it after the commit that
    /// removed a member, still holding its connection lock.
    pub(crate) fn end_full_access_without_writers(
        &self,
        conn: &Connection,
        room_id: i64,
    ) -> Result<()> {
        if !eligible_writers(conn, room_id)?.is_empty() {
            return Ok(());
        }
        let ended = crate::lock_or_recover(&self.full_access_grants, "full_access_grants")
            .remove(&room_id)
            .is_some();
        if ended {
            tracing::info!(target: super::LOG_TARGET, room = room_id, "Full access ended without eligible writers");
            insert_event(
                conn,
                room_id,
                "Full access ended because the last eligible writer left the room. Confirm it again to use it with a new writer.",
            )?;
        }
        Ok(())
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

    /// Job and mode changes are serialized on the database lock held by the caller.
    pub(crate) fn begin_full_access_turn(
        &self,
        job: &AgentJob,
        cancel: &CancellationToken,
    ) -> bool {
        let mut grants = crate::lock_or_recover(&self.full_access_grants, "full_access_grants");
        let Some(grant) = grants.get_mut(&job.room_id) else {
            return false;
        };
        if !job.can_write || cancel.is_cancelled() {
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
           AND m.launched_by_hub = 1 AND m.status <> 'removed'
         ORDER BY m.id",
    )?;
    Ok(stmt
        .query_map(params![room_id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}
