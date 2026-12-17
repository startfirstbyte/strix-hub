use anyhow::{Context, Result};
use rusqlite::{
    Connection, OptionalExtension, params,
    types::{FromSql, FromSqlError, FromSqlResult, ValueRef},
};

use super::{
    HarnessProfile,
    context::GateContext,
    gates::{GateResult, WaitFor},
    profile::{GateSpec, OnStuck},
    registry,
};

pub(crate) enum Completion {
    Pass,
    WaitUser(String),
    WaitProvider(String),
    Reject(String),
}

impl Completion {
    fn priority(&self) -> u8 {
        match self {
            Self::Pass => 0,
            Self::WaitProvider(_) => 1,
            Self::WaitUser(_) => 2,
            Self::Reject(_) => 3,
        }
    }

    fn result(&self) -> StoredResult {
        match self {
            Self::Pass => StoredResult::Pass,
            Self::WaitUser(_) | Self::WaitProvider(_) => StoredResult::Wait,
            Self::Reject(_) => StoredResult::Reject,
        }
    }
}

enum StoredResult {
    Pass,
    Wait,
    Reject,
}

impl StoredResult {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Wait => "wait",
            Self::Reject => "reject",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Resolution {
    AskUser,
    AllowSelfCheck,
    VersionMismatch,
}

impl Resolution {
    const ALL: [Self; 3] = [Self::AskUser, Self::AllowSelfCheck, Self::VersionMismatch];

    fn as_str(self) -> &'static str {
        match self {
            Self::AskUser => "ask_user",
            Self::AllowSelfCheck => "allow_self_check",
            Self::VersionMismatch => "version_mismatch",
        }
    }
}

impl FromSql for Resolution {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        let name = value.as_str()?;
        Self::ALL
            .into_iter()
            .find(|resolution| resolution.as_str() == name)
            .ok_or_else(|| FromSqlError::Other("Unknown harness gate resolution".into()))
    }
}

pub(crate) fn check(
    conn: &Connection,
    task_id: i64,
    approved: bool,
    new_attempt: bool,
) -> Result<Completion> {
    let snapshot: Option<(i64, String, Option<String>, i64)> = conn
        .query_row(
            "SELECT h.plan_id, h.profile_json, t.step_id, unixepoch()
         FROM tasks t JOIN plan_harness h USING(plan_id) WHERE t.id = ?1",
            [task_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((plan_id, profile_json, step_id, now)) = snapshot else {
        return Ok(Completion::Pass);
    };
    let profile: HarnessProfile = serde_json::from_str(&profile_json)
        .with_context(|| format!("Could not read the profile snapshot of plan #{plan_id}"))?;
    let step = profile
        .steps
        .iter()
        .find(|step| Some(step.id.as_str()) == step_id.as_deref())
        .with_context(|| format!("No step in the profile snapshot for task #{task_id}"))?;
    if new_attempt {
        reset_gate_state(conn, task_id)?;
    }
    let evaluation = Evaluation {
        conn,
        task_id,
        plan_id,
        now,
        approved,
    };
    let mut merged = Completion::Pass;
    for spec in &step.gates {
        let result = evaluation.check_gate(spec)?;
        if result.priority() > merged.priority() {
            merged = result;
        }
    }
    Ok(merged)
}

struct Evaluation<'a> {
    conn: &'a Connection,
    task_id: i64,
    plan_id: i64,
    now: i64,
    approved: bool,
}

#[derive(Default)]
struct GateState {
    since: Option<i64>,
    deadline: Option<i64>,
    resolution: Option<Resolution>,
    approved: bool,
}

impl Evaluation<'_> {
    fn check_gate(&self, spec: &GateSpec) -> Result<Completion> {
        let version: Option<u32> = self
            .conn
            .query_row(
                "SELECT version FROM plan_gate_versions WHERE plan_id = ?1 AND gate_id = ?2",
                params![self.plan_id, spec.id],
                |row| row.get(0),
            )
            .optional()?;
        let mut previous = self.load_state(&spec.id)?;
        let approval = previous.approved || (self.approved && previous.since.is_some());
        let context = GateContext::new(self.conn, self.task_id, approval);
        let (result, state) =
            match registry::get(&spec.id).filter(|gate| Some(gate.version()) == version) {
                Some(gate) => match gate.check(&context, &spec.params)? {
                    GateResult::Pass => {
                        previous.approved = approval;
                        (Completion::Pass, previous.resolved())
                    }
                    GateResult::Reject(reason) => (Completion::Reject(reason), previous.resolved()),
                    GateResult::Wait(target, reason) => {
                        self.resolve_wait(spec, target, reason, previous, &context)?
                    }
                },
                None => (
                    Completion::WaitUser(format!("Gate {} needs its snapshotted version", spec.id)),
                    GateState {
                        resolution: Some(Resolution::VersionMismatch),
                        ..GateState::default()
                    },
                ),
            };
        self.save_state(&spec.id, &result, state)?;
        Ok(result)
    }

    fn resolve_wait(
        &self,
        spec: &GateSpec,
        target: WaitFor,
        reason: String,
        mut state: GateState,
        context: &GateContext<'_>,
    ) -> Result<(Completion, GateState)> {
        let since = *state.since.get_or_insert(self.now);
        let deadline = *state
            .deadline
            .get_or_insert(since.saturating_add(i64::from(spec.timeout_secs)));
        let eligible = match &target {
            WaitFor::User => true,
            WaitFor::Provider { label } => context.has_eligible_peer(label, self.now)?,
            WaitFor::IndependentReviewer => true,
        };
        let outcome = match state.resolution {
            Some(Resolution::AllowSelfCheck) => Completion::Pass,
            Some(Resolution::AskUser) if context.user_approved => {
                state.approved = true;
                Completion::Pass
            }
            Some(Resolution::AskUser) => Completion::WaitUser(reason),
            None | Some(Resolution::VersionMismatch) if self.now >= deadline || !eligible => {
                match spec.on_stuck {
                    OnStuck::AskUser => {
                        state.resolution = Some(Resolution::AskUser);
                        Completion::WaitUser(reason)
                    }
                    OnStuck::AllowSelfCheck => {
                        state.resolution = Some(Resolution::AllowSelfCheck);
                        Completion::Pass
                    }
                }
            }
            None | Some(Resolution::VersionMismatch) => match target {
                WaitFor::User => Completion::WaitUser(reason),
                WaitFor::Provider { .. } | WaitFor::IndependentReviewer => {
                    Completion::WaitProvider(reason)
                }
            },
        };
        Ok((outcome, state))
    }

    fn load_state(&self, gate: &str) -> Result<GateState> {
        Ok(self
            .conn
            .query_row(
                "SELECT wait_since, deadline, resolution, approved FROM task_gate_state
             WHERE task_id = ?1 AND gate_id = ?2",
                params![self.task_id, gate],
                |row| {
                    Ok(GateState {
                        since: row.get(0)?,
                        deadline: row.get(1)?,
                        resolution: row.get(2)?,
                        approved: row.get(3)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }

    fn save_state(&self, gate: &str, result: &Completion, state: GateState) -> Result<()> {
        let result = result.result().as_str();
        let resolution = state.resolution.map(Resolution::as_str);
        let rows = self.conn.execute(
            "INSERT INTO task_gate_state(task_id, gate_id, result, wait_since, deadline, resolution, approved)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(task_id, gate_id) DO UPDATE SET result = excluded.result,
                wait_since = excluded.wait_since, deadline = excluded.deadline,
                resolution = excluded.resolution, approved = excluded.approved
             WHERE result IS NOT excluded.result OR wait_since IS NOT excluded.wait_since
                OR deadline IS NOT excluded.deadline OR resolution IS NOT excluded.resolution
                OR approved IS NOT excluded.approved",
            params![self.task_id, gate, result, state.since, state.deadline, resolution, state.approved],
        )?;
        if rows > 0 {
            tracing::debug!(
                task = self.task_id,
                plan = self.plan_id,
                gate,
                result,
                resolution,
                approved = state.approved,
                "Harness gate evaluated"
            );
        }
        Ok(())
    }
}

impl GateState {
    fn resolved(self) -> Self {
        Self {
            resolution: self
                .resolution
                .filter(|value| *value != Resolution::VersionMismatch),
            approved: self.approved,
            ..Self::default()
        }
    }
}

pub(crate) struct PendingCompletion {
    pub(crate) task_id: i64,
    pub(crate) note: Option<String>,
    pub(crate) result: Option<i64>,
}

pub(crate) fn save_completion(
    conn: &Connection,
    task: i64,
    note: Option<&str>,
    result: Option<i64>,
) -> Result<()> {
    conn.execute(
        "INSERT INTO harness_completions(task_id, note, result_msg_id) VALUES (?1, ?2, ?3)
         ON CONFLICT(task_id) DO UPDATE SET note = COALESCE(excluded.note, note),
            result_msg_id = COALESCE(excluded.result_msg_id, result_msg_id)",
        params![task, note, result],
    )?;
    Ok(())
}

pub(crate) fn save_pending_completion_reply(
    conn: &Connection,
    member: i64,
    message: i64,
) -> Result<()> {
    conn.execute(
        "UPDATE harness_completions SET result_msg_id = ?2
         WHERE task_id IN (SELECT task_id FROM temp.pending_results WHERE member_id = ?1)",
        params![member, message],
    )?;
    Ok(())
}

pub(crate) fn clear_completion(conn: &Connection, task: i64) -> Result<()> {
    conn.execute("DELETE FROM harness_completions WHERE task_id = ?1", [task])?;
    Ok(())
}

pub(crate) fn reset_gate_state(conn: &Connection, task: i64) -> Result<()> {
    conn.execute("DELETE FROM task_gate_state WHERE task_id = ?1", [task])?;
    Ok(())
}

pub(crate) fn pending_completion(
    conn: &Connection,
    task: i64,
) -> Result<Option<PendingCompletion>> {
    Ok(conn
        .query_row(
            "SELECT task_id, note, result_msg_id FROM harness_completions WHERE task_id = ?1",
            [task],
            read_completion,
        )
        .optional()?)
}

fn read_completion(row: &rusqlite::Row<'_>) -> rusqlite::Result<PendingCompletion> {
    Ok(PendingCompletion {
        task_id: row.get(0)?,
        note: row.get(1)?,
        result: row.get(2)?,
    })
}

pub(crate) fn pending_in_room(conn: &Connection, room: i64) -> Result<Vec<PendingCompletion>> {
    Ok(conn
        .prepare(
            "SELECT c.task_id, c.note, c.result_msg_id FROM harness_completions c
         JOIN tasks t ON t.id = c.task_id JOIN plans p ON p.id = t.plan_id
         JOIN rooms r ON r.id = p.room_id
         WHERE p.room_id = ?1 AND t.status = 'running' AND r.status = 'open'
           AND NOT EXISTS (SELECT 1 FROM temp.pending_results r WHERE r.task_id = c.task_id)
         ORDER BY c.task_id",
        )?
        .query_map([room], read_completion)?
        .collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn waiting_rooms(conn: &Connection) -> Result<Vec<i64>> {
    Ok(conn
        .prepare(
            "SELECT DISTINCT p.room_id FROM harness_completions c
         JOIN tasks t ON t.id = c.task_id JOIN plans p ON p.id = t.plan_id
         JOIN rooms r ON r.id = p.room_id WHERE t.status = 'running' AND r.status = 'open'",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}
