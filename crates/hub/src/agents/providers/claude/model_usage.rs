//! What each model used in a Claude turn, from the `result` events of the run.
use std::collections::BTreeMap;

use super::*;
use crate::agents::turn_usage::{Counters, ModelUsage};

/// The `result` events of a run, in order. The output is NDJSON (`stream-json`), or the old
/// `json` form: one object, or an array of events.
fn result_events(stdout: &[u8]) -> Vec<Value> {
    let is_result = |v: &Value| v["type"] == "result";
    match serde_json::from_slice::<Value>(stdout) {
        Ok(Value::Array(items)) => items.into_iter().filter(is_result).collect(),
        // Like `claude_result`, a lone object without a `type` is taken as the result.
        Ok(v) => Some(v)
            .filter(|v| v.get("type").is_none_or(|t| t == "result"))
            .into_iter()
            .collect(),
        Err(_) => stdout
            .split(|b| *b == b'\n')
            .map(<[u8]>::trim_ascii)
            // A tool result can be a very long line; only a line that names a result is parsed.
            .filter(|l| l.starts_with(b"{") && l.windows(8).any(|w| w == b"\"result\""))
            .filter_map(|l| serde_json::from_slice::<Value>(l).ok())
            .filter(is_result)
            .collect(),
    }
}

/// What each model used during this turn.
///
/// `model_usage_since_last_result` covers only the work since the previous `result` event, so
/// the events of one run add up. `modelUsage` accumulates over the whole session: it is only
/// the turn's own figure when the run did not resume a session. Otherwise the figure is unknown
/// and no model is returned.
pub(super) fn per_turn(stdout: &[u8], resumed: bool) -> Vec<ModelUsage> {
    let results = result_events(stdout);
    let since: Vec<&Value> = results
        .iter()
        .map(|r| &r["model_usage_since_last_result"])
        .filter(|u| u.is_object())
        .collect();
    if !since.is_empty() {
        return merge(&since);
    }
    if resumed {
        return Vec::new();
    }
    let session_total = results.last().map(|r| &r["modelUsage"]);
    merge(
        &session_total
            .filter(|u| u.is_object())
            .into_iter()
            .collect::<Vec<_>>(),
    )
}

/// Add up the entries of several `modelUsage`-shaped objects, one per model.
/// An entry is filed under its `canonicalModel`, so `claude-x[1m]` and `claude-x` merge.
fn merge(usages: &[&Value]) -> Vec<ModelUsage> {
    let mut total: BTreeMap<String, (Counters, Option<f64>)> = BTreeMap::new();
    for entry in usages.iter().filter_map(|u| u.as_object()).flatten() {
        let (key, value) = entry;
        let model = value["canonicalModel"]
            .as_str()
            .filter(|m| !m.is_empty())
            .unwrap_or(key);
        let (counters, cost) = entry_figures(value);
        if model.is_empty() || (counters.is_empty() && cost.is_none()) {
            continue;
        }
        let slot = total.entry(model.to_string()).or_default();
        slot.0 = slot.0.plus(counters);
        slot.1 = match (slot.1, cost) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
    }
    total
        .into_iter()
        .map(|(model, (counters, cost_usd))| ModelUsage {
            model,
            counters,
            cost_usd,
        })
        .collect()
}

/// The counters and the cost of one entry. A negative or non-finite figure is ignored.
fn entry_figures(entry: &Value) -> (Counters, Option<f64>) {
    let count = |k: &str| entry[k].as_i64().filter(|n| *n >= 0);
    let counters = Counters {
        input: count("inputTokens"),
        output: count("outputTokens"),
        cache_read: count("cacheReadInputTokens"),
        cache_write: count("cacheCreationInputTokens"),
        thinking: count("thinkingTokens"),
    };
    let cost = entry["costUSD"]
        .as_f64()
        .filter(|c| c.is_finite() && *c >= 0.0);
    (counters, cost)
}
