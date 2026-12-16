use std::collections::HashSet;

use anyhow::Result;
use rusqlite::{Connection, params};

use crate::agents::Provider;

pub(super) struct Candidate {
    pub(super) id: i64,
    pub(super) provider: Option<Provider>,
    pub(super) label: String,
    pub(super) is_master: bool,
    pub(super) labels: Vec<i64>,
    pub(super) open_tasks: usize,
    pub(super) busy: bool,
    pub(super) out_of_quota: bool,
}

pub(super) fn load_candidates(
    conn: &Connection,
    room_id: i64,
    just_settled: Option<i64>,
) -> Result<Vec<Candidate>> {
    let mut members: Vec<Candidate> = conn
        .prepare(
            "SELECT m.id, m.app, m.label, r.master_member_id IS m.id,
                    (SELECT count(*) FROM tasks t WHERE t.member_id = m.id
                     AND t.status NOT IN ('done','cancelled')),
                    (m.launched_by_hub = 1 AND m.status = 'working' AND m.id IS NOT ?2)
                    OR EXISTS(SELECT 1 FROM tasks t WHERE t.member_id = m.id
                              AND t.status IN ('queued','running','failed')),
                    COALESCE(m.quota_until > unixepoch(), 0)
             FROM members m JOIN rooms r ON r.id = m.room_id
             WHERE m.room_id = ?1 AND m.status <> 'removed' AND m.observer = 0
             ORDER BY m.id",
        )?
        .query_map(params![room_id, just_settled], |r| {
            Ok(Candidate {
                id: r.get(0)?,
                provider: Provider::parse(&r.get::<_, String>(1)?).ok(),
                label: r.get(2)?,
                is_master: r.get(3)?,
                open_tasks: r.get(4)?,
                busy: r.get(5)?,
                out_of_quota: r.get(6)?,
                labels: Vec::new(),
            })
        })?
        .collect::<Result<_, _>>()?;

    let mut stmt = conn.prepare(
        "SELECT ml.member_id, ml.label_id FROM member_labels ml
         JOIN members m ON m.id = ml.member_id WHERE m.room_id = ?1",
    )?;
    let mut rows = stmt.query([room_id])?;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        if let Some(member) = members.iter_mut().find(|member| member.id == id) {
            member.labels.push(row.get(1)?);
        }
    }
    Ok(members)
}

pub(super) fn rank(member: &Candidate, authors: &HashSet<i64>) -> (usize, bool, bool, i64) {
    (
        member.open_tasks,
        authors.contains(&member.id),
        member.is_master,
        member.id,
    )
}

pub(super) fn is_review(label_name: &str) -> bool {
    matches!(label_name, "Code review" | "Design review")
}

pub(super) fn dependency_authors(conn: &Connection, task_id: i64) -> Result<HashSet<i64>> {
    Ok(conn
        .prepare(
            "SELECT t.member_id FROM task_deps d JOIN tasks t ON t.id = d.depends_on
             WHERE d.task_id = ?1",
        )?
        .query_map([task_id], |r| r.get(0))?
        .collect::<Result<_, _>>()?)
}
