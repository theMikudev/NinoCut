//! Lazy marketplace index freshness schedule helpers.
//!
//! Pure time and RFC 3339 parsing helpers for the cached main marketplace index
//! schedule. The schedule mirrors the hourly GitHub Actions workflow
//! `.github/workflows/plugin-marketplace.yml` (`0 * * * *`) and waits 30
//! minutes after the next inferred hourly index run before another remote
//! check is allowed.

use serde::{Deserialize, Serialize};

/// Cached schedule state file name written beside `marketplace.json`.
pub const CACHE_SCHEDULE_FILE: &str = "schedule.json";
/// Schema identifier for the cached schedule state file.
pub const CACHE_SCHEDULE_SCHEMA: &str = "ninocut.marketplace-schedule/v1";
/// Workflow file name of the hourly Plugin Marketplace Index workflow.
pub const MARKETPLACE_WORKFLOW_FILE: &str = "plugin-marketplace.yml";
/// Display name of the hourly Plugin Marketplace Index workflow.
pub const MARKETPLACE_WORKFLOW_NAME: &str = "Plugin Marketplace Index";
/// Default interval between scheduled marketplace index runs (hourly).
pub const INDEX_INTERVAL_SECONDS: i64 = 60 * 60;
/// Buffer after the next inferred index run before another remote check.
pub const REFRESH_BUFFER_SECONDS: i64 = 30 * 60;
/// Maximum accepted cached schedule state file size.
pub const MAX_SCHEDULE_BYTES: u64 = 16 * 1024;
/// Maximum accepted GitHub Actions workflow runs API response size.
pub const MAX_ACTIONS_RESPONSE_BYTES: u64 = 256 * 1024;
/// Tolerance for workflow timestamps slightly ahead of the local clock.
pub const MAX_CLOCK_SKEW_SECONDS: i64 = 5 * 60;
/// Schedule source when the next check was inferred from a recent workflow run.
pub const SCHEDULE_SOURCE_ACTIONS: &str = "github-actions";
/// Schedule source when the local hourly fallback was used.
pub const SCHEDULE_SOURCE_LOCAL: &str = "local-fallback";
/// Schedule source when an automatic remote check failed offline.
pub const SCHEDULE_SOURCE_OFFLINE: &str = "offline-fallback";

/// Cached marketplace index freshness schedule state written beside
/// `marketplace.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CacheSchedule {
    pub schema: String,
    pub repository: String,
    #[serde(rename = "ref")]
    pub reference: String,
    pub last_checked_unix: i64,
    pub next_check_unix: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_run_unix: Option<i64>,
    pub source: String,
}

/// Returns the start of the UTC hour containing `unix_seconds`.
#[must_use]
pub fn floor_hour_unix(unix_seconds: i64) -> i64 {
    unix_seconds.div_euclid(INDEX_INTERVAL_SECONDS) * INDEX_INTERVAL_SECONDS
}

/// Returns the next top-of-hour UTC timestamp strictly after `unix_seconds`.
#[must_use]
pub fn next_top_of_hour_unix(unix_seconds: i64) -> i64 {
    floor_hour_unix(unix_seconds).saturating_add(INDEX_INTERVAL_SECONDS)
}

/// Returns the local schedule fallback: next top-of-hour plus the 30 minute
/// index buffer.
#[must_use]
pub fn next_local_check_unix(now_unix: i64) -> i64 {
    next_top_of_hour_unix(now_unix).saturating_add(REFRESH_BUFFER_SECONDS)
}

/// Computes the next allowed remote check from the latest workflow run
/// timestamp.
///
/// A valid run timestamp infers the next hourly index time as the following
/// top-of-hour and allows the next check 30 minutes later. Missing, stale
/// (already-passed next check), or future-skewed timestamps fall back to the
/// local next top-of-hour plus 30 minutes schedule.
#[must_use]
pub fn next_check_from_latest_run(
    now_unix: i64,
    latest_run_unix: Option<i64>,
) -> (i64, &'static str, Option<i64>) {
    if let Some(run_unix) = latest_run_unix {
        if run_unix <= now_unix.saturating_add(MAX_CLOCK_SKEW_SECONDS) {
            let next_index = floor_hour_unix(run_unix).saturating_add(INDEX_INTERVAL_SECONDS);
            let next_check = next_index.saturating_add(REFRESH_BUFFER_SECONDS);
            if next_check > now_unix {
                return (next_check, SCHEDULE_SOURCE_ACTIONS, Some(run_unix));
            }
        }
    }
    (next_local_check_unix(now_unix), SCHEDULE_SOURCE_LOCAL, None)
}

/// Parses an RFC 3339 timestamp with a `Z` or `+HH:MM`/`-HH:MM` offset into
/// UTC Unix seconds. Fractional seconds are accepted and truncated.
#[must_use]
pub fn parse_rfc3339_unix(value: &str) -> Option<i64> {
    let value = value.trim();
    let bytes = value.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    if bytes[4] != b'-' || bytes[7] != b'-' || bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    if !matches!(bytes[10], b'T' | b't' | b' ') {
        return None;
    }
    let year = parse_digits(&bytes[0..4])?;
    let month = parse_digits(&bytes[5..7])?;
    let day = parse_digits(&bytes[8..10])?;
    let hour = parse_digits(&bytes[11..13])?;
    let minute = parse_digits(&bytes[14..16])?;
    let second = parse_digits(&bytes[17..19])?;
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=days_in_month(year, month)?).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let mut index = 19;
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        let start = index;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
        if index == start || index - start > 9 {
            return None;
        }
    }
    let rest = &bytes[index..];
    let offset_seconds: i64 = if rest.len() == 1 && matches!(rest[0], b'Z' | b'z') {
        0
    } else if rest.len() == 6
        && matches!(rest[0], b'+' | b'-')
        && rest[3] == b':'
    {
        let offset_hours = parse_digits(&rest[1..3])?;
        let offset_minutes = parse_digits(&rest[4..6])?;
        if offset_hours > 23 || offset_minutes > 59 {
            return None;
        }
        let magnitude = offset_hours * 3600 + offset_minutes * 60;
        if rest[0] == b'-' {
            -magnitude
        } else {
            magnitude
        }
    } else {
        return None;
    };
    let days = days_from_civil(year, month, day);
    let seconds = days
        .checked_mul(86_400)?
        .checked_add(hour * 3600 + minute * 60 + second)?
        .checked_sub(offset_seconds)?;
    Some(seconds)
}

fn parse_digits(bytes: &[u8]) -> Option<i64> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let mut value = 0i64;
    for byte in bytes {
        value = value * 10 + i64::from(byte - b'0');
    }
    Some(value)
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> Option<i64> {
    Some(match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => return None,
    })
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let shifted_month = (month + 9) % 12;
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era =
        year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::{
        next_check_from_latest_run, next_local_check_unix, next_top_of_hour_unix,
        parse_rfc3339_unix, SCHEDULE_SOURCE_ACTIONS, SCHEDULE_SOURCE_LOCAL,
    };

    const T_22_00: i64 = 1_797_717_600;
    const T_22_10: i64 = 1_797_718_200;
    const T_23_30: i64 = 1_797_723_000;
    const T_23_40: i64 = 1_797_723_600;
    const T_00_30: i64 = T_23_30 + 3600;

    #[test]
    fn parses_rfc3339_timestamps_and_offsets() {
        assert_eq!(parse_rfc3339_unix("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339_unix("2000-01-01T00:00:00Z"), Some(946_684_800));
        assert_eq!(parse_rfc3339_unix("2026-12-19T22:00:00Z"), Some(T_22_00));
        assert_eq!(parse_rfc3339_unix("2026-12-19T22:00:00.987Z"), Some(T_22_00));
        assert_eq!(
            parse_rfc3339_unix("2026-12-19T23:00:00+01:00"),
            Some(T_22_00)
        );
        assert_eq!(
            parse_rfc3339_unix("2026-12-19T17:00:00-05:00"),
            Some(T_22_00)
        );
        assert_eq!(
            parse_rfc3339_unix("2024-02-29T12:34:56Z"),
            Some(1_709_210_096)
        );
        assert_eq!(parse_rfc3339_unix("2023-02-29T12:34:56Z"), None);
        assert_eq!(parse_rfc3339_unix("2026-12-19T24:00:00Z"), None);
        assert_eq!(parse_rfc3339_unix("2026-12-19T22:00:00"), None);
        assert_eq!(parse_rfc3339_unix("2026-12-19T22:00:00+25:00"), None);
        assert_eq!(parse_rfc3339_unix("not-a-timestamp"), None);
    }

    #[test]
    fn computes_hourly_schedule_with_half_hour_buffer() {
        assert_eq!(next_top_of_hour_unix(T_22_10), T_22_00 + 3600);
        assert_eq!(next_local_check_unix(T_22_10), T_23_30);
        assert_eq!(next_local_check_unix(T_23_30), T_00_30);

        // Latest run at 22:00 -> next index ~23:00 -> allowed at 23:30.
        assert_eq!(
            next_check_from_latest_run(T_22_10, Some(T_22_00)),
            (T_23_30, SCHEDULE_SOURCE_ACTIONS, Some(T_22_00))
        );
        // A run at 22:00:37 still infers the 23:00 top-of-hour index.
        assert_eq!(
            next_check_from_latest_run(T_22_10, Some(T_22_00 + 37)),
            (T_23_30, SCHEDULE_SOURCE_ACTIONS, Some(T_22_00 + 37))
        );
        // Missing Actions run falls back to the local hourly schedule.
        assert_eq!(
            next_check_from_latest_run(T_22_10, None),
            (T_23_30, SCHEDULE_SOURCE_LOCAL, None)
        );
        // Stale run whose inferred next check already passed uses fallback.
        assert_eq!(
            next_check_from_latest_run(T_22_10, Some(T_22_00 - 7200)),
            (T_23_30, SCHEDULE_SOURCE_LOCAL, None)
        );
        assert_eq!(
            next_check_from_latest_run(T_23_40, Some(T_22_00)),
            (T_00_30, SCHEDULE_SOURCE_LOCAL, None)
        );
        // Far-future timestamp skew is ignored.
        assert_eq!(
            next_check_from_latest_run(T_22_10, Some(T_23_30)),
            (T_23_30, SCHEDULE_SOURCE_LOCAL, None)
        );
    }
}
