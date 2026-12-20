//! Canonical RFC3339 timestamp parser (with fractional seconds & timezone offsets)
//! and deterministic relative-time bucketing for iOS & Android parity (`MIG-20`).

use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

const MS_PER_SECOND: i64 = 1_000;
const MS_PER_MINUTE: i64 = 60 * MS_PER_SECOND;
const MS_PER_HOUR: i64 = 60 * MS_PER_MINUTE;
const MS_PER_DAY: i64 = 24 * MS_PER_HOUR;

/// Deterministic relative-time bucket for localized iOS & Android rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RelativeTimeBucket {
    JustNow,
    MinutesAgo { minutes: u32 },
    HoursAgo { hours: u32 },
    Yesterday,
    DaysAgo { days: u32 },
    Date { year: i32, month: u8, day: u8 },
}

/// Parses an RFC3339 timestamp (`YYYY-MM-DD[T|t| ]HH:MM:SS[.f...](Z|z|+HH:MM|-HH:MM)`) into
/// Unix epoch milliseconds. Rejects invalid calendar dates, out-of-range offsets, and trailing text.
pub fn parse_rfc3339_ms(input: &str) -> Option<i64> {
    let s = input.trim();
    let bytes = s.as_bytes();
    if bytes.len() < 20 {
        return None;
    }

    let year = parse_digits(bytes, 0, 4)? as i32;
    if bytes[4] != b'-' {
        return None;
    }
    let month = parse_digits(bytes, 5, 2)? as u8;
    if bytes[7] != b'-' {
        return None;
    }
    let day = parse_digits(bytes, 8, 2)? as u8;
    if !matches!(bytes[10], b'T' | b't' | b' ') {
        return None;
    }
    let hour = parse_digits(bytes, 11, 2)? as u8;
    if bytes[13] != b':' {
        return None;
    }
    let minute = parse_digits(bytes, 14, 2)? as u8;
    if bytes[16] != b':' {
        return None;
    }
    let raw_second = parse_digits(bytes, 17, 2)? as u8;

    if !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || raw_second > 60
    {
        return None;
    }
    let second = raw_second.min(59);

    let mut pos = 19usize;
    let mut millis: i64 = 0;
    if pos < bytes.len() && bytes[pos] == b'.' {
        pos += 1;
        let frac_start = pos;
        let mut scale: i64 = 100;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() {
            let digit = (bytes[pos] - b'0') as i64;
            if scale > 0 {
                millis += digit * scale;
                scale /= 10;
            }
            pos += 1;
        }
        // Require at least one fractional digit after `.` (and bound against pathological inputs).
        if pos == frac_start || pos - frac_start > 9 {
            return None;
        }
    }

    if pos >= bytes.len() {
        return None;
    }

    let offset_seconds: i64 = match bytes[pos] {
        b'Z' | b'z' => {
            pos += 1;
            0
        }
        sign @ (b'+' | b'-') => {
            if pos + 6 != bytes.len() || bytes[pos + 3] != b':' {
                return None;
            }
            let off_h = parse_digits(bytes, pos + 1, 2)? as i64;
            let off_m = parse_digits(bytes, pos + 4, 2)? as i64;
            if off_h > 23 || off_m > 59 {
                return None;
            }
            pos += 6;
            let total = off_h * 3_600 + off_m * 60;
            if sign == b'+' { total } else { -total }
        }
        _ => return None,
    };

    if pos != bytes.len() {
        return None;
    }

    let days = days_from_civil(year, month, day);
    let secs = days
        .checked_mul(86_400)?
        .checked_add(i64::from(hour) * 3_600 + i64::from(minute) * 60 + i64::from(second))?
        .checked_sub(offset_seconds)?;
    secs.checked_mul(MS_PER_SECOND)?.checked_add(millis)
}

/// Compares two RFC3339 timestamps by Unix instant (falling back to 0 for unparseable strings,
/// matching RN `compareTimestamps`).
pub fn compare_rfc3339(left: &str, right: &str) -> Ordering {
    let l = parse_rfc3339_ms(left).unwrap_or(0);
    let r = parse_rfc3339_ms(right).unwrap_or(0);
    l.cmp(&r)
}

/// Classifies an epoch millisecond timestamp relative to `now_ms` into a deterministic bucket.
pub fn classify_relative_time(timestamp_ms: i64, now_ms: i64) -> RelativeTimeBucket {
    let delta_ms = now_ms.saturating_sub(timestamp_ms).max(0);
    if delta_ms < MS_PER_MINUTE {
        return RelativeTimeBucket::JustNow;
    }
    if delta_ms < MS_PER_HOUR {
        return RelativeTimeBucket::MinutesAgo {
            minutes: (delta_ms / MS_PER_MINUTE) as u32,
        };
    }
    if delta_ms < MS_PER_DAY {
        return RelativeTimeBucket::HoursAgo {
            hours: (delta_ms / MS_PER_HOUR) as u32,
        };
    }
    let days = delta_ms / MS_PER_DAY;
    if days == 1 {
        return RelativeTimeBucket::Yesterday;
    }
    if days < 7 {
        return RelativeTimeBucket::DaysAgo { days: days as u32 };
    }
    let utc_days = timestamp_ms.div_euclid(MS_PER_DAY);
    let (year, month, day) = civil_from_days(utc_days);
    RelativeTimeBucket::Date { year, month, day }
}

/// Parses an RFC3339 string and classifies it relative to `now_ms`.
pub fn classify_relative_time_rfc3339(input: &str, now_ms: i64) -> Option<RelativeTimeBucket> {
    parse_rfc3339_ms(input).map(|ms| classify_relative_time(ms, now_ms))
}

/// Compact RN-parity relative label (`"<1m"`, `"Nm"`, `"Nh"`, `"Nd"`), matching `lib/time.ts`.
pub fn compact_relative_label(timestamp_ms: Option<i64>, now_ms: i64) -> String {
    let Some(ts) = timestamp_ms else {
        return "<1m".to_owned();
    };
    let delta_seconds = now_ms.saturating_sub(ts).max(0) / MS_PER_SECOND;
    if delta_seconds < 60 {
        return "<1m".to_owned();
    }
    let delta_minutes = delta_seconds / 60;
    if delta_minutes < 60 {
        return format!("{delta_minutes}m");
    }
    let delta_hours = delta_minutes / 60;
    if delta_hours < 24 {
        return format!("{delta_hours}h");
    }
    format!("{}d", delta_hours / 24)
}

/// Milliseconds until the compact relative-time label next changes (capped at 1 day / 86_400_000 ms),
/// matching RN `msUntilRelativeTimeChange`.
pub fn ms_until_relative_time_change(timestamp_ms: i64, now_ms: i64) -> i64 {
    let ts = i128::from(timestamp_ms);
    let now = i128::from(now_ms);
    let elapsed = (now - ts).max(0);
    let unit: i128 = if elapsed < i128::from(MS_PER_HOUR) {
        i128::from(MS_PER_MINUTE)
    } else if elapsed < i128::from(MS_PER_DAY) {
        i128::from(MS_PER_HOUR)
    } else {
        i128::from(MS_PER_DAY)
    };
    let next_change = ts + (elapsed / unit + 1) * unit;
    let delay = (next_change - now).clamp(0, i128::from(MS_PER_DAY));
    delay as i64
}

fn parse_digits(bytes: &[u8], start: usize, len: usize) -> Option<u32> {
    if start + len > bytes.len() {
        return None;
    }
    let mut acc: u32 = 0;
    for &b in &bytes[start..start + len] {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc * 10 + u32::from(b - b'0');
    }
    Some(acc)
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Howard Hinnant's proleptic Gregorian days-since-1970-01-01 formula.
fn days_from_civil(year: i32, month: u8, day: u8) -> i64 {
    let y = i64::from(year) - if month <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y - era * 400; // [0, 399]
    let m = i64::from(month);
    let d = i64::from(day);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1; // [0, 365]
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy; // [0, 146096]
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`]: returns `(year, month, day)` in UTC.
fn civil_from_days(days_since_epoch: i64) -> (i32, u8, u8) {
    let z = days_since_epoch + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = mp + if mp < 10 { 3 } else { -9 }; // [1, 12]
    let year = y + if m <= 2 { 1 } else { 0 };
    (year as i32, m as u8, d as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rfc3339_utc_fractional_and_timezone_offsets() {
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00.5Z"), Some(500));
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00.05Z"), Some(50));
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00.123456Z"), Some(123));
        assert_eq!(
            parse_rfc3339_ms("2026-06-02T09:00:00+09:00"),
            parse_rfc3339_ms("2026-06-02T00:00:00Z")
        );
        assert_eq!(
            parse_rfc3339_ms("2026-06-01T20:00:00-04:00"),
            parse_rfc3339_ms("2026-06-02T00:00:00Z")
        );
        // Leap day valid in 2024, invalid in 2026.
        assert!(parse_rfc3339_ms("2024-02-29T12:00:00Z").is_some());
        assert_eq!(parse_rfc3339_ms("2026-02-29T12:00:00Z"), None);
        assert_eq!(parse_rfc3339_ms("2026-13-01T00:00:00Z"), None);
        assert_eq!(parse_rfc3339_ms("not-a-timestamp"), None);
        assert_eq!(parse_rfc3339_ms("2026-06-02T00:00:00Zextra"), None);
        assert_eq!(parse_rfc3339_ms("2026-06-02T00:00:00.Z"), None);
    }

    #[test]
    fn classifies_relative_time_buckets_deterministically() {
        let now = parse_rfc3339_ms("2026-06-10T12:00:00Z").unwrap();
        assert_eq!(
            classify_relative_time(now - 30_000, now),
            RelativeTimeBucket::JustNow
        );
        // Future clock skew clamps to JustNow.
        assert_eq!(
            classify_relative_time(now + 120_000, now),
            RelativeTimeBucket::JustNow
        );
        assert_eq!(
            classify_relative_time(now - 5 * 60_000, now),
            RelativeTimeBucket::MinutesAgo { minutes: 5 }
        );
        assert_eq!(
            classify_relative_time(now - 3 * 3_600_000, now),
            RelativeTimeBucket::HoursAgo { hours: 3 }
        );
        assert_eq!(
            classify_relative_time(now - 26 * 3_600_000, now),
            RelativeTimeBucket::Yesterday
        );
        assert_eq!(
            classify_relative_time(now - 4 * 86_400_000, now),
            RelativeTimeBucket::DaysAgo { days: 4 }
        );
        assert_eq!(
            classify_relative_time(now - 10 * 86_400_000, now),
            RelativeTimeBucket::Date {
                year: 2026,
                month: 5,
                day: 31
            }
        );
        assert_eq!(
            classify_relative_time_rfc3339("2026-05-31T12:00:00Z", now),
            Some(RelativeTimeBucket::Date {
                year: 2026,
                month: 5,
                day: 31
            })
        );
    }

    #[test]
    fn compact_label_and_next_tick_match_rn_time_ts() {
        let now = parse_rfc3339_ms("2026-06-10T12:00:00Z").unwrap();
        assert_eq!(compact_relative_label(None, now), "<1m");
        assert_eq!(compact_relative_label(Some(now - 59_000), now), "<1m");
        assert_eq!(compact_relative_label(Some(now - 60_000), now), "1m");
        assert_eq!(compact_relative_label(Some(now - 7_200_000), now), "2h");
        assert_eq!(compact_relative_label(Some(now - 172_800_000), now), "2d");

        assert_eq!(ms_until_relative_time_change(now - 15_000, now), 45_000);
        assert_eq!(
            ms_until_relative_time_change(now - 3_600_000 - 1_000, now),
            3_599_000
        );
        // Far-future timestamp capped at 1 day (86_400_000 ms).
        assert_eq!(
            ms_until_relative_time_change(now + 10 * 86_400_000, now),
            86_400_000
        );
    }

    #[test]
    fn compare_rfc3339_orders_by_instant_not_lexicographic_text() {
        assert_eq!(
            compare_rfc3339("2026-06-02T01:00:00+02:00", "2026-06-02T00:00:00Z"),
            Ordering::Less
        );
    }
}
