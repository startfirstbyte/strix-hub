use super::{PermissionRuleView, Revoked, TurnRule, notify_decision, provider_of, rules_text};
use crate::hub::{Hub, member_by_id};
use anyhow::{Result, anyhow};
use rusqlite::{Connection, OptionalExtension, params};

/// "Always" rules of the room's project for `provider`, project-wide or for the agent's role.
pub(super) fn always_rules(
    conn: &Connection,
    room_id: i64,
    provider: &str,
    role_id: Option<i64>,
) -> Result<Vec<String>> {
    Ok(conn
        .prepare(
            "SELECT pr.rule FROM permission_rules pr JOIN rooms rm ON rm.project_id = pr.project_id
             WHERE rm.id = ?1 AND pr.provider = ?2 AND pr.scope = 'always'
               AND (pr.role_id IS NULL OR pr.role_id = ?3)",
        )?
        .query_map(params![room_id, provider, role_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

impl Hub {
    /// The "always allow" rule is still in effect.
    pub(crate) fn permission_rules(&self, project_id: i64) -> Result<Vec<PermissionRuleView>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT pr.id, pr.project_id, pr.provider, pr.rule, pr.scope, pr.member_id, pr.preexisting, pr.created_at,
                    pr.role_id, ro.name
             FROM permission_rules pr LEFT JOIN roles ro ON ro.id = pr.role_id
             WHERE pr.project_id=?1 AND pr.scope='always' ORDER BY pr.id",
        )?;
        let rows = stmt
            .query_map([project_id], |r| {
                Ok(PermissionRuleView {
                    id: r.get(0)?,
                    project_id: r.get(1)?,
                    provider: r.get(2)?,
                    rule: r.get(3)?,
                    scope: r.get(4)?,
                    member_id: r.get(5)?,
                    preexisting: r.get::<_, i64>(6)? != 0,
                    created_at: r.get(7)?,
                    role_id: r.get(8)?,
                    role: r.get(9)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// `written` is only true when this rule is still in place
    /// In the Antigravity file and no other line needs to hold it, so the call center can remove it from the file.
    pub(crate) fn revoke_rule(&self, id: i64) -> Result<Revoked> {
        let conn = self.conn();
        let tx = conn.unchecked_transaction()?;
        let (provider, rule, preexisting, written): (String, String, bool, bool) = tx
            .query_row(
                "SELECT provider, rule, preexisting, written FROM permission_rules WHERE id=?1",
                [id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get::<_, i64>(2)? != 0,
                        r.get::<_, i64>(3)? != 0,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| anyhow!("Permission rule #{id} does not exist"))?;
        tx.execute("DELETE FROM permission_rules WHERE id=?1", [id])?;
        // Another line of the same rule also uses files (recorded or available): do not remove from files.
        let shared: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM permission_rules WHERE provider=?1 AND rule=?2 AND (written=1 OR preexisting=1))",
            params![provider, rule],
            |r| r.get(0),
        )?;
        tx.commit()?;
        Ok(Revoked {
            provider,
            rule,
            preexisting,
            written: written && !shared,
        })
    }

    /// Rules for the agent's next turn: the "always" rule of that room project according to the provider
    /// of the agent (both the project, or in the proper role the agent is holding), plus the "once" rule has not yet
    /// I'm using the right agent.
    pub(crate) fn turn_rules(&self, member_id: i64) -> Result<Vec<TurnRule>> {
        let conn = self.conn();
        let (provider, project, role): (String, Option<i64>, Option<i64>) = conn
            .query_row(
                "SELECT m.app, r.project_id, m.role_id FROM members m JOIN rooms r ON r.id = m.room_id WHERE m.id=?1",
                [member_id],
                |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or_else(|| anyhow!("Member {member_id} does not exist"))?;
        let provider = provider_of(&provider);
        let mut stmt = conn.prepare(
            "SELECT id, provider, rule, scope, preexisting, written FROM permission_rules
             WHERE provider = ?1
               AND ((scope = 'always' AND project_id = ?2 AND (role_id IS NULL OR role_id = ?4))
                    OR (scope = 'once' AND used = 0 AND member_id = ?3))
             ORDER BY id",
        )?;
        let rows = stmt
            .query_map(params![provider, project, member_id, role], |r| {
                Ok(TurnRule {
                    id: r.get(0)?,
                    provider: r.get(1)?,
                    rule: r.get(2)?,
                    scope: r.get(3)?,
                    preexisting: r.get::<_, i64>(4)? != 0,
                    written: r.get::<_, i64>(5)? != 0,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// Take it right before you read the rule for the turn, so that the next turn
    /// know which rules are issued during the turn (`notify_rules_granted_mid_turn`).
    pub(crate) fn max_rule_id(&self) -> Result<i64> {
        Ok(self.conn().query_row(
            "SELECT COALESCE(max(id), 0) FROM permission_rules",
            [],
            |r| r.get(0),
        )?)
    }

    /// After a turn: rule of assignment for the agent (id > `after`) which the turn does not carry (`loaded`)
    /// If the agent has read the "Authorized" message in the middle of the turn,hub_read
    /// And then there's no message that calls the next time, sends a new message to call.
    /// If you wake up before delivery, the next turn is already there, no more shipping.
    pub(crate) fn notify_rules_granted_mid_turn(
        &self,
        member_id: i64,
        after: i64,
        loaded: &[i64],
    ) -> Result<bool> {
        let conn = self.conn();
        let rows: Vec<(i64, String, i64)> = conn
            .prepare(
                "SELECT pr.id, pr.rule, q.id FROM permission_rules pr
                 JOIN permission_requests q ON q.id = pr.created_from_request
                 WHERE q.member_id = ?1 AND pr.id > ?2 AND (pr.scope = 'always' OR pr.used = 0)
                 ORDER BY pr.id",
            )?
            .query_map(params![member_id, after], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        // The right to pay for the waiting turn is used.
        let in_turn: Vec<i64> = {
            let mut answered = self.answered_in_turn.lock().expect("answered_in_turn");
            rows.iter()
                .map(|(_, _, q)| *q)
                .filter(|q| answered.remove(q))
                .collect()
        };
        let missed_task = rows
            .iter()
            .find(|(id, _, q)| !loaded.contains(id) && !in_turn.contains(q))
            .map(|row| row.2);
        let missed: Vec<String> = rows
            .into_iter()
            .filter(|(id, _, q)| !loaded.contains(id) && !in_turn.contains(q))
            .map(|(_, rule, _)| rule)
            .collect();
        if missed.is_empty() {
            return Ok(false);
        }
        let waiting: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM inbox WHERE member_id=?1 AND wake=1 AND delivered_at IS NULL)",
            [member_id],
            |r| r.get(0),
        )?;
        if waiting {
            return Ok(false);
        }
        let m = member_by_id(&conn, member_id)?;
        notify_decision(
            &conn,
            missed_task.expect("nonempty missed grants"),
            m.room_id,
            member_id,
            &format!(
                "Permission for `{}` was granted during the previous turn and is now active: retry the blocked step.",
                rules_text(&missed)
            ),
        )?;
        Ok(true)
    }

    /// Mark the one-time rule.
    pub(crate) fn mark_once_used(&self, ids: &[i64]) -> Result<()> {
        let conn = self.conn();
        for id in ids {
            conn.execute(
                "UPDATE permission_rules SET used=1 WHERE id=?1 AND scope='once'",
                [id],
            )?;
        }
        Ok(())
    }

    /// Recognition of the Antigravity rule has been recorded in (or removed from) `settings.json`.
    /// `preexisting`: `Some(true)` when the rule was available before the Strix recording.
    pub(crate) fn set_rule_written(
        &self,
        id: i64,
        written: bool,
        preexisting: Option<bool>,
    ) -> Result<()> {
        self.conn().execute(
            "UPDATE permission_rules SET written=?2, preexisting=COALESCE(?3, preexisting) WHERE id=?1",
            params![id, written as i64, preexisting.map(|p| p as i64)],
        )?;
        Ok(())
    }

    /// Antigravity's "once" rule is also in the file (Hub shut down midway): at start
    /// Move it out of the file and `set_rule_written(id, false, None)`.
    pub(crate) fn written_once_agy_rules(&self) -> Result<Vec<TurnRule>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, provider, rule, scope, preexisting, written FROM permission_rules
             WHERE provider='antigravity' AND scope='once' AND written=1 ORDER BY id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(TurnRule {
                    id: r.get(0)?,
                    provider: r.get(1)?,
                    rule: r.get(2)?,
                    scope: r.get(3)?,
                    preexisting: r.get::<_, i64>(4)? != 0,
                    written: r.get::<_, i64>(5)? != 0,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }
}
