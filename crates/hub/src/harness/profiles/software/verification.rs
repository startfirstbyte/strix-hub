mod reviews;
pub(super) use reviews::{
    allow_extra_round, assign_review, has_available_reviewer, has_reviewer, latest_review,
    mark_reviewer_reminded, reopen_assignment, skip_reviewer, submit_review, unsubmitted_reviews,
};

use crate::harness::context::ReadQueries;

use std::collections::BTreeMap;

use anyhow::{Result, bail};
use rmcp::schemars;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct Evidence {
    /// 1-based position in the task's done_when list.
    criterion: usize,
    /// Concrete evidence such as a test result, command output summary, or file reference.
    detail: String,
}

pub(crate) fn save_criteria(conn: &Connection, task: i64, criteria: &[String]) -> Result<()> {
    conn.execute(
        "INSERT INTO software_task_checks(task_id, criteria) VALUES (?1, ?2)",
        params![task, serde_json::to_string(criteria)?],
    )?;
    Ok(())
}

pub(super) fn criteria(conn: ReadQueries<'_>, task: i64) -> Result<Option<Vec<String>>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT criteria FROM software_task_checks WHERE task_id = ?1",
            [task],
            |row| row.get(0),
        )
        .optional()?;
    Ok(raw.map(|json| serde_json::from_str(&json)).transpose()?)
}

pub(crate) fn submit_evidence(conn: &Connection, task: i64, entries: &[Evidence]) -> Result<()> {
    let queries = ReadQueries::new(conn);
    let Some(criteria) = criteria(queries, task)? else {
        if !entries.is_empty() {
            bail!("Task #{task} has no acceptance criteria");
        }
        return Ok(());
    };
    let previous = read_evidence(queries, task)?;
    let mut evidence = previous.clone();
    for entry in entries {
        if !(1..=criteria.len()).contains(&entry.criterion) || entry.detail.trim().is_empty() {
            bail!(
                "Task #{task} needs non-blank evidence for a criterion numbered 1 through {}",
                criteria.len()
            );
        }
        evidence.insert(entry.criterion, entry.detail.trim().to_owned());
    }
    if let Some(reason) = missing_reason(&criteria, &evidence) {
        bail!("{reason}");
    }
    if evidence != previous
        && latest_review(queries, task)?.is_some_and(|review| review.findings.is_none())
    {
        bail!("Task #{task} already has an independent review in progress");
    }
    conn.execute(
        "UPDATE software_task_checks SET evidence = ?2 WHERE task_id = ?1",
        params![task, serde_json::to_string(&evidence)?],
    )?;
    Ok(())
}

fn read_evidence(conn: ReadQueries<'_>, task: i64) -> Result<BTreeMap<usize, String>> {
    let raw: String = conn.query_row(
        "SELECT evidence FROM software_task_checks WHERE task_id = ?1",
        [task],
        |row| row.get(0),
    )?;
    Ok(serde_json::from_str(&raw)?)
}

pub(super) fn missing_evidence(conn: ReadQueries<'_>, task: i64) -> Result<Option<String>> {
    let Some(criteria) = criteria(conn, task)? else {
        return Ok(None);
    };
    Ok(missing_reason(&criteria, &read_evidence(conn, task)?))
}

fn missing_reason(criteria: &[String], evidence: &BTreeMap<usize, String>) -> Option<String> {
    let missing: Vec<_> = criteria
        .iter()
        .enumerate()
        .filter(|(index, _)| !evidence.contains_key(&(index + 1)))
        .map(|(index, criterion)| format!("{}. {criterion}", index + 1))
        .collect();
    (!missing.is_empty()).then(|| format!("Missing evidence for {}", missing.join("; ")))
}

pub(crate) fn mark_reminded(conn: &Connection, task: i64) -> Result<bool> {
    Ok(conn.execute(
        "UPDATE software_task_checks SET reminded = 1 WHERE task_id = ?1 AND reminded = 0",
        [task],
    )? > 0)
}

pub(crate) fn clear_submission(conn: &Connection, task: i64) -> Result<()> {
    conn.execute(
        "UPDATE software_task_checks SET evidence = '{}', reminded = 0 WHERE task_id = ?1",
        [task],
    )?;
    Ok(())
}

pub(super) enum Decision {
    UserOverride,
    SelfCheck,
}

pub(super) fn record_decision(conn: &Connection, task: i64, decision: Decision) -> Result<()> {
    let decision = match decision {
        Decision::UserOverride => "user_override",
        Decision::SelfCheck => "self_check",
    };
    let updated = conn.execute(
        "UPDATE software_task_checks SET decision = ?2 WHERE task_id = ?1",
        params![task, decision],
    )?;
    anyhow::ensure!(updated == 1, "Task #{task} has no verification record");
    Ok(())
}

pub(crate) fn review_brief(conn: &Connection, task: i64) -> Result<String> {
    let (title, brief): (String, String) = conn.query_row(
        "SELECT title, brief FROM tasks WHERE id = ?1",
        [task],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let evidence = read_evidence(ReadQueries::new(conn), task)?
        .into_iter()
        .map(|(criterion, detail)| format!("{criterion}. {detail}"))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(format!(
        "{title}\n{brief}\n\nSubmitted evidence:\n{evidence}"
    ))
}

#[cfg(test)]
pub(in crate::harness) use tests::gate_fixture;

#[cfg(test)]
mod tests {
    use super::Connection;

    pub(in crate::harness) fn gate_fixture() -> Connection {
        let conn = crate::db::open_in_memory().unwrap();
        conn.execute_batch(
            r#"INSERT INTO rooms(id, code, name) VALUES (1, 'room', 'Room');
            INSERT INTO members(id, room_id, app, label, session_key) VALUES
                (1, 1, 'codex', 'Author', 'author'), (2, 1, 'claude_code', 'Reviewer', 'reviewer');
            INSERT INTO plans(id, room_id) VALUES (1, 1);
            INSERT INTO tasks(id, plan_id, member_id, label_id, title, status, waiting_on)
                SELECT 1, 1, 1, id, 'Work', 'running', 'provider' FROM labels WHERE name = 'Code';
            INSERT INTO software_task_checks(task_id, criteria) VALUES (1, '["Criterion"]');
            INSERT INTO harness_completions(task_id) VALUES (1);"#,
        )
        .unwrap();
        conn
    }
}
