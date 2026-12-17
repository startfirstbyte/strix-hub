use anyhow::{Result, bail};
use rusqlite::{Connection, OptionalExtension, params};

use crate::harness::context::ReadQueries;

const MAX_ROUNDS: i64 = 2;

pub(crate) struct Review {
    pub(crate) round: i64,
    pub(crate) reviewer: i64,
    /// None means pending and an empty list means approved.
    pub(crate) findings: Option<Vec<String>>,
}

impl Review {
    pub(crate) fn final_findings(&self) -> Option<&[String]> {
        self.findings
            .as_deref()
            .filter(|items| self.round == MAX_ROUNDS && !items.is_empty())
    }

    pub(crate) fn approved(&self) -> bool {
        self.findings.as_ref().is_some_and(Vec::is_empty)
    }
}

pub(crate) fn latest_review(conn: ReadQueries<'_>, task: i64) -> Result<Option<Review>> {
    let row: Option<(i64, i64, Option<String>)> = conn
        .query_row(
            "SELECT round, reviewer_id, findings FROM software_reviews
         WHERE task_id = ?1 ORDER BY round DESC LIMIT 1",
            [task],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    row.map(|(round, reviewer, findings)| {
        Ok(Review {
            round,
            reviewer,
            findings: findings
                .map(|json| serde_json::from_str(&json))
                .transpose()?,
        })
    })
    .transpose()
}

fn select_reviewer(conn: ReadQueries<'_>, task: i64, previous: Option<i64>) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT reviewer.id FROM tasks t
         JOIN members author ON author.id = t.member_id
         JOIN members reviewer ON reviewer.room_id = author.room_id AND reviewer.app <> author.app
         WHERE t.id = ?1 AND reviewer.status <> 'removed' AND reviewer.observer = 0
         ORDER BY reviewer.id IS ?2 DESC, EXISTS (
             SELECT 1 FROM member_labels ml JOIN labels l ON l.id = ml.label_id
             WHERE ml.member_id = reviewer.id AND l.name = 'Code review'
         ) DESC, reviewer.id
         LIMIT 1",
            params![task, previous],
            |row| row.get(0),
        )
        .optional()?)
}

pub(crate) fn has_reviewer(conn: ReadQueries<'_>, task: i64) -> Result<bool> {
    Ok(select_reviewer(conn, task, None)?.is_some())
}

pub(crate) fn assign_review(conn: &Connection, task: i64) -> Result<Option<(i64, i64)>> {
    let queries = ReadQueries::new(conn);
    let previous = latest_review(queries, task)?;
    let Some(reviewer) =
        select_reviewer(queries, task, previous.as_ref().map(|item| item.reviewer))?
    else {
        return Ok(None);
    };
    let round = match previous {
        Some(review) if review.approved() || review.final_findings().is_some() => return Ok(None),
        Some(review) if review.findings.is_none() => {
            if review.reviewer == reviewer {
                return Ok(None);
            }
            review.round
        }
        Some(review) => review.round + 1,
        None => 1,
    };
    let rows = conn.execute(
        "INSERT INTO software_reviews(task_id, round, reviewer_id) VALUES (?1, ?2, ?3)
         ON CONFLICT(task_id, round) DO UPDATE SET reviewer_id = excluded.reviewer_id
         WHERE findings IS NULL AND reviewer_id <> excluded.reviewer_id",
        params![task, round, reviewer],
    )?;
    Ok((rows > 0).then_some((reviewer, round)))
}

pub(crate) fn submit_review(
    conn: &Connection,
    task: i64,
    reviewer: i64,
    round: i64,
    findings: &[String],
) -> Result<Review> {
    if findings.iter().any(|finding| finding.trim().is_empty()) {
        bail!("Review findings cannot be blank");
    }
    if select_reviewer(ReadQueries::new(conn), task, Some(reviewer))? != Some(reviewer) {
        bail!("Task #{task} requires a reviewer from a different provider");
    }
    let rows = conn.execute(
        "UPDATE software_reviews SET findings = ?4
         WHERE task_id = ?1 AND round = ?2 AND reviewer_id = ?3 AND findings IS NULL
           AND EXISTS (SELECT 1 FROM tasks WHERE id = ?1 AND status = 'running' AND waiting_on = 'provider')",
        params![task, round, reviewer, serde_json::to_string(findings)?],
    )?;
    if rows == 0 {
        bail!("Task #{task} has no pending review for this reviewer and round");
    }
    Ok(Review {
        round,
        reviewer,
        findings: Some(findings.to_vec()),
    })
}
