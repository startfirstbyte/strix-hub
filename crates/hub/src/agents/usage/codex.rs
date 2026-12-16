//! `account/rateLimits/read` of `codex app-server`, which starts no thread or turn.

use std::{path::Path, process::Stdio};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use super::{Limits, UsageGroup, UsageWindow};
use crate::agents::{cli, providers::review_rpc::Rpc};

pub(super) async fn limits(program: &Path) -> Result<Limits> {
    let mut command = cli::command(program);
    command
        .arg("app-server")
        .current_dir(super::probe_folder())
        .stderr(Stdio::null());
    let mut child = command.spawn()?;
    let input = child.stdin.take().context("Codex stdin is unavailable")?;
    let output = child.stdout.take().context("Codex stdout is unavailable")?;
    let mut rpc = Rpc::from_streams(input, output);
    rpc.request(
        "initialize",
        json!({"clientInfo": {"name": "strix", "version": env!("CARGO_PKG_VERSION")}}),
    )
    .await?;
    rpc.notify("initialized").await?;
    let reply = rpc.request("account/rateLimits/read", Value::Null).await?;
    parse(&reply)
}

/// Reads only limits and the plan. The reply also identifies the account, which Strix ignores.
fn parse(reply: &Value) -> Result<Limits> {
    let shared = &reply["rateLimits"];
    let mut groups = vec![group(shared, None)];
    if let Some(by_id) = reply["rateLimitsByLimitId"].as_object() {
        for (id, limit) in by_id {
            if shared["limitId"].as_str() != Some(id) {
                let name = limit["limitName"].as_str().unwrap_or(id);
                groups.push(group(limit, Some(name.to_owned())));
            }
        }
    }
    groups.retain(|group| !group.windows.is_empty());
    if groups.is_empty() {
        bail!("Codex reported no usage limits");
    }
    let plan = shared["planType"].as_str().map(|plan| {
        let mut letters = plan.chars();
        letters
            .next()
            .map(|first| first.to_uppercase().chain(letters).collect())
            .unwrap_or_default()
    });
    Ok(Limits { plan, groups })
}

fn group(limit: &Value, name: Option<String>) -> UsageGroup {
    let windows = ["primary", "secondary"]
        .iter()
        .filter_map(|key| {
            let window = &limit[*key];
            Some(UsageWindow {
                window_minutes: u32::try_from(window["windowDurationMins"].as_u64()?).ok()?,
                used_percent: window["usedPercent"].as_f64()?.clamp(0.0, 100.0).round() as u8,
                resets_at: window["resetsAt"].as_i64(),
            })
        })
        .collect();
    UsageGroup {
        name,
        note: None,
        windows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_windows_and_plan() {
        let shared = json!({
            "limitId": "codex",
            "planType": "plus",
            "primary": {"usedPercent": 0, "windowDurationMins": 300, "resetsAt": 1797440115},
            "secondary": {"usedPercent": 23.4, "windowDurationMins": 10080, "resetsAt": null}
        });
        let limits = parse(&json!({
            "rateLimits": shared,
            "rateLimitsByLimitId": {"codex": shared, "extra": {
                "limitName": "Extra models",
                "primary": {"usedPercent": 100, "windowDurationMins": 10080}
            }},
            "accountId": "secret"
        }))
        .unwrap();

        assert_eq!(limits.plan.as_deref(), Some("Plus"));
        assert_eq!(limits.groups.len(), 2);
        assert_eq!(limits.groups[0].windows[0].resets_at, Some(1797440115));
        assert_eq!(limits.groups[0].windows[1].used_percent, 23);
        assert_eq!(limits.groups[1].name.as_deref(), Some("Extra models"));
    }

    #[test]
    fn rejects_a_reply_without_windows() {
        assert!(parse(&json!({"rateLimits": {"primary": null}})).is_err());
    }
}
