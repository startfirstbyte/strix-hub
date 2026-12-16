//! Claude Code's local `/usage` command, which calls no model.

use std::{path::Path, process::Stdio};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveTime, TimeZone};
use serde_json::Value;

use super::{Limits, UsageGroup, UsageWindow};
use crate::agents::cli;

const SESSION_MINUTES: u32 = 5 * 60;
const WEEK_MINUTES: u32 = 7 * 24 * 60;

pub(super) async fn limits(program: &Path) -> Result<Limits> {
    let mut command = cli::command(program);
    // A CLI without the local command would send `/usage` as a prompt, so ask for the cheapest model.
    command
        .args([
            "-p",
            "/usage",
            "--output-format",
            "json",
            "--model",
            "haiku",
        ])
        .args(["--no-session-persistence", "--strict-mcp-config"])
        .current_dir(super::probe_folder())
        .stdin(Stdio::null());
    let output = command.output().await?;
    let reply: Value =
        serde_json::from_slice(&output.stdout).context("Claude Code did not return JSON")?;
    let report = reply["result"]
        .as_str()
        .context("Claude Code returned no usage report")?;
    parse(report, Local::now())
}

fn parse(report: &str, now: DateTime<Local>) -> Result<Limits> {
    let mut shared = UsageGroup::default();
    let mut scoped = Vec::new();
    for line in report.lines() {
        let Some((title, detail)) = line.trim().split_once(':') else {
            continue;
        };
        let (window_minutes, scope) = match title {
            "Current session" => (SESSION_MINUTES, None),
            "Current week (all models)" => (WEEK_MINUTES, None),
            _ => match title
                .strip_prefix("Current week (")
                .and_then(|rest| rest.strip_suffix(')'))
            {
                Some(scope) => (WEEK_MINUTES, Some(scope)),
                None => continue,
            },
        };
        let Some(used_percent) = detail
            .split_once("% used")
            .and_then(|(percent, _)| percent.trim().parse::<u8>().ok())
        else {
            continue;
        };
        let window = UsageWindow {
            window_minutes,
            used_percent,
            resets_at: detail
                .split_once("resets ")
                .and_then(|(_, reset)| reset_time(reset, now)),
        };
        match scope {
            None => shared.windows.push(window),
            Some(scope) => scoped.push(UsageGroup {
                name: Some(scope.to_owned()),
                note: None,
                windows: vec![window],
            }),
        }
    }
    if shared.windows.is_empty() {
        bail!("Claude Code reported no usage limits");
    }
    let plan = report
        .contains("using your subscription")
        .then(|| "Subscription".to_owned());
    let mut groups = vec![shared];
    groups.append(&mut scoped);
    Ok(Limits { plan, groups })
}

/// Reads `Dec 16, 8:10pm (Zone)` or `8pm (Zone)`. The CLI prints this machine's local time.
pub(crate) fn reset_time(text: &str, now: DateTime<Local>) -> Option<i64> {
    let text = text.split(" (").next()?.trim();
    let (date, time) = match text.split_once(", ") {
        Some((date, time)) => (Some(date), time),
        None => (None, text),
    };
    let time = clock_time(time)?;
    let local = |day: NaiveDate| Local.from_local_datetime(&day.and_time(time)).earliest();
    let Some(date) = date else {
        let today = local(now.date_naive())?;
        let next = if today < now {
            today + Duration::days(1)
        } else {
            today
        };
        return Some(next.timestamp());
    };
    // The report has no year, so take the one that puts the reset nearest to now.
    (now.year() - 1..=now.year() + 1)
        .filter_map(|year| NaiveDate::parse_from_str(&format!("{date} {year}"), "%b %d %Y").ok())
        .filter_map(local)
        .min_by_key(|reset| (*reset - now).num_seconds().abs())
        .map(|reset| reset.timestamp())
}

fn clock_time(text: &str) -> Option<NaiveTime> {
    let (clock, afternoon) = match text.strip_suffix("pm") {
        Some(clock) => (clock, true),
        None => (text.strip_suffix("am")?, false),
    };
    let clock = clock.trim_end();
    let (hour, minute) = clock.split_once(':').unwrap_or((clock, "0"));
    let hour = hour
        .parse::<u32>()
        .ok()
        .filter(|hour| (1..=12).contains(hour))?;
    let hour = hour % 12 + if afternoon { 12 } else { 0 };
    NaiveTime::from_hms_opt(hour, minute.parse().ok()?, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(year, month, day, hour, minute, 0)
            .unwrap()
    }

    #[test]
    fn reads_session_week_and_scoped_limits() {
        let report = "You are currently using your subscription to power your Claude Code usage\n\n\
            Current session: 86% used · 3h 45m of 5h · resets Dec 16, 8:10pm (Asia/Ho_Chi_Minh)\n\
            Current week (all models): 69% used · day 4 of 7 · resets Jan 2, 1am (Asia/Ho_Chi_Minh)\n\
            Current week (Opus): 0% used\n\n\
            What's contributing to your usage?\n  88%  Check which models your subagents use";
        let limits = parse(report, at(2026, 12, 16, 18, 0)).unwrap();

        assert_eq!(limits.plan.as_deref(), Some("Subscription"));
        assert_eq!(limits.groups.len(), 2);
        let [session, week] = limits.groups[0].windows.as_slice() else {
            panic!("expected two shared windows");
        };
        assert_eq!((session.window_minutes, session.used_percent), (300, 86));
        assert_eq!(
            session.resets_at,
            Some(at(2026, 12, 16, 20, 10).timestamp())
        );
        assert_eq!(week.resets_at, Some(at(2027, 1, 2, 1, 0).timestamp()));
        assert_eq!(limits.groups[1].name.as_deref(), Some("Opus"));
        assert_eq!(limits.groups[1].windows[0].resets_at, None);
    }

    #[test]
    fn reads_a_reset_without_a_date_as_the_next_one() {
        let now = at(2026, 12, 16, 22, 0);
        assert_eq!(
            reset_time("12am (Zone)", now),
            Some(at(2026, 12, 17, 0, 0).timestamp())
        );
    }

    #[test]
    fn rejects_a_report_without_limits() {
        assert!(parse("Total cost: $0.10", at(2026, 12, 16, 18, 0)).is_err());
    }
}
