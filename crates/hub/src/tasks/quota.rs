use std::collections::HashMap;

use anyhow::Result;
use chrono::{DateTime, Local};
use rusqlite::{Connection, params};

use super::WaitReason;

/// How long a usage limit without a reported reset keeps a member from being Master.
const UNKNOWN_LIMIT_SECS: i64 = 60 * 60;

pub(crate) fn record_failure(
    conn: &Connection,
    room_id: i64,
    member_id: i64,
    error: &str,
) -> Result<()> {
    if let Some(reset) = reset_at(error, Local::now()) {
        let updated = conn.execute(
            "UPDATE members SET quota_until = ?1
             WHERE id = ?2 AND (quota_until IS NULL OR quota_until < ?1)",
            params![reset, member_id],
        )?;
        if updated != 0 {
            tracing::info!(target: super::LOG_TARGET, room = room_id, member = member_id,
                quota_until = reset, "Recorded provider quota reset");
        }
    } else if WaitReason::is_usage_limit(error) {
        let updated = conn.execute(
            "UPDATE members SET exhausted_until = unixepoch() + ?1
             WHERE id = ?2
               AND (exhausted_until IS NULL OR exhausted_until < unixepoch() + ?1)",
            params![UNKNOWN_LIMIT_SECS, member_id],
        )?;
        if updated != 0 {
            tracing::info!(target: super::LOG_TARGET, room = room_id, member = member_id,
                "Recorded provider usage limit without a reset time");
        }
    }
    Ok(())
}

pub(super) fn record_task_failure(conn: &Connection, task: i64, member: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO task_quota_failures(task_id, member_id, unknown_resets)
         SELECT ?1, id, CASE WHEN quota_until > unixepoch() THEN 0 ELSE 1 END
         FROM members WHERE id = ?2
         ON CONFLICT(task_id, member_id) DO UPDATE SET unknown_resets =
            CASE WHEN excluded.unknown_resets = 0 THEN 0 ELSE min(unknown_resets + 1, 2) END",
        params![task, member],
    )?;
    conn.execute(
        "UPDATE inbox SET wake = 0, delivered_at = COALESCE(delivered_at, unixepoch())
         WHERE member_id = ?2 AND wake = 1
           AND message_id IN (SELECT id FROM messages WHERE task_id = ?1)",
        params![task, member],
    )?;
    crate::permissions::expire_task_permissions(conn, task, member)?;
    Ok(())
}

pub(super) fn task_failures(conn: &Connection, task: i64) -> Result<HashMap<i64, u32>> {
    Ok(conn
        .prepare_cached(
            "SELECT member_id, unknown_resets FROM task_quota_failures WHERE task_id = ?1",
        )?
        .query_map([task], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Clear a member's quota after manual recovery and recheck work held by it.
pub(crate) fn clear_after_recovery(
    conn: &Connection,
    room_id: i64,
    member_id: i64,
) -> Result<Vec<i64>> {
    let cleared = conn.execute(
        "UPDATE members SET quota_until = NULL, exhausted_until = NULL
         WHERE id = ?1 AND (quota_until IS NOT NULL OR exhausted_until IS NOT NULL)",
        [member_id],
    )?;
    let reopened = conn.execute(
        "UPDATE task_quota_failures SET unknown_resets = 0
         WHERE member_id = ?1 AND unknown_resets > 0
           AND task_id IN (SELECT id FROM tasks WHERE status = 'todo')",
        [member_id],
    )?;
    if cleared == 0 && reopened == 0 {
        return Ok(Vec::new());
    }
    tracing::debug!(target: super::LOG_TARGET, room = room_id, member = member_id,
        "Cleared provider quota after manual recovery");
    let open_labels_room: bool = conn.query_row(
        "SELECT status = 'open' FROM rooms WHERE id = ?1",
        [room_id],
        |row| row.get(0),
    )?;
    if open_labels_room {
        super::dispatch::dispatch_and_report(conn, room_id)
    } else {
        Ok(Vec::new())
    }
}

/// Read a provider-reported reset in Unix seconds from a classified failure.
fn reset_at(error: &str, now: DateTime<Local>) -> Option<i64> {
    WaitReason::from_failure(error)?;
    let error = error.to_ascii_lowercase();
    let reset = ["resets in ", "try again in ", "retry after "]
        .iter()
        .find_map(|marker| error.split_once(marker))
        .and_then(|(_, duration)| relative_seconds(duration))
        .and_then(|seconds| now.timestamp().checked_add(seconds))
        .or_else(|| absolute_reset(&error, now))?;
    (reset > now.timestamp()).then_some(reset)
}

fn absolute_reset(error: &str, now: DateTime<Local>) -> Option<i64> {
    let reset = ["resets at ", "try again at ", "resets "]
        .iter()
        .find_map(|marker| error.split_once(marker))?
        .1
        .split(['\n', '·'])
        .next()?
        .trim()
        .trim_end_matches('.');
    let first_word = reset.split_whitespace().next()?;
    DateTime::parse_from_rfc3339(&first_word.to_ascii_uppercase())
        .ok()
        .map(|time| time.timestamp())
        .or_else(|| crate::agents::claude_reset_time(reset, now))
}

/// Parse compact and spelled-out durations, including hours followed by minutes.
fn relative_seconds(mut duration: &str) -> Option<i64> {
    let mut total = 0_i64;
    loop {
        duration = duration.trim_start();
        let digits = duration.bytes().take_while(u8::is_ascii_digit).count();
        let amount: i64 = duration.get(..digits)?.parse().ok()?;
        duration = duration[digits..].trim_start();
        let letters = duration.bytes().take_while(u8::is_ascii_alphabetic).count();
        let multiplier = match &duration[..letters] {
            "s" | "sec" | "secs" | "second" | "seconds" => 1,
            "m" | "min" | "mins" | "minute" | "minutes" => 60,
            "h" | "hr" | "hrs" | "hour" | "hours" => 3600,
            "d" | "day" | "days" => 86_400,
            _ => return None,
        };
        total = total.checked_add(amount.checked_mul(multiplier)?)?;
        duration = &duration[letters..];
        if !duration
            .trim_start()
            .starts_with(|ch: char| ch.is_ascii_digit())
        {
            return Some(total);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn reads_reset_from_claude_quota_notice() {
        let now = Local.with_ymd_and_hms(2026, 12, 16, 22, 0, 0).unwrap();
        let reset = Local.with_ymd_and_hms(2026, 12, 17, 0, 20, 0).unwrap();
        assert_eq!(
            reset_at(
                "Claude could not run: You've hit your 5-hour limit · resets 12:20am (Asia/Saigon) · out of usage credits",
                now,
            ),
            Some(reset.timestamp())
        );
        for notice in [
            "You've hit your 5-hour limit · resets 12:20am · Contact support",
            "You've hit your weekly limit · resets 12:20am",
            "Out of usage credits · resets 12:20am",
        ] {
            assert_eq!(reset_at(notice, now), Some(reset.timestamp()), "{notice}");
        }
        assert_eq!(
            reset_at("You hit your retry button · resets 12:20am", now),
            None
        );
    }

    #[test]
    fn reads_relative_and_absolute_resets_from_limit_failures() {
        let now = Local.with_ymd_and_hms(2026, 12, 16, 22, 0, 0).unwrap();
        assert_eq!(
            reset_at("You've hit your limit · resets 12am (Local)", now),
            Some(now.timestamp() + 7200)
        );
        assert_eq!(
            reset_at("Usage limit reached. Try again at 11:30 PM.", now),
            Some(now.timestamp() + 5400)
        );
        assert_eq!(
            reset_at("Individual quota reached. Resets in 2h 30m", now),
            Some(now.timestamp() + 9000)
        );
        assert_eq!(
            reset_at("Quota exceeded. Resets at 2027-01-01T00:00:00Z", now),
            Some(1_798_761_600)
        );
        assert_eq!(
            reset_at("Quota exceeded. Resets at 2020-01-01T00:00:00Z", now),
            None
        );
        assert_eq!(reset_at("Quota exceeded. Try again in an hour.", now), None);
    }
}
