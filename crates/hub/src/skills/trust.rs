//! Skill scripts the user always allows in a project.
//!
//! A trust names the project, the skill, the script name and the SHA-256 of its text. The name is
//! part of the key because its extension picks the interpreter. An edit that changes or removes the
//! script deletes the trust, so a script changed and later changed back asks again. Only an
//! "Always allow" answer to the card of a run adds one (see the `run` module), and only the user
//! revokes it.

use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use super::scripts::SkillScriptMeta;
use super::{LOG_TARGET, SkillNotFound, detail_in};
use crate::hub::Hub;

/// One script the user always allows in one project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct SkillScriptTrust {
    pub id: i64,
    pub project_id: i64,
    pub project_name: String,
    pub script_name: String,
    pub sha256: String,
    /// When the user allowed it, in Unix seconds.
    pub created_at: i64,
}

/// Whether the project of `room_id` always allows this script of the skill. A room without a
/// project trusts nothing.
pub(super) fn is_trusted(
    conn: &Connection,
    room_id: i64,
    skill_id: i64,
    script: &SkillScriptMeta,
) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM skill_script_trusts t
         JOIN rooms rm ON rm.project_id = t.project_id
         WHERE rm.id = ?1 AND t.skill_id = ?2 AND t.script_name = ?3 AND t.sha256 = ?4)",
        params![room_id, skill_id, script.name, script.sha256],
        |row| row.get(0),
    )?)
}

/// Always allow this script in the project of `room_id`. Returns whether a trust was added.
///
/// Adds nothing when the current revision of the skill no longer has a script with this name and
/// hash, so an edit made while the card waited cannot leave a trust the list does not show.
pub(super) fn add(
    conn: &Connection,
    room_id: i64,
    skill_id: i64,
    script: &SkillScriptMeta,
) -> Result<bool> {
    let added = conn.execute(
        "INSERT INTO skill_script_trusts(project_id, skill_id, script_name, sha256)
         SELECT rm.project_id, ?2, ?3, ?4 FROM rooms rm
         WHERE rm.id = ?1 AND rm.project_id IS NOT NULL
           AND EXISTS(SELECT 1 FROM skills s
                      JOIN skill_revision_files f ON f.revision_id = s.current_revision_id
                      WHERE s.id = ?2 AND f.kind = 'script' AND f.name = ?3 AND f.sha256 = ?4)
         ON CONFLICT DO NOTHING",
        params![room_id, skill_id, script.name, script.sha256],
    )?;
    Ok(added > 0)
}

/// Delete the trusts of scripts that the current revision of the skill no longer has, unchanged and
/// under the same name. Returns how many were deleted. The caller holds the transaction that moved
/// the revision.
pub(super) fn prune(conn: &Connection, skill_id: i64) -> Result<usize> {
    Ok(conn.execute(
        "DELETE FROM skill_script_trusts AS t WHERE t.skill_id = ?1
           AND NOT EXISTS(SELECT 1 FROM skills s
                          JOIN skill_revision_files f ON f.revision_id = s.current_revision_id
                          WHERE s.id = t.skill_id AND f.kind = 'script'
                            AND f.name = t.script_name AND f.sha256 = t.sha256)",
        [skill_id],
    )?)
}

impl Hub {
    /// The projects that always allow a script of this skill, by script name and project name.
    ///
    /// Fails with `SkillNotFound` for an unknown skill.
    pub(crate) fn skill_script_trusts(&self, skill_id: i64) -> Result<Vec<SkillScriptTrust>> {
        let conn = self.conn();
        detail_in(&conn, skill_id)?;
        let mut stmt = conn.prepare(
            "SELECT t.id, t.project_id, p.name, t.script_name, t.sha256, t.created_at
             FROM skill_script_trusts t JOIN projects p ON p.id = t.project_id
             WHERE t.skill_id = ?1 ORDER BY t.script_name, p.name, t.id",
        )?;
        let trusts = stmt
            .query_map([skill_id], |row| {
                Ok(SkillScriptTrust {
                    id: row.get(0)?,
                    project_id: row.get(1)?,
                    project_name: row.get(2)?,
                    script_name: row.get(3)?,
                    sha256: row.get(4)?,
                    created_at: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(trusts)
    }

    /// Ask again before the next run of a script the user always allowed.
    ///
    /// Fails with `SkillNotFound` for an unknown id.
    pub(crate) fn revoke_skill_script_trust(&self, id: i64) -> Result<()> {
        let revoked: Option<(i64, i64)> = self
            .conn()
            .query_row(
                "DELETE FROM skill_script_trusts WHERE id = ?1 RETURNING project_id, skill_id",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (project, skill) = revoked.ok_or(SkillNotFound {
            subject: "Skill script trust",
            id,
        })?;
        tracing::info!(target: LOG_TARGET, trust = id, project, skill, "Skill script trust revoked");
        Ok(())
    }
}
