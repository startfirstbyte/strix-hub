use anyhow::Result;
use rusqlite::{Connection, params};

/// Read-only values and queries for a gate on a single task completion.
pub(super) struct GateContext<'a> {
    conn: &'a Connection,
    task_id: i64,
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

    pub(super) fn missing_evidence(&self) -> Result<Option<String>> {
        anyhow::ensure!(
            super::verification::criteria(self.conn, self.task_id)?.is_some(),
            "Evidence gate needs acceptance criteria"
        );
        super::verification::missing_evidence(self.conn, self.task_id)
    }

    pub(super) fn independent_review_required(&self) -> Result<bool> {
        Ok(
            !super::verification::latest_review(self.conn, self.task_id)?
                .is_some_and(|review| review.approved())
                && super::verification::has_reviewer(self.conn, self.task_id)?,
        )
    }

    pub(super) fn final_review_findings(&self) -> Result<Option<Vec<String>>> {
        Ok(super::verification::latest_review(self.conn, self.task_id)?
            .and_then(|review| review.final_findings().map(<[String]>::to_vec)))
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
