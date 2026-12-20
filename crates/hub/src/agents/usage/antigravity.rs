//! `agy usage --json`, which reports the remaining share of each quota.

use std::{path::Path, process::Stdio};

use anyhow::{Context, Result, bail};
use chrono::DateTime;
use serde_json::Value;

use super::{Limits, UsageGroup, UsageWindow};
use crate::agents::cli;

pub(super) async fn limits(program: &Path) -> Result<Limits> {
    let mut command = cli::agy_check_command(program);
    command
        .args(["usage", "--json"])
        .current_dir(super::probe_folder())
        .stdin(Stdio::null());
    let output = command.output().await?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    let reply = serde_json::from_slice(&output.stdout).context("agy did not return JSON")?;
    parse(&reply)
}

pub(super) fn is_signed_out(error: &anyhow::Error) -> bool {
    cli::parse_agy_models_auth(false, &[], error.to_string().as_bytes(), &[])
        .is_some_and(|auth| !auth.logged_in)
}

fn parse(reply: &Value) -> Result<Limits> {
    let groups: Vec<UsageGroup> = reply["command"]["data"]["groups"]
        .as_array()
        .context("agy returned no usage groups")?
        .iter()
        .map(group)
        .collect();
    if groups.iter().all(|group| group.windows.is_empty()) {
        bail!("agy reported no usage limits");
    }
    Ok(Limits { plan: None, groups })
}

fn group(group: &Value) -> UsageGroup {
    let mut windows = Vec::new();
    let mut note = None;
    for bucket in group["buckets"].as_array().into_iter().flatten() {
        let (window_minutes, label) = match bucket["window"].as_str() {
            Some("5h") => (5 * 60, "5-hour"),
            Some("weekly") => (7 * 24 * 60, "weekly"),
            _ => continue,
        };
        if bucket["disabled"].as_bool() == Some(true) {
            note = Some(format!("No {label} window reported as active."));
            continue;
        }
        let Some(remaining) = bucket["remaining_fraction"].as_f64() else {
            continue;
        };
        windows.push(UsageWindow {
            window_minutes,
            used_percent: ((1.0 - remaining.clamp(0.0, 1.0)) * 100.0).round() as u8,
            resets_at: bucket["reset_time"]
                .as_str()
                .and_then(|time| DateTime::parse_from_rfc3339(time).ok())
                .map(|time| time.timestamp()),
        });
    }
    windows.sort_by_key(|window| window.window_minutes);
    UsageGroup {
        name: group["name"].as_str().map(str::to_owned),
        note,
        windows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn turns_remaining_shares_into_used_percent() {
        let limits = parse(&json!({"command": {"data": {"groups": [{
            "name": "Gemini Models",
            "buckets": [
                {"window": "weekly", "remaining_fraction": 0, "reset_time": "2026-12-20T07:51:42Z"},
                {"window": "5h", "disabled": true, "remaining_fraction": 1}
            ]
        }, {
            "name": "Claude and GPT models",
            "buckets": [
                {"window": "weekly", "remaining_fraction": 0.75},
                {"window": "5h", "remaining_fraction": 1}
            ]
        }]}}}))
        .unwrap();

        let gemini = &limits.groups[0];
        assert_eq!(gemini.windows.len(), 1);
        assert_eq!(gemini.windows[0].used_percent, 100);
        assert_eq!(gemini.windows[0].resets_at, Some(1797753102));
        assert!(gemini.note.as_deref().unwrap().contains("5-hour"));
        let other = &limits.groups[1].windows;
        assert_eq!((other[0].window_minutes, other[1].used_percent), (300, 25));
    }

    #[test]
    fn detects_a_signed_out_error() {
        assert!(is_signed_out(&anyhow::anyhow!(
            "Please sign in to continue"
        )));
        assert!(!is_signed_out(&anyhow::anyhow!("network unreachable")));
    }
}
