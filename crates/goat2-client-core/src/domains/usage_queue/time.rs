//! Pure RFC3339 timestamp parsing and monotonic/clock-skew-safe reset-countdown calculations.
//!
//! Zero external date-crate dependencies and zero panics on malformed input.

use serde::{Deserialize, Serialize};

use super::UsageQueueError;

const MS_PER_SECOND: i64 = 1_000;
const MS_PER_MINUTE: i64 = 60 * MS_PER_SECOND;
const MS_PER_HOUR: i64 = 60 * MS_PER_MINUTE;
pub(super) const MS_PER_DAY: i64 = 24 * MS_PER_HOUR;
/// Widest offset java.time and Foundation accept.
const MAX_UTC_OFFSET_SECONDS: u32 = 18 * 3_600;

/// Computed quota reset countdown matching iOS `UsageFormatting.swift` & `UsageModels.swift`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetCountdown {
    pub delay_ms: i64,
    pub is_expired: bool,
    pub duration_label: String,
    pub quota_reset_suffix: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub even_pace_remaining_pct: Option<i32>,
}

/// Decomposed UTC civil timestamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UtcDateTime {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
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

/// Howard Hinnant's civil-from-days / days-from-civil algorithm (exact for proleptic Gregorian).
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

/// Converts UTC epoch milliseconds to proleptic Gregorian civil components.
pub fn epoch_ms_to_utc_components(epoch_ms: i64) -> UtcDateTime {
    let days = epoch_ms.div_euclid(MS_PER_DAY);
    let rem_ms = epoch_ms.rem_euclid(MS_PER_DAY);
    let hour = (rem_ms / MS_PER_HOUR) as u8;
    let minute = ((rem_ms % MS_PER_HOUR) / MS_PER_MINUTE) as u8;
    let second = ((rem_ms % MS_PER_MINUTE) / MS_PER_SECOND) as u8;

    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = (mp + if mp < 10 { 3 } else { -9 }) as u8;
    let year = (y + if month <= 2 { 1 } else { 0 }) as i32;

    UtcDateTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
    }
}

fn parse_ascii_digits(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() {
        return None;
    }
    let mut acc: u32 = 0;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add(u32::from(b - b'0'))?;
    }
    Some(acc)
}

/// Parses `YYYY-MM-DD` into days since `1970-01-01`.
pub fn parse_ymd_to_epoch_days(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    let b = trimmed.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let year = i32::try_from(parse_ascii_digits(&b[0..4])?).ok()?;
    let month = u8::try_from(parse_ascii_digits(&b[5..7])?).ok()?;
    let day = u8::try_from(parse_ascii_digits(&b[8..10])?).ok()?;
    if !(1..=12).contains(&month) {
        return None;
    }
    let max_day = days_in_month(year, month);
    if day < 1 || day > max_day {
        return None;
    }
    Some(days_from_civil(year, month, day))
}

/// Parses an RFC3339 timestamp (`YYYY-MM-DD[T|t| ]HH:MM:SS[.frac](Z|z|+HH:MM|-HH:MM)`) into UTC
/// epoch milliseconds.
pub fn parse_rfc3339_epoch_ms(raw: &str) -> Result<i64, UsageQueueError> {
    let trimmed = raw.trim();
    let b = trimmed.as_bytes();
    let invalid = |reason: &str| UsageQueueError::InvalidTimestamp {
        value: raw.to_owned(),
        reason: reason.to_owned(),
    };
    if b.len() < 20 {
        return Err(invalid("too short for RFC3339"));
    }
    if b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b't' | b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return Err(invalid("malformed RFC3339 separators"));
    }

    let year = parse_ascii_digits(&b[0..4])
        .and_then(|v| i32::try_from(v).ok())
        .ok_or_else(|| invalid("invalid year"))?;
    let month = parse_ascii_digits(&b[5..7])
        .and_then(|v| u8::try_from(v).ok())
        .ok_or_else(|| invalid("invalid month"))?;
    let day = parse_ascii_digits(&b[8..10])
        .and_then(|v| u8::try_from(v).ok())
        .ok_or_else(|| invalid("invalid day"))?;
    if !(1..=12).contains(&month) {
        return Err(invalid("month out of range"));
    }
    let max_day = days_in_month(year, month);
    if day < 1 || day > max_day {
        return Err(invalid("day out of range for month"));
    }

    let hour = parse_ascii_digits(&b[11..13]).ok_or_else(|| invalid("invalid hour"))?;
    let minute = parse_ascii_digits(&b[14..16]).ok_or_else(|| invalid("invalid minute"))?;
    let second = parse_ascii_digits(&b[17..19]).ok_or_else(|| invalid("invalid second"))?;
    if hour > 23 || minute > 59 || second > 60 {
        return Err(invalid("time component out of range"));
    }
    // Clamp leap second 60 to 59 for POSIX epoch ms parity.
    let clamped_second = second.min(59);

    let mut idx = 19;
    let mut millis: i64 = 0;
    if idx < b.len() && b[idx] == b'.' {
        idx += 1;
        let frac_start = idx;
        while idx < b.len() && b[idx].is_ascii_digit() {
            idx += 1;
        }
        if idx == frac_start {
            return Err(invalid("empty fractional seconds"));
        }
        let frac_bytes = &b[frac_start..idx];
        let mut scale: i64 = 100;
        for &digit in frac_bytes.iter().take(3) {
            millis += i64::from(digit - b'0') * scale;
            scale /= 10;
        }
    }

    if idx >= b.len() {
        return Err(invalid("missing timezone designator"));
    }
    let offset_ms: i64 = match b[idx] {
        b'Z' | b'z' => {
            if idx + 1 != b.len() {
                return Err(invalid("trailing characters after Z"));
            }
            0
        }
        b'+' | b'-' => {
            let sign: i64 = if b[idx] == b'+' { 1 } else { -1 };
            let rest = &b[idx + 1..];
            if rest.len() != 5 || rest[2] != b':' {
                return Err(invalid("timezone offset must be ±HH:MM"));
            }
            let off_h =
                parse_ascii_digits(&rest[0..2]).ok_or_else(|| invalid("invalid offset hour"))?;
            let off_m =
                parse_ascii_digits(&rest[3..5]).ok_or_else(|| invalid("invalid offset minute"))?;
            if off_h > 23 || off_m > 59 {
                return Err(invalid("timezone offset out of range"));
            }
            sign * (i64::from(off_h) * MS_PER_HOUR + i64::from(off_m) * MS_PER_MINUTE)
        }
        _ => return Err(invalid("invalid timezone designator")),
    };

    let days = days_from_civil(year, month, day);
    let utc_ms = days
        .checked_mul(MS_PER_DAY)
        .and_then(|v| v.checked_add(i64::from(hour) * MS_PER_HOUR))
        .and_then(|v| v.checked_add(i64::from(minute) * MS_PER_MINUTE))
        .and_then(|v| v.checked_add(i64::from(clamped_second) * MS_PER_SECOND))
        .and_then(|v| v.checked_add(millis))
        .and_then(|v| v.checked_sub(offset_ms))
        .ok_or_else(|| invalid("timestamp overflow"))?;
    Ok(utc_ms)
}

/// Calculates a monotonic/clock-skew-safe reset countdown.
///
/// If `observed_at_epoch_ms` is present and `now_epoch_ms < observed_at_epoch_ms`, the effective
/// clock is clamped up to `observed_at_epoch_ms` so backward wall-clock jumps never inflate
/// remaining reset time.
pub fn calculate_reset_countdown(
    resets_at_rfc3339: Option<&str>,
    resets_at_epoch_ms: Option<i64>,
    now_epoch_ms: i64,
    observed_at_epoch_ms: Option<i64>,
    window_duration_mins: Option<i32>,
) -> Result<ResetCountdown, UsageQueueError> {
    let target_ms = match (resets_at_rfc3339, resets_at_epoch_ms) {
        (Some(raw), _) if !raw.trim().is_empty() => parse_rfc3339_epoch_ms(raw)?,
        (_, Some(ms)) => ms,
        _ => {
            return Err(UsageQueueError::invalid_input(
                "resetsAt",
                "either resetsAtRfc3339 or resetsAtEpochMs must be provided",
            ));
        }
    };

    let effective_now = match observed_at_epoch_ms {
        Some(obs) if obs > now_epoch_ms => obs,
        _ => now_epoch_ms,
    };
    let raw_delta = target_ms.saturating_sub(effective_now);
    let is_expired = raw_delta <= 0;
    let delay_ms = raw_delta.max(0);
    let duration_label = format_duration_ms(delay_ms);
    let quota_reset_suffix = format_quota_reset_suffix(delay_ms);

    let even_pace_remaining_pct = window_duration_mins.and_then(|mins| {
        if mins <= 0 {
            return None;
        }
        let window_ms = f64::from(mins) * (MS_PER_MINUTE as f64);
        let ratio = (delay_ms as f64) / window_ms;
        if !ratio.is_finite() {
            return None;
        }
        let pct = (ratio.clamp(0.0, 1.0) * 100.0).round() as i32;
        Some(pct.clamp(0, 100))
    });

    Ok(ResetCountdown {
        delay_ms,
        is_expired,
        duration_label,
        quota_reset_suffix,
        even_pace_remaining_pct,
    })
}

/// Formats a millisecond duration matching `usageDuration.ts:5-12` and `UsageFormatting.swift:98-109`.
pub fn format_duration_ms(ms: i64) -> String {
    let remaining = ms.max(0);
    let days = remaining / MS_PER_DAY;
    let hours = (remaining % MS_PER_DAY) / MS_PER_HOUR;
    let minutes = (remaining % MS_PER_HOUR) / MS_PER_MINUTE;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

/// Formats the compact quota reset suffix (`↻ 0m`, `↻ <1m`, `↻ 3h 15m`) matching `UsageQuotaRow.tsx:32-35`.
pub fn format_quota_reset_suffix(delay_ms: i64) -> String {
    if delay_ms <= 0 {
        "↻ 0m".to_owned()
    } else if delay_ms < MS_PER_MINUTE {
        "↻ <1m".to_owned()
    } else {
        format!("↻ {}", format_duration_ms(delay_ms))
    }
}

/// A stretch of time with one UTC offset, as a time zone database lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UtcOffsetSpan {
    /// First instant with this offset. The earliest span also covers everything before it.
    pub from_epoch_ms: i64,
    pub offset_seconds: i32,
}

/// UTC offsets of one time zone, so each date is formatted with the offset in force on that date.
///
/// The client core has no time zone database. The app passes the offset in force at the earliest
/// date it formats and every change up to the latest one. Dates can be in the past, such as the last
/// check or an expired reset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneOffsets {
    spans: Vec<UtcOffsetSpan>,
}

impl ZoneOffsets {
    /// Accepts the spans in any order. Refuses an empty list, two spans with one start, and an
    /// offset beyond 18 hours.
    pub fn new(mut spans: Vec<UtcOffsetSpan>) -> Result<Self, UsageQueueError> {
        let invalid = |reason: &str| UsageQueueError::invalid_input("utcOffsets", reason);
        if spans.is_empty() {
            return Err(invalid("must list at least one offset"));
        }
        if spans
            .iter()
            .any(|s| s.offset_seconds.unsigned_abs() > MAX_UTC_OFFSET_SECONDS)
        {
            return Err(invalid("offsets must be within 18 hours of UTC"));
        }
        spans.sort_by_key(|s| s.from_epoch_ms);
        if spans
            .windows(2)
            .any(|pair| pair[0].from_epoch_ms == pair[1].from_epoch_ms)
        {
            return Err(invalid("two offsets start at the same instant"));
        }
        Ok(Self { spans })
    }

    fn offset_seconds_at(&self, epoch_ms: i64) -> i32 {
        let started = self
            .spans
            .partition_point(|span| span.from_epoch_ms <= epoch_ms);
        self.spans
            .get(started.saturating_sub(1))
            .map_or(0, |span| span.offset_seconds)
    }

    /// Formats `epoch_ms` as `"MMM d, h:mm a"` on this zone's clock.
    pub fn format_widget_timestamp(&self, epoch_ms: i64) -> String {
        let offset_ms = i64::from(self.offset_seconds_at(epoch_ms)) * MS_PER_SECOND;
        format_widget_civil_time(epoch_ms.saturating_add(offset_ms))
    }
}

/// Formats a UTC epoch-ms timestamp shifted by `tz_offset_minutes` (clamped to ±14h) as
/// `"MMM d, h:mm a"` (matching Android `WIDGET_TIME_FORMATTER`).
pub fn format_widget_timestamp_with_offset(epoch_ms: i64, tz_offset_minutes: i32) -> String {
    let clamped_offset_ms = i64::from(tz_offset_minutes.clamp(-840, 840)) * MS_PER_MINUTE;
    format_widget_civil_time(epoch_ms.saturating_add(clamped_offset_ms))
}

fn format_widget_civil_time(shifted_ms: i64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let dt = epoch_ms_to_utc_components(shifted_ms);
    let month_str = MONTHS
        .get(usize::from(dt.month.saturating_sub(1)))
        .copied()
        .unwrap_or("Jan");
    let (hour12, am_pm) = match dt.hour {
        0 => (12, "AM"),
        1..=11 => (dt.hour, "AM"),
        12 => (12, "PM"),
        h => (h - 12, "PM"),
    };
    format!("{month_str} {}, {hour12}:{:02} {am_pm}", dt.day, dt.minute)
}

/// Formats a UTC epoch-ms timestamp as `"MMM d, h:mm a"` in UTC.
pub fn format_widget_timestamp_utc(epoch_ms: i64) -> String {
    format_widget_timestamp_with_offset(epoch_ms, 0)
}
