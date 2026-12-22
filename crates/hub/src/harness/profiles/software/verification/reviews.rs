use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};

use crate::harness::context::ReadQueries;

/// Rounds of a deep task before the user decides. The user can allow more, one at a time.
const BASE_ROUNDS: i64 = 2;

pub(crate) struct Review {
    pub(crate) round: i64,
    pub(crate) reviewer: i64,
    /// None means pending and an empty list means approved.
    pub(crate) findings: Option<Vec<String>>,
    last_round: bool,
}

impl Review {
    pub(crate) fn final_findings(&self) -> Option<&[String]> {
        self.findings
            .as_deref()
            .filter(|items| self.last_round && !items.is_empty())
    }

    pub(crate) fn approved(&self) -> bool {
        self.findings.as_ref().is_some_and(Vec::is_empty)
    }
}

pub(crate) fn latest_review(conn: ReadQueries<'_>, task: i64) -> Result<Option<Review>> {
    let row: Option<(i64, i64, Option<String>, bool)> = conn
        .query_row(
            "SELECT r.round, r.reviewer_id, r.findings, r.round >= ?2 + c.extra_rounds
         FROM software_reviews r JOIN software_task_checks c ON c.task_id = r.task_id
         WHERE r.task_id = ?1 ORDER BY r.round DESC LIMIT 1",
            params![task, BASE_ROUNDS],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    row.map(|(round, reviewer, findings, last_round)| {
        Ok(Review {
            round,
            reviewer,
            findings: findings
                .map(|json| serde_json::from_str(&json))
                .transpose()?,
            last_round,
        })
    })
    .transpose()
}

/// The best reviewer that can work now: a different provider, not out of quota, and not skipped
/// for this task.
fn select_reviewer(conn: ReadQueries<'_>, task: i64, previous: Option<i64>) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT reviewer.id FROM tasks t
         JOIN members author ON author.id = t.member_id
         JOIN members reviewer ON reviewer.room_id = author.room_id AND reviewer.app <> author.app
         WHERE t.id = ?1 AND reviewer.status <> 'removed'
           AND COALESCE(reviewer.quota_until, 0) <= unixepoch()
           AND NOT EXISTS (SELECT 1 FROM software_review_skips s
                           WHERE s.task_id = t.id AND s.member_id = reviewer.id)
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

/// Whether the room has a different provider at all, even if it cannot review now.
pub(crate) fn has_reviewer(conn: ReadQueries<'_>, task: i64) -> Result<bool> {
    independent_reviewer(conn, task, None)
}

pub(crate) fn has_available_reviewer(conn: ReadQueries<'_>, task: i64) -> Result<bool> {
    Ok(select_reviewer(conn, task, None)?.is_some())
}

/// Whether `member`, or any member when it is `None`, comes from a different provider.
fn independent_reviewer(conn: ReadQueries<'_>, task: i64, member: Option<i64>) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM tasks t
         JOIN members author ON author.id = t.member_id
         JOIN members reviewer ON reviewer.room_id = author.room_id AND reviewer.app <> author.app
         WHERE t.id = ?1 AND reviewer.status <> 'removed' AND (?2 IS NULL OR reviewer.id = ?2))",
        params![task, member],
        |row| row.get(0),
    )?)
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
         ON CONFLICT(task_id, round) DO UPDATE SET reviewer_id = excluded.reviewer_id, reminded = 0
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
    let queries = ReadQueries::new(conn);
    if !independent_reviewer(queries, task, Some(reviewer))? {
        bail!("Task #{task} requires a reviewer from a different provider");
    }
    // A late review counts as long as the completion still waits, on the reviewer or the user.
    let rows = conn.execute(
        "UPDATE software_reviews SET findings = ?4
         WHERE task_id = ?1 AND round = ?2 AND reviewer_id = ?3 AND findings IS NULL
           AND EXISTS (SELECT 1 FROM tasks t JOIN harness_completions c ON c.task_id = t.id
                       WHERE t.id = ?1 AND t.status = 'running')",
        params![task, round, reviewer, serde_json::to_string(findings)?],
    )?;
    if rows == 0 {
        bail!("Task #{task} has no pending review for this reviewer and round");
    }
    conn.execute(
        "DELETE FROM software_review_skips WHERE task_id = ?1 AND member_id = ?2",
        [task, reviewer],
    )?;
    latest_review(queries, task)?.context("The submitted review was not saved")
}

/// Reviews this member has read about but not submitted, as `(task, round, reminded)`.
pub(crate) fn unsubmitted_reviews(
    conn: &Connection,
    reviewer: i64,
) -> Result<Vec<(i64, i64, bool)>> {
    Ok(conn
        .prepare_cached(
            "SELECT r.task_id, r.round, r.reminded FROM software_reviews r
             JOIN tasks t ON t.id = r.task_id
             JOIN harness_completions c ON c.task_id = t.id
             WHERE r.reviewer_id = ?1 AND r.findings IS NULL AND t.status = 'running'
               AND NOT EXISTS (
                   SELECT 1 FROM software_review_skips s
                   WHERE s.task_id = r.task_id AND s.member_id = r.reviewer_id)
               AND NOT EXISTS (
                   SELECT 1 FROM inbox i JOIN messages m ON m.id = i.message_id
                   WHERE i.member_id = r.reviewer_id AND i.wake = 1 AND i.delivered_at IS NULL
                     AND m.task_id = r.task_id)
             ORDER BY r.task_id",
        )?
        .query_map([reviewer], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn mark_reviewer_reminded(conn: &Connection, task: i64, round: i64) -> Result<()> {
    conn.execute(
        "UPDATE software_reviews SET reminded = 1 WHERE task_id = ?1 AND round = ?2",
        [task, round],
    )?;
    Ok(())
}

pub(crate) fn skip_reviewer(conn: &Connection, task: i64, reviewer: i64) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO software_review_skips(task_id, member_id) VALUES (?1, ?2)",
        [task, reviewer],
    )?;
    Ok(())
}

/// Forget the skipped reviewers and the assignment that got no answer, so a review can be
/// assigned again.
pub(crate) fn reopen_assignment(conn: &Connection, task: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM software_review_skips WHERE task_id = ?1",
        [task],
    )?;
    conn.execute(
        "DELETE FROM software_reviews WHERE task_id = ?1 AND findings IS NULL",
        [task],
    )?;
    Ok(())
}

pub(crate) fn allow_extra_round(conn: &Connection, task: i64) -> Result<()> {
    conn.execute(
        "UPDATE software_task_checks SET extra_rounds = extra_rounds + 1 WHERE task_id = ?1",
        [task],
    )?;
    Ok(())
}
