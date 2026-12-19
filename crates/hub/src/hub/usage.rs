//! Token usage of a room, by provider and model, read from the `turn_usage` rows.
use std::cmp::Reverse;

use super::*;

/// Everything one model read and wrote in a room. `cost_usd` is the API list price, and it is
/// `None` when any contributing figure is missing, because a partial sum would look complete.
#[derive(Debug, PartialEq, Serialize)]
pub(crate) struct ModelTotals {
    provider: Provider,
    model: Option<String>,
    turns: i64,
    /// Input, cache read and cache write.
    input_tokens: i64,
    cached_tokens: i64,
    output_tokens: i64,
    cost_usd: Option<f64>,
}

/// Runs of one provider that left no figures.
#[derive(Debug, PartialEq, Serialize)]
pub(crate) struct Unmeasured {
    provider: Provider,
    turns: i64,
}

#[derive(Debug, PartialEq, Serialize)]
pub(crate) struct RoomUsage {
    models: Vec<ModelTotals>,
    unmeasured: Vec<Unmeasured>,
}

fn provider_rank(provider: Provider) -> u8 {
    match provider {
        Provider::Claude => 0,
        Provider::Codex => 1,
        Provider::Antigravity => 2,
    }
}

impl Hub {
    /// Usage of the finished runs of a room.
    ///
    /// # Errors
    /// Fails with `RoomNotFound` for an unknown room code, or with a database error.
    pub(crate) fn room_usage(&self, code: &str) -> Result<RoomUsage> {
        let conn = self.conn();
        let room: i64 = conn
            .query_row("SELECT id FROM rooms WHERE code = ?1", [code], |r| r.get(0))
            .optional()?
            .ok_or_else(|| RoomNotFound(code.into()))?;
        let mut models = claude_models(&conn, room)?;
        models.extend(antigravity_models(&conn, room)?);
        models.sort_by(|a, b| {
            (
                provider_rank(a.provider),
                Reverse(a.output_tokens),
                &a.model,
            )
                .cmp(&(
                    provider_rank(b.provider),
                    Reverse(b.output_tokens),
                    &b.model,
                ))
        });
        Ok(RoomUsage {
            models,
            unmeasured: unmeasured(&conn, room)?,
        })
    }
}

fn claude_models(conn: &Connection, room: i64) -> Result<Vec<ModelTotals>> {
    let mut stmt = conn.prepare(
        "SELECT m.model, count(DISTINCT m.turn_id),
                sum(coalesce(m.input_tokens, 0) + coalesce(m.cache_read_tokens, 0)
                    + coalesce(m.cache_write_tokens, 0)),
                sum(coalesce(m.cache_read_tokens, 0)), sum(coalesce(m.output_tokens, 0)),
                CASE WHEN count(m.cost_usd) = count(*) THEN sum(m.cost_usd) END
         FROM turn_model_usage m JOIN turn_usage t ON t.id = m.turn_id
         WHERE t.room_id = ?1 AND t.status != 'running'
         GROUP BY m.model",
    )?;
    let rows = stmt.query_map([room], |r| {
        Ok(ModelTotals {
            provider: Provider::Claude,
            model: r.get(0)?,
            turns: r.get(1)?,
            input_tokens: r.get(2)?,
            cached_tokens: r.get(3)?,
            output_tokens: r.get(4)?,
            cost_usd: r.get(5)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn antigravity_models(conn: &Connection, room: i64) -> Result<Vec<ModelTotals>> {
    let mut stmt = conn.prepare(
        "SELECT model, count(*),
                sum(coalesce(input_tokens, 0) + coalesce(cache_read_tokens, 0)
                    + coalesce(cache_write_tokens, 0)),
                sum(coalesce(cache_read_tokens, 0)), sum(coalesce(output_tokens, 0))
         FROM turn_usage
         WHERE room_id = ?1 AND provider = ?2 AND status != 'running'
           AND (input_tokens IS NOT NULL OR output_tokens IS NOT NULL)
         GROUP BY model",
    )?;
    let rows = stmt.query_map(params![room, Provider::Antigravity.app()], |r| {
        Ok(ModelTotals {
            provider: Provider::Antigravity,
            model: r.get(0)?,
            turns: r.get(1)?,
            input_tokens: r.get(2)?,
            cached_tokens: r.get(3)?,
            output_tokens: r.get(4)?,
            cost_usd: None,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Finished runs without figures. A Claude run has figures when it has a `turn_model_usage` row,
/// so earlier turns, stopped turns and turns on an older CLI count here. Antigravity has them
/// when it reported a token count. Codex reports none.
fn unmeasured(conn: &Connection, room: i64) -> Result<Vec<Unmeasured>> {
    let mut stmt = conn.prepare(
        "SELECT t.provider, count(*) FROM turn_usage t
         WHERE t.room_id = ?1 AND t.status != 'running'
           AND CASE t.provider
                 WHEN ?2 THEN NOT EXISTS (SELECT 1 FROM turn_model_usage m WHERE m.turn_id = t.id)
                 WHEN ?3 THEN t.input_tokens IS NULL AND t.output_tokens IS NULL
                 ELSE 1
               END
         GROUP BY t.provider",
    )?;
    let rows = stmt.query_map(
        params![room, Provider::Claude.app(), Provider::Antigravity.app()],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
    )?;
    let mut out: Vec<Unmeasured> = rows
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .filter_map(|(app, turns)| Some((Provider::parse(&app).ok()?, turns)))
        .map(|(provider, turns)| Unmeasured { provider, turns })
        .collect();
    out.sort_by_key(|u| provider_rank(u.provider));
    Ok(out)
}

#[cfg(test)]
mod tests;
