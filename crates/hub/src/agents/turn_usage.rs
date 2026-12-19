//! Per-turn token usage: one `turn_usage` row for every CLI run.
//!
//! Claude reports the usage of the whole turn in its `result` event. Antigravity reports a counter
//! that accumulates over its conversation, so the turn's share is the difference from the previous
//! row of the same conversation. A figure that cannot be established stays NULL.
//!
//! Claude's `result.usage` leaves out subagents that run on other models, so each Claude run also
//! gets one `turn_model_usage` row per model. Those rows come from the `result` event's
//! `model_usage_since_last_result`. Its `modelUsage` accumulates over the whole session and would
//! count earlier turns again when a session is resumed, so it is only used for a fresh session
//! when an older CLI does not send the per-turn field. Otherwise the figure stays unknown.
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use super::{AgentJob, Provider, providers};
use crate::hub::Hub;

/// How the run ended.
#[derive(Clone, Copy)]
pub(super) enum TurnEnd {
    Ok,
    Error,
    Stopped,
    TimedOut,
}

impl TurnEnd {
    fn as_str(self) -> &'static str {
        match self {
            TurnEnd::Ok => "ok",
            TurnEnd::Error => "error",
            TurnEnd::Stopped => "stopped",
            TurnEnd::TimedOut => "timed_out",
        }
    }
}

/// Token counters of one `usage` object. `None` means the CLI did not report the figure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Counters {
    pub(crate) input: Option<i64>,
    pub(crate) output: Option<i64>,
    pub(crate) cache_read: Option<i64>,
    pub(crate) cache_write: Option<i64>,
    pub(crate) thinking: Option<i64>,
}

impl Counters {
    fn fields(&self) -> [Option<i64>; 5] {
        [
            self.input,
            self.output,
            self.cache_read,
            self.cache_write,
            self.thinking,
        ]
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.fields().iter().all(Option::is_none)
    }

    fn to_json(self) -> Value {
        json!({
            "input": self.input, "output": self.output, "cache_read": self.cache_read,
            "cache_write": self.cache_write, "thinking": self.thinking,
        })
    }

    fn from_json(v: &Value) -> Self {
        let n = |k: &str| v[k].as_i64();
        Counters {
            input: n("input"),
            output: n("output"),
            cache_read: n("cache_read"),
            cache_write: n("cache_write"),
            thinking: n("thinking"),
        }
    }

    /// The sum of two sets of counters. A figure stays `None` only when both sides lack it.
    pub(crate) fn plus(self, other: Counters) -> Counters {
        let add = |a: Option<i64>, b: Option<i64>| match (a, b) {
            (Some(a), Some(b)) => Some(a.saturating_add(b)),
            (a, b) => a.or(b),
        };
        Counters {
            input: add(self.input, other.input),
            output: add(self.output, other.output),
            cache_read: add(self.cache_read, other.cache_read),
            cache_write: add(self.cache_write, other.cache_write),
            thinking: add(self.thinking, other.thinking),
        }
    }

    /// `self - before`, or `None` when any reported figure went down (the counter was reset).
    fn since(&self, before: &Counters) -> Option<Counters> {
        let sub = |now: Option<i64>, then: Option<i64>| match (now, then) {
            (Some(n), Some(t)) if n >= t => Some(Some(n - t)),
            (Some(_), Some(_)) => None,
            (Some(n), None) => Some(Some(n)),
            (None, _) => Some(None),
        };
        Some(Counters {
            input: sub(self.input, before.input)?,
            output: sub(self.output, before.output)?,
            cache_read: sub(self.cache_read, before.cache_read)?,
            cache_write: sub(self.cache_write, before.cache_write)?,
            thinking: sub(self.thinking, before.thinking)?,
        })
    }
}

/// Share of a completed turn's input served from cache.
///
/// Codex input includes cached tokens. For Claude and the Antigravity breakdown,
/// count the reported input, cache read, and cache write separately.
/// The Codex formula has not been verified against live Codex usage.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "cache analysis has no runtime consumer yet")
)]
pub(super) fn cache_hit_ratio(
    provider: Provider,
    status: &str,
    source: &str,
    counters: Counters,
) -> Option<f64> {
    if status != "ok"
        || !matches!(
            source,
            "result.usage" | "result.usage.first" | "result.usage.delta"
        )
    {
        return None;
    }

    let (input, read) = (counters.input?, counters.cache_read?);
    if input < 0 || read < 0 || counters.cache_write.is_some_and(|write| write < 0) {
        return None;
    }
    let total = match provider {
        Provider::Codex => i128::from(input),
        Provider::Claude | Provider::Antigravity => {
            i128::from(input) + i128::from(read) + i128::from(counters.cache_write?)
        }
    };
    if total == 0 || i128::from(read) > total {
        return None;
    }
    Some(read as f64 / total as f64)
}

/// What a provider reported at the end of a run.
pub(crate) struct Reported {
    pub(crate) counters: Counters,
    /// True when the counters accumulate over the conversation instead of covering one turn.
    pub(crate) cumulative: bool,
    /// The conversation the cumulative counters belong to.
    pub(crate) conversation: Option<String>,
    /// What each model used in this run, for providers that report it.
    pub(crate) models: Vec<ModelUsage>,
}

/// What one model used in a run. `cost_usd` is the API list price, not what a plan is billed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ModelUsage {
    pub(crate) model: String,
    pub(crate) counters: Counters,
    pub(crate) cost_usd: Option<f64>,
}

/// Read an Anthropic-style `usage` object (Claude Code).
pub(crate) fn anthropic_counters(u: &Value) -> Option<Counters> {
    if !u.is_object() {
        return None;
    }
    let n = |k: &str| u[k].as_i64();
    let counters = Counters {
        input: n("input_tokens"),
        output: n("output_tokens"),
        cache_read: n("cache_read_input_tokens"),
        cache_write: n("cache_creation_input_tokens"),
        thinking: None,
    };
    (!counters.is_empty()).then_some(counters)
}

/// Read the usage object of an Antigravity result. The field names are not documented, so the
/// plain and the `*_tokens` spellings are both accepted.
pub(crate) fn agy_counters(u: &Value) -> Option<Counters> {
    if !u.is_object() {
        return None;
    }
    let first = |keys: &[&str]| keys.iter().find_map(|k| u[*k].as_i64());
    let counters = Counters {
        input: first(&["input", "input_tokens"]),
        output: first(&["output", "output_tokens"]),
        cache_read: first(&["cache_read", "cache_read_tokens", "cached", "cached_tokens"]),
        cache_write: first(&["cache_write", "cache_write_tokens"]),
        thinking: first(&["thinking", "thinking_tokens"]),
    };
    (!counters.is_empty()).then_some(counters)
}

/// The `turn_usage` row of one CLI run. It is written when the run starts and completed by
/// [`TurnUsageRow::finish`]. A run that ends any other way (an error, a dropped future) is
/// marked `interrupted` when the guard goes away; a Hub restart marks the rest.
pub(super) struct TurnUsageRow<'a> {
    hub: &'a Hub,
    job: &'a AgentJob,
    id: Option<i64>,
}

impl<'a> TurnUsageRow<'a> {
    pub(super) fn begin(hub: &'a Hub, job: &'a AgentJob) -> Self {
        let id = {
            let conn = hub.conn();
            conn.execute(
                "INSERT INTO turn_usage (member_id, room_id, provider, model, session, status, source)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'running', 'none')",
                params![
                    job.member_id,
                    job.room_id,
                    job.provider.app(),
                    job.model,
                    job.session
                ],
            )
            .map(|_| conn.last_insert_rowid())
            .inspect_err(|e| {
                tracing::warn!(target: super::LOG_TARGET, "{}: could not start the turn usage row: {e}", job.label);
            })
            .ok()
        };
        Self { hub, job, id }
    }

    /// Complete the row. `stdout` is empty when the run produced none.
    pub(super) fn finish(&mut self, end: TurnEnd, stdout: &[u8]) {
        let Some(id) = self.id.take() else { return };
        let reported = providers::reported_usage(self.job, stdout);
        if let Err(e) = self.save(id, end, reported) {
            tracing::warn!(target: super::LOG_TARGET, "{}: could not save the turn usage: {e}", self.job.label);
        }
    }

    fn save(&self, id: i64, end: TurnEnd, mut reported: Option<Reported>) -> rusqlite::Result<()> {
        let job = self.job;
        let conn = self.hub.conn();
        let session = reported
            .as_ref()
            .and_then(|r| r.conversation.clone())
            .or_else(|| job.session.clone());
        let models = reported
            .as_mut()
            .map(|r| std::mem::take(&mut r.models))
            .unwrap_or_default();
        let (turn, source, raw) = turn_figures(&conn, job, id, session.as_deref(), reported)?;
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE turn_usage SET session = ?2, status = ?3, source = ?4, input_tokens = ?5,
                output_tokens = ?6, cache_read_tokens = ?7, cache_write_tokens = ?8,
                thinking_tokens = ?9, counters = ?10
             WHERE id = ?1",
            params![
                id,
                session,
                end.as_str(),
                source,
                turn.input,
                turn.output,
                turn.cache_read,
                turn.cache_write,
                turn.thinking,
                raw,
            ],
        )?;
        save_models(&tx, id, &models)?;
        tx.commit()
    }
}

/// The turn's counters, where they came from, and the raw cumulative counters to keep.
fn turn_figures(
    conn: &rusqlite::Connection,
    job: &AgentJob,
    id: i64,
    session: Option<&str>,
    reported: Option<Reported>,
) -> rusqlite::Result<(Counters, &'static str, Option<String>)> {
    Ok(match reported {
        None => (Counters::default(), "none", None),
        // Only per-model figures were reported: the turn's own counters are unknown.
        Some(r) if !r.cumulative && r.counters.is_empty() => (Counters::default(), "none", None),
        Some(r) if !r.cumulative => (r.counters, "result.usage", None),
        Some(r) => {
            // Counters accumulate: the turn's share is the difference from the run before it.
            // That run may have reported nothing, and then there is no baseline at all.
            let before: Option<Option<String>> = conn
                .query_row(
                    "SELECT counters FROM turn_usage
                     WHERE member_id = ?1 AND session IS ?2 AND id < ?3 AND status != 'running'
                     ORDER BY id DESC LIMIT 1",
                    params![job.member_id, session, id],
                    |row| row.get(0),
                )
                .optional()?;
            let (turn, source) = match before {
                Some(Some(b)) => match serde_json::from_str::<Value>(&b)
                    .ok()
                    .and_then(|b| r.counters.since(&Counters::from_json(&b)))
                {
                    Some(d) => (d, "result.usage.delta"),
                    None => (Counters::default(), "result.usage.reset"),
                },
                // The run before it reported nothing: the counter covers more than this turn.
                Some(None) => (Counters::default(), "result.usage.no_baseline"),
                // A conversation the Hub just started has nothing before it.
                None if job.session.is_none() => (r.counters, "result.usage.first"),
                None => (Counters::default(), "result.usage.no_baseline"),
            };
            (turn, source, Some(r.counters.to_json().to_string()))
        }
    })
}

fn save_models(
    tx: &rusqlite::Transaction<'_>,
    turn_id: i64,
    models: &[ModelUsage],
) -> rusqlite::Result<()> {
    let mut insert = tx.prepare_cached(
        "INSERT OR REPLACE INTO turn_model_usage (turn_id, model, input_tokens, output_tokens,
            cache_read_tokens, cache_write_tokens, thinking_tokens, cost_usd)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for m in models {
        let c = m.counters;
        insert.execute(params![
            turn_id,
            m.model,
            c.input,
            c.output,
            c.cache_read,
            c.cache_write,
            c.thinking,
            m.cost_usd,
        ])?;
    }
    Ok(())
}

impl Drop for TurnUsageRow<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            let _ = self.hub.conn().execute(
                "UPDATE turn_usage SET status = 'interrupted' WHERE id = ?1 AND status = 'running'",
                [id],
            );
        }
    }
}

/// Runs that were still going when the Hub stopped will never be finished.
pub(crate) fn mark_interrupted(conn: &rusqlite::Connection) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE turn_usage SET status = 'interrupted' WHERE status = 'running'",
        [],
    )
    .map(drop)
}

#[cfg(test)]
mod tests;
