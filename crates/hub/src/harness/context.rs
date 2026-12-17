use anyhow::Result;
use rusqlite::{Connection, Params, Row, params};

/// Read-only values and queries for a gate on a single task completion.
pub(super) struct GateContext<'a> {
    conn: &'a Connection,
    pub(super) task_id: i64,
    pub(super) user_approved: bool,
}

impl<'a> GateContext<'a> {
    pub(super) fn new(conn: &'a Connection, task_id: i64, user_approved: bool) -> Self {
        Self {
            conn,
            task_id,
            user_approved,
        }
    }

    pub(super) fn queries(&self) -> ReadQueries<'a> {
        ReadQueries::new(self.conn)
    }

    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "first consumed by the follow-up gates")
    )]
    pub(super) fn step_is_done(&self, step: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks peer JOIN tasks current USING(plan_id)
              WHERE current.id = ?1 AND peer.step_id = ?2 AND peer.status = 'done'
                AND NOT EXISTS (SELECT 1 FROM temp.pending_results r WHERE r.task_id = peer.id))",
            params![self.task_id, step],
            |row| row.get(0),
        )?)
    }

    pub(super) fn has_eligible_peer(&self, label: &str, now: i64) -> Result<bool> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT l.name FROM tasks t JOIN plans p ON p.id = t.plan_id
             JOIN members m ON m.room_id = p.room_id
             JOIN member_labels ml ON ml.member_id = m.id
             JOIN labels l ON l.id = ml.label_id
             WHERE t.id = ?1 AND m.id != t.member_id
               AND m.status != 'removed' AND m.observer = 0
               AND COALESCE(m.quota_until, 0) <= ?2",
        )?;
        let labels = stmt.query_map(params![self.task_id, now], |row| row.get::<_, String>(0))?;
        for candidate in labels {
            if crate::text::same_name(label, &candidate?) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// Queries the same transaction that is evaluating the gate.
#[derive(Clone, Copy)]
pub(super) struct ReadQueries<'a>(&'a Connection);

impl<'a> ReadQueries<'a> {
    pub(super) fn new(conn: &'a Connection) -> Self {
        Self(conn)
    }

    /// Runs a SELECT without exposing a connection or a writable statement.
    pub(super) fn query_row<T>(
        self,
        sql: &str,
        params: impl Params,
        map: impl FnOnce(&Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<T> {
        if !sql
            .split_whitespace()
            .next()
            .is_some_and(|word| word.eq_ignore_ascii_case("SELECT"))
        {
            return Err(rusqlite::Error::InvalidQuery);
        }
        let mut stmt = self.0.prepare(sql)?;
        if !stmt.readonly() {
            return Err(rusqlite::Error::InvalidQuery);
        }
        stmt.query_row(params, map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_queries_see_pending_changes_and_cannot_write() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE items(value INTEGER);")
            .unwrap();
        let tx = conn.transaction().unwrap();
        tx.execute("INSERT INTO items VALUES (7)", []).unwrap();
        let context = GateContext::new(&tx, 1, false);
        let queries = context.queries();

        for sql in [
            "UPDATE items SET value = 8 RETURNING value",
            "PRAGMA query_only = ON",
        ] {
            assert!(matches!(
                queries.query_row(sql, [], |row| row.get::<_, i64>(0)),
                Err(rusqlite::Error::InvalidQuery)
            ));
        }
        assert_eq!(
            queries
                .query_row("SELECT value FROM items", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            7
        );
        tx.execute("UPDATE items SET value = 9", []).unwrap();
    }
}
