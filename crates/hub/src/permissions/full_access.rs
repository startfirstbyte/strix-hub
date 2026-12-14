use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use tokio_util::sync::CancellationToken;

use crate::{
    agents::AgentJob,
    hub::{Hub, RoomInfo, insert_event, member_by_id, room_id},
    permissions::RoomPermissionMode,
};

pub(crate) struct FullAccessGrant {
    member_id: i64,
    session: Option<String>,
    turn: Option<CancellationToken>,
}

impl Drop for FullAccessGrant {
    fn drop(&mut self) {
        if let Some(turn) = &self.turn {
            turn.cancel();
        }
    }
}

pub(crate) struct FullAccessState {
    pub(crate) full_access_member_id: Option<i64>,
    pub(crate) full_access_eligible_member_ids: Vec<i64>,
}

impl Hub {
    /// Set once by the process that owns the Hub (the desktop app).
    pub fn set_owner_key(&self, key: &str) {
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
        let eligible = eligible_sessions(&conn, room.id)?;
        let grants = self.full_access_grants.lock().expect("full access");
        let full_access_member_id = grants.get(&room.id).and_then(|grant| {
            eligible
                .iter()
                .any(|(id, session)| *id == grant.member_id && *session == grant.session)
                .then_some(grant.member_id)
        });
        Ok((
            room,
            FullAccessState {
                full_access_member_id,
                full_access_eligible_member_ids: eligible.into_iter().map(|(id, _)| id).collect(),
            },
        ))
    }

    pub(crate) fn grant_full_access(&self, code: &str, member_id: i64) -> Result<()> {
        let conn = self.conn();
        let room = room_id(&conn, code)?;
        let (_, session) = eligible_sessions(&conn, room)?
            .into_iter()
            .find(|(id, _)| *id == member_id)
            .context("Select an eligible writer in an open room outside Plan. Restart an isolated Antigravity session first.")?;
        let mut grants = self.full_access_grants.lock().expect("full access");
        if grants
            .get(&room)
            .is_some_and(|grant| grant.member_id == member_id && grant.session == session)
        {
            return Ok(());
        }
        let label = member_by_id(&conn, member_id)?.label;
        insert_event(
            &conn,
            room,
            &format!("Full access confirmed for {label}'s session."),
        )?;
        grants.insert(
            room,
            FullAccessGrant {
                member_id,
                session,
                turn: None,
            },
        );
        Ok(())
    }

    pub(crate) fn revoke_room_full_access(&self, room_id: i64) {
        self.full_access_grants
            .lock()
            .expect("full access")
            .remove(&room_id);
    }

    pub(crate) fn clear_full_access(&self, code: &str) -> Result<Option<RoomPermissionMode>> {
        let conn = self.conn();
        let room = Self::room_info_in(&conn, code)?;
        self.revoke_room_full_access(room.id);
        Ok(room.permission_mode)
    }

    pub(crate) fn revoke_member_full_access(&self, member_id: i64) {
        self.full_access_grants
            .lock()
            .expect("full access")
            .retain(|_, grant| grant.member_id != member_id);
    }

    pub(crate) fn revoke_ineligible_full_access(
        &self,
        conn: &Connection,
        room_id: i64,
    ) -> Result<()> {
        let mut grants = self.full_access_grants.lock().expect("full access");
        let Some(grant) = grants.get(&room_id) else {
            return Ok(());
        };
        let sessions = eligible_sessions(conn, room_id);
        let eligible = sessions.as_ref().is_ok_and(|sessions| {
            sessions
                .iter()
                .any(|(id, session)| *id == grant.member_id && *session == grant.session)
        });
        if !eligible {
            grants.remove(&room_id);
        }
        sessions.map(|_| ())
    }

    /// Job and mode changes are serialized on the database lock held by the caller.
    pub(crate) fn begin_full_access_turn(
        &self,
        job: &AgentJob,
        permanent_writer: bool,
        cancel: &CancellationToken,
    ) -> bool {
        let mut grants = self.full_access_grants.lock().expect("full access");
        let Some(grant) = grants
            .get_mut(&job.room_id)
            .filter(|grant| grant.member_id == job.member_id)
        else {
            return false;
        };
        if !permanent_writer || grant.session != job.session {
            grants.remove(&job.room_id);
            return false;
        }
        if cancel.is_cancelled() {
            return false;
        }
        grant.turn = Some(cancel.clone());
        true
    }

    pub(crate) fn record_full_access_session(&self, member_id: i64, session: &str) {
        self.full_access_grants
            .lock()
            .expect("full access")
            .retain(|_, grant| {
                if grant.member_id != member_id || grant.session.as_deref() == Some(session) {
                    return true;
                }
                // A confirmed fresh session is bound to the identity returned by its first turn,
                // including a turn that was already running when the user confirmed.
                if grant.session.is_none()
                    && grant.turn.as_ref().is_none_or(|turn| !turn.is_cancelled())
                {
                    grant.session = Some(session.to_owned());
                    return true;
                }
                false
            });
    }

    pub(crate) fn finish_full_access_turn(&self, job: &AgentJob, successful: bool) {
        if job.permission_mode != Some(RoomPermissionMode::FullAccess) {
            return;
        }
        let mut grants = self.full_access_grants.lock().expect("full access");
        if let Some(grant) = grants.get_mut(&job.room_id)
            && grant.member_id == job.member_id
            && grant.turn.take().is_some()
            && (!successful || grant.session.is_none())
        {
            grants.remove(&job.room_id);
        }
    }

    pub(crate) fn with_full_access_turn<T>(
        &self,
        job: &AgentJob,
        launch: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let grants = self.full_access_grants.lock().expect("full access");
        ensure!(
            grants
                .get(&job.room_id)
                .is_some_and(|grant| grant.member_id == job.member_id
                    && grant.session == job.session
                    && grant.turn.as_ref().is_some_and(|turn| !turn.is_cancelled())),
            "Full access was revoked before the provider could start"
        );
        launch()
    }
}

fn eligible_sessions(conn: &Connection, room_id: i64) -> Result<Vec<(i64, Option<String>)>> {
    let mut stmt = conn.prepare(
        "SELECT m.id, m.cli_session_id
         FROM members m JOIN rooms r ON r.id = m.room_id
         WHERE r.id = ?1 AND r.status = 'open' AND r.permission_mode IS NOT 'plan'
           AND m.launched_by_hub = 1 AND m.observer = 0 AND m.status <> 'removed'
           AND (m.cli_session_id IS NULL OR m.cli_session_id NOT LIKE 'isolated:%')
           AND CASE WHEN r.flow = 'labels' THEN EXISTS(
             SELECT 1 FROM member_labels ml JOIN labels l ON l.id = ml.label_id
             WHERE ml.member_id = m.id AND l.writes_code = 1
           ) ELSE r.writer_member_id IS NULL OR r.writer_member_id = m.id END
         ORDER BY m.id",
    )?;
    Ok(stmt
        .query_map(params![room_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}
