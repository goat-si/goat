//! Per-task firing time rules: the deterministic top-of-hour stagger and `activeHours`.
//!
//! A fixed-time task due on the hour (`HH:00`) fires up to five minutes late, by an offset
//! derived from its task id, so many routines due at the same hour do not wake together. A task
//! marked `exactTiming` fires on the minute. `activeHours` defers any automatic firing that
//! falls outside the window to the next opening of the window; manual runs ignore both.

use chrono::{DateTime, FixedOffset, Local, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::time::{compute_next_fixed_time_in_tz, compute_next_run_ms, parse_time_of_day};
use super::{ScheduleError, StoredSchedule};

/// Width of the top-of-hour stagger window (offsets are in `0..STAGGER_WINDOW_MS`).
pub const STAGGER_WINDOW_MS: i64 = 5 * 60 * 1000;

/// Firing time rules persisted beside a task's schedule (`scheduled_tasks.timing_json`).
/// Rows written before these rules existed read as the default (stagger on, no window).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredTiming {
    /// Fire exactly at the scheduled minute: no top-of-hour stagger.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exact_timing: bool,
    /// Automatic firings happen only inside this daily window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_hours: Option<StoredActiveHours>,
}

/// Daily window `[start, end)` in wall-clock time. `end` before `start` spans midnight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredActiveHours {
    /// `HH:MM`, 24-hour.
    pub start: String,
    /// `HH:MM`, 24-hour, exclusive.
    pub end: String,
    /// `UTC`, `Z` or a fixed offset `+HH:MM` / `-HH:MM`; absent or `local` means the
    /// host's local time (the zone fixed-time schedules use).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
}

/// The zone a window is read in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowZone {
    Local,
    Fixed(FixedOffset),
}

fn parse_zone(raw: Option<&str>) -> Result<WindowZone, String> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(WindowZone::Local);
    };
    if raw.eq_ignore_ascii_case("local") {
        return Ok(WindowZone::Local);
    }
    if raw.eq_ignore_ascii_case("utc") || raw == "Z" {
        return Ok(WindowZone::Fixed(
            FixedOffset::east_opt(0).expect("zero offset"),
        ));
    }
    let sign = match raw.as_bytes().first() {
        Some(b'+') => 1,
        Some(b'-') => -1,
        _ => {
            return Err(format!(
                "invalid activeHours timezone '{raw}': expected 'local', 'UTC' or an offset like '+09:00'"
            ));
        }
    };
    let (hours, minutes) = parse_time_of_day(&raw[1..]).map_err(|_| {
        format!("invalid activeHours timezone '{raw}': expected an offset like '+09:00'")
    })?;
    let secs = sign * (hours as i32 * 3600 + minutes as i32 * 60);
    FixedOffset::east_opt(secs)
        .map(WindowZone::Fixed)
        .ok_or_else(|| format!("invalid activeHours timezone '{raw}': offset out of range"))
}

type WindowParts = ((u32, u32), (u32, u32), WindowZone);

impl StoredActiveHours {
    fn parts(&self) -> Result<WindowParts, String> {
        let start =
            parse_time_of_day(&self.start).map_err(|e| format!("activeHours start: {e}"))?;
        let end = parse_time_of_day(&self.end).map_err(|e| format!("activeHours end: {e}"))?;
        if start == end {
            return Err("activeHours start and end must differ".to_owned());
        }
        Ok((start, end, parse_zone(self.timezone.as_deref())?))
    }

    /// Window length in milliseconds (wall clock, ignoring DST shifts).
    fn len_ms(start: (u32, u32), end: (u32, u32)) -> i64 {
        let s = i64::from(start.0 * 60 + start.1);
        let e = i64::from(end.0 * 60 + end.1);
        (e - s).rem_euclid(24 * 60) * 60_000
    }
}

impl StoredTiming {
    /// Validate and canonicalize (`HH:MM` times, trimmed timezone).
    pub fn validate_and_normalize(self) -> Result<Self, ScheduleError> {
        let active_hours = match self.active_hours {
            None => None,
            Some(window) => {
                let (start, end, _) = window.parts().map_err(ScheduleError::InvalidRequest)?;
                Some(StoredActiveHours {
                    start: format!("{:02}:{:02}", start.0, start.1),
                    end: format!("{:02}:{:02}", end.0, end.1),
                    timezone: window
                        .timezone
                        .map(|tz| tz.trim().to_owned())
                        .filter(|tz| !tz.is_empty()),
                })
            }
        };
        Ok(Self {
            exact_timing: self.exact_timing,
            active_hours,
        })
    }
}

/// Deterministic stagger offset for `task_id` in `0..STAGGER_WINDOW_MS` (stable across hosts,
/// restarts and Rust versions: the first eight bytes of the id's SHA-256).
pub fn stagger_offset_ms(task_id: &str) -> i64 {
    let digest = Sha256::digest(task_id.as_bytes());
    let mut head = [0u8; 8];
    head.copy_from_slice(&digest[..8]);
    (u64::from_be_bytes(head) % STAGGER_WINDOW_MS as u64) as i64
}

/// The stagger a schedule gets: only fixed-time schedules due on the hour, unless exact.
fn schedule_stagger_ms(task_id: &str, schedule: &StoredSchedule, timing: &StoredTiming) -> i64 {
    if timing.exact_timing {
        return 0;
    }
    match schedule {
        StoredSchedule::FixedTime { time_of_day, .. }
            if parse_time_of_day(time_of_day).is_ok_and(|(_, minute)| minute == 0) =>
        {
            stagger_offset_ms(task_id)
        }
        _ => 0,
    }
}

fn in_window<Tz: TimeZone>(tz: &Tz, start: (u32, u32), end: (u32, u32), at_ms: i64) -> bool {
    let Some(utc) = DateTime::<Utc>::from_timestamp_millis(at_ms) else {
        return false;
    };
    let local = utc.with_timezone(tz);
    let tod = i64::from(local.hour() * 3600 + local.minute() * 60 + local.second());
    let s = i64::from(start.0 * 3600 + start.1 * 60);
    let e = i64::from(end.0 * 3600 + end.1 * 60);
    if s < e {
        s <= tod && tod < e
    } else {
        tod >= s || tod < e
    }
}

fn defer_in_zone<Tz: TimeZone>(
    tz: &Tz,
    (start, end): ((u32, u32), (u32, u32)),
    opening_stagger_ms: i64,
    at_ms: i64,
) -> Option<i64> {
    if in_window(tz, start, end, at_ms) {
        return Some(at_ms);
    }
    // The next opening at or after `at_ms` (strictly after `at_ms - 1`). On a DST
    // spring-forward day the start time can fall in the gap and resolve past the window (a
    // 02:15-02:45 window opens at 03:00): such an opening is skipped for the next day's.
    let mut after = at_ms - 1;
    for _ in 0..4 {
        let opening = compute_next_fixed_time_in_tz(tz, start.0, start.1, None, after)?;
        if in_window(tz, start, end, opening) {
            return Some(opening + opening_stagger_ms);
        }
        // A gap opening lies at most 3 h past the nominal start: searching again from 12 h on
        // skips the rest of that day without passing the next day's opening.
        after = opening + 12 * 60 * 60 * 1000;
    }
    None
}

/// Move `at_ms` to the next opening of the task's `activeHours` window when it falls outside
/// it (unchanged without a window). An opening on the hour is staggered like a fixed-time
/// schedule unless the task is exact or the window is shorter than the stagger window.
pub fn defer_into_active_hours(task_id: &str, timing: &StoredTiming, at_ms: i64) -> Option<i64> {
    let Some(window) = timing.active_hours.as_ref() else {
        return Some(at_ms);
    };
    let Ok((start, end, zone)) = window.parts() else {
        // Stored windows are validated on write; an unreadable one never blocks firing.
        return Some(at_ms);
    };
    let opening_stagger = if !timing.exact_timing
        && start.1 == 0
        && StoredActiveHours::len_ms(start, end) > STAGGER_WINDOW_MS
    {
        stagger_offset_ms(task_id)
    } else {
        0
    };
    match zone {
        WindowZone::Local => defer_in_zone(&Local, (start, end), opening_stagger, at_ms),
        WindowZone::Fixed(offset) => defer_in_zone(&offset, (start, end), opening_stagger, at_ms),
    }
}

/// Next automatic firing of a task strictly after `now_ms`: the schedule's next slot plus the
/// task's top-of-hour stagger, deferred into its `activeHours` window.
pub fn compute_next_run_for(
    task_id: &str,
    schedule: &StoredSchedule,
    timing: &StoredTiming,
    now_ms: i64,
) -> Option<i64> {
    let stagger = schedule_stagger_ms(task_id, schedule, timing);
    // Searching from `now - stagger` keeps a slot whose staggered time is still ahead.
    let slot = compute_next_run_ms(schedule, now_ms.saturating_sub(stagger))?;
    let next = slot.saturating_add(stagger);
    defer_into_active_hours(task_id, timing, next)
}

#[cfg(test)]
mod tests {
    use chrono::{FixedOffset, LocalResult, NaiveDate, NaiveDateTime, TimeZone, Utc};

    use super::defer_in_zone;

    /// Spring forward on 2026-03-08: local 02:00-03:00 does not exist (UTC-5 before, UTC-4 after,
    /// switching at 07:00Z).
    #[derive(Clone, Copy)]
    struct SpringForward;

    fn est() -> FixedOffset {
        FixedOffset::west_opt(5 * 3600).unwrap()
    }
    fn edt() -> FixedOffset {
        FixedOffset::west_opt(4 * 3600).unwrap()
    }

    impl TimeZone for SpringForward {
        type Offset = FixedOffset;

        fn from_offset(_offset: &Self::Offset) -> Self {
            Self
        }

        fn offset_from_local_date(&self, local: &NaiveDate) -> LocalResult<Self::Offset> {
            let day = NaiveDate::from_ymd_opt(2026, 3, 8).unwrap();
            LocalResult::Single(if *local < day { est() } else { edt() })
        }

        fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<Self::Offset> {
            let day = NaiveDate::from_ymd_opt(2026, 3, 8).unwrap();
            let gap_start = day.and_hms_opt(2, 0, 0).unwrap();
            let gap_end = day.and_hms_opt(3, 0, 0).unwrap();
            if *local >= gap_start && *local < gap_end {
                LocalResult::None
            } else if *local < gap_start {
                LocalResult::Single(est())
            } else {
                LocalResult::Single(edt())
            }
        }

        fn offset_from_utc_date(&self, utc: &NaiveDate) -> Self::Offset {
            if *utc < NaiveDate::from_ymd_opt(2026, 3, 8).unwrap() {
                est()
            } else {
                edt()
            }
        }

        fn offset_from_utc_datetime(&self, utc: &NaiveDateTime) -> Self::Offset {
            let switch = NaiveDate::from_ymd_opt(2026, 3, 8)
                .unwrap()
                .and_hms_opt(7, 0, 0)
                .unwrap();
            if *utc < switch { est() } else { edt() }
        }
    }

    fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> i64 {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, 0)
            .unwrap()
            .timestamp_millis()
    }

    #[test]
    fn spring_gap_occurrence_is_once_per_day() {
        let next = super::compute_next_fixed_time_in_tz;
        assert_eq!(
            next(&SpringForward, 2, 30, None, utc(2026, 3, 8, 5, 0)),
            Some(utc(2026, 3, 8, 7, 0))
        );
        assert_eq!(
            next(&SpringForward, 2, 30, None, utc(2026, 3, 8, 7, 0)),
            Some(utc(2026, 3, 9, 6, 30))
        );
        assert_eq!(
            super::super::store::fixed_time_grace_in_tz(
                &SpringForward,
                "02:30",
                None,
                utc(2026, 3, 8, 7, 0)
            ),
            Some(7_200_000)
        );
    }

    #[test]
    fn a_window_inside_the_spring_forward_gap_opens_the_next_day() {
        // 2026-03-08 00:00 local (EST) = 05:00Z. The 02:15-02:45 window does not exist that day;
        // its start resolves to 03:00 EDT, outside the window, so it opens 2026-03-09 02:15 EDT.
        let opened = defer_in_zone(&SpringForward, ((2, 15), (2, 45)), 0, utc(2026, 3, 8, 5, 0));
        assert_eq!(opened, Some(utc(2026, 3, 9, 6, 15)));
        // A normal day opens on time.
        let normal = defer_in_zone(
            &SpringForward,
            ((2, 15), (2, 45)),
            0,
            utc(2026, 3, 10, 5, 0),
        );
        assert_eq!(normal, Some(utc(2026, 3, 10, 6, 15)));
    }
}
