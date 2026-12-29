//! Time-of-day parsing, RFC 3339 millisecond formatting, and next-run computation for
//! scheduled tasks.

use chrono::{
    DateTime, Datelike, Days, Duration, Local, LocalResult, SecondsFormat, TimeZone, Utc,
};

use super::StoredSchedule;

/// Parse a 24-hour `"HH:MM"` string into `(hour, minute)`.
pub fn parse_time_of_day(s: &str) -> Result<(u32, u32), String> {
    let bytes = s.as_bytes();
    if bytes.len() != 5
        || bytes[2] != b':'
        || !bytes[0].is_ascii_digit()
        || !bytes[1].is_ascii_digit()
        || !bytes[3].is_ascii_digit()
        || !bytes[4].is_ascii_digit()
    {
        return Err(format!(
            "invalid timeOfDay '{s}': expected HH:MM in 24-hour format"
        ));
    }
    let hour: u32 = s[0..2]
        .parse()
        .map_err(|_| format!("invalid timeOfDay '{s}': invalid hour"))?;
    let minute: u32 = s[3..5]
        .parse()
        .map_err(|_| format!("invalid timeOfDay '{s}': invalid minute"))?;
    if hour > 23 || minute > 59 {
        return Err(format!(
            "invalid timeOfDay '{s}': hour must be 00-23 and minute 00-59"
        ));
    }
    Ok((hour, minute))
}

/// Format Unix epoch milliseconds as an ISO-8601 / RFC 3339 UTC string with millisecond precision
/// (e.g. `2026-12-01T19:30:00.000Z`).
pub fn format_rfc3339_ms(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .unwrap_or(DateTime::<Utc>::UNIX_EPOCH)
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Compute the next scheduled firing time in Unix epoch milliseconds strictly after `now_ms`.
///
/// - `Interval { every_ms }`: `Some(now_ms.saturating_add(every_ms as i64))` (returns `None` if `every_ms == 0`).
/// - `FixedTime { time_of_day, weekdays }`: earliest local calendar datetime strictly after
///   `now_ms` whose weekday (`0 = Sunday ..= 6 = Saturday`) matches `weekdays` (or any day when
///   `weekdays` is `None` or empty). Safely resolves DST spring-forward gaps and fall-back
///   ambiguities without panicking.
/// - `Webhook`, `McpEvent` and `ThreadEvent`: `None` (fired by outside events, never a timer).
pub fn compute_next_run_ms(schedule: &StoredSchedule, now_ms: i64) -> Option<i64> {
    match schedule {
        StoredSchedule::Interval { every_ms } => {
            if *every_ms == 0 {
                return None;
            }
            let delta = i64::try_from(*every_ms).unwrap_or(i64::MAX);
            Some(now_ms.saturating_add(delta))
        }
        StoredSchedule::FixedTime {
            time_of_day,
            weekdays,
        } => {
            let (hour, minute) = parse_time_of_day(time_of_day).ok()?;
            compute_next_fixed_time_in_tz(&Local, hour, minute, weekdays.as_deref(), now_ms)
        }
        StoredSchedule::Webhook { .. }
        | StoredSchedule::AppEvent { .. }
        | StoredSchedule::McpEvent { .. }
        | StoredSchedule::ThreadEvent { .. } => None,
    }
}

/// [compute_next_run_ms] for a routine that does not run before `starts_at_ms`. A run due exactly at the start
/// counts, and an interval begins there.
pub fn compute_next_run_from(
    schedule: &StoredSchedule,
    starts_at_ms: Option<i64>,
    now_ms: i64,
) -> Option<i64> {
    let Some(start) = starts_at_ms.filter(|start| *start > now_ms) else {
        return compute_next_run_ms(schedule, now_ms);
    };
    match schedule {
        StoredSchedule::Interval { every_ms } => (*every_ms > 0).then_some(start),
        // The search is strictly after its anchor, so it begins just before the start.
        _ => compute_next_run_ms(schedule, start - 1),
    }
}

/// Timezone-parameterized fixed-time next-run calculation (allows deterministic unit testing
/// across fixed offsets and UTC, while production uses `chrono::Local`).
pub fn compute_next_fixed_time_in_tz<Tz: TimeZone>(
    tz: &Tz,
    hour: u32,
    minute: u32,
    weekdays: Option<&[u8]>,
    now_ms: i64,
) -> Option<i64> {
    if hour > 23 || minute > 59 {
        return None;
    }
    let has_weekday_filter = weekdays.is_some_and(|days| !days.is_empty());
    if let Some(days) = weekdays
        && !days.is_empty()
        && !days.iter().any(|&d| d <= 6)
    {
        return None;
    }

    let now_utc = DateTime::<Utc>::from_timestamp_millis(now_ms)?;
    let now_local = now_utc.with_timezone(tz);
    let start_date = now_local.date_naive();

    // Check up to 14 days ahead to cover any weekday filter plus potential DST transitions.
    for day_offset in 0..=14u64 {
        let date = start_date.checked_add_days(Days::new(day_offset))?;
        let weekday = date.weekday().num_days_from_sunday() as u8;
        if has_weekday_filter && !weekdays.unwrap_or_default().contains(&weekday) {
            continue;
        }
        let Some(naive) = date.and_hms_opt(hour, minute, 0) else {
            continue;
        };

        let candidate_ms = match tz.from_local_datetime(&naive) {
            LocalResult::Single(dt) => {
                let ts = dt.timestamp_millis();
                if ts > now_ms { Some(ts) } else { None }
            }
            LocalResult::Ambiguous(earliest, _latest) => {
                // DST fall-back: fire at most once on the calendar day (at the earliest instant).
                // Once `earliest <= now_ms`, treat today's occurrence as done so a repeated wall-clock
                // hour never fires twice on the same day.
                let e_ms = earliest.timestamp_millis();
                if e_ms > now_ms { Some(e_ms) } else { None }
            }
            LocalResult::None => {
                // DST spring-forward gap: advance minute-by-minute (up to 3 hours) to the first
                // valid local time on the same calendar date strictly after now_ms.
                let mut found = None;
                for extra_min in 1..=180i64 {
                    let shifted = naive + Duration::minutes(extra_min);
                    if shifted.date() != date {
                        break;
                    }
                    match tz.from_local_datetime(&shifted) {
                        LocalResult::Single(dt) => {
                            let ts = dt.timestamp_millis();
                            if ts > now_ms {
                                found = Some(ts);
                                break;
                            }
                        }
                        LocalResult::Ambiguous(earliest, _latest) => {
                            let e_ms = earliest.timestamp_millis();
                            if e_ms > now_ms {
                                found = Some(e_ms);
                                break;
                            }
                        }
                        LocalResult::None => continue,
                    }
                }
                found
            }
        };

        if let Some(ts) = candidate_ms {
            return Some(ts);
        }
    }

    None
}
