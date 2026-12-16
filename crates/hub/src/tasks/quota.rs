use anyhow::Result;
use chrono::{DateTime, Local};
use rusqlite::{Connection, params};

use super::WaitReason;

pub(super) fn record_failure(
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
    }
    Ok(())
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
        .lines()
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
pub(crate) fn relative_seconds(mut duration: &str) -> Option<i64> {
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
