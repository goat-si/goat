//! IANA-aware Quiet Hours evaluation for cross-surface notifications.
//!
//! Supports `"local"` / `None` (host system timezone), `"UTC"` / `"Z"`, fixed `±HH:MM` offsets,
//! and IANA timezone names (for example `"America/New_York"`, `"Asia/Seoul"`) with DST via `jiff`.
//! Invalid `HH:MM`, `start == end`, and unknown timezones fail open (quiet hours inactive).

use chrono::{DateTime, Utc};
use goat2_contracts::{HostNotificationSettings, QuietHoursSettings};
use jiff::{
    Timestamp,
    tz::{Offset, TimeZone},
};

use super::sign::PushKind;

/// Parses strict 24-hour `HH:MM` into minutes since midnight (`0..1440`).
pub fn parse_hh_mm(raw: &str) -> Option<u16> {
    let trimmed = raw.trim();
    let (h, m) = trimmed.split_once(':')?;
    if h.len() != 2 || m.len() != 2 {
        return None;
    }
    let hours: u16 = h.parse().ok()?;
    let mins: u16 = m.parse().ok()?;
    if hours > 23 || mins > 59 {
        return None;
    }
    Some(hours * 60 + mins)
}

fn parse_fixed_offset(raw: &str) -> Option<Offset> {
    let bytes = raw.as_bytes();
    if bytes.len() != 6 || bytes[3] != b':' {
        return None;
    }
    let sign: i32 = match bytes[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let hours: i32 = raw[1..3].parse().ok()?;
    let mins: i32 = raw[4..6].parse().ok()?;
    if !(0..=23).contains(&hours) || !(0..=59).contains(&mins) {
        return None;
    }
    Offset::from_seconds(sign * (hours * 3600 + mins * 60)).ok()
}

fn resolve_timezone(tz: Option<&str>) -> Option<TimeZone> {
    let raw = tz.map(str::trim).filter(|s| !s.is_empty());
    match raw {
        None => Some(TimeZone::system()),
        Some(s) if s.eq_ignore_ascii_case("local") => Some(TimeZone::system()),
        Some(s) if s.eq_ignore_ascii_case("utc") || s.eq_ignore_ascii_case("z") => {
            Some(TimeZone::UTC)
        }
        Some(s) => {
            if let Some(offset) = parse_fixed_offset(s) {
                return Some(TimeZone::fixed(offset));
            }
            TimeZone::get(s).ok()
        }
    }
}

/// Returns `true` if `now` falls inside `quiet`'s active window.
/// Fails open (`false`) when disabled, when `start == end`, or when times/timezone are invalid.
pub fn is_quiet_window_active(quiet: &QuietHoursSettings, now: DateTime<Utc>) -> bool {
    if !quiet.enabled {
        return false;
    }
    let (Some(start), Some(end)) = (parse_hh_mm(&quiet.start), parse_hh_mm(&quiet.end)) else {
        return false;
    };
    if start == end {
        return false;
    }
    let Some(tz) = resolve_timezone(quiet.timezone.as_deref()) else {
        return false;
    };
    let Ok(ts) = Timestamp::new(now.timestamp(), now.timestamp_subsec_nanos() as i32) else {
        return false;
    };
    let dt = tz.to_datetime(ts);
    let mins = u16::from(dt.hour() as u8) * 60 + u16::from(dt.minute() as u8);
    if start < end {
        mins >= start && mins < end
    } else {
        // Midnight wrap (e.g. 22:00 -> 08:00): [start, 24:00) U [00:00, end).
        mins >= start || mins < end
    }
}

/// Returns `true` when `kind` should be suppressed by `settings.quiet_hours` at `now`.
/// `PushKind::NeedsYou` bypasses quiet hours when `settings.mute_exempt_needs_you` is `true`.
/// `PushKind::TurnFailed`, `PushKind::BotReply`, and `PushKind::TurnCompleted` are muted.
/// `PushKind::Dismiss` (a silent badge sync) is never muted.
pub fn is_muted_by_quiet_hours(
    settings: &HostNotificationSettings,
    kind: PushKind,
    now: DateTime<Utc>,
) -> bool {
    if kind == PushKind::Dismiss || (kind == PushKind::NeedsYou && settings.mute_exempt_needs_you) {
        return false;
    }
    settings
        .quiet_hours
        .as_ref()
        .is_some_and(|quiet| is_quiet_window_active(quiet, now))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone as ChronoTz;

    fn utc(y: i32, mo: u32, d: u32, h: u32, m: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, mo, d, h, m, 0).unwrap()
    }

    fn settings(
        start: &str,
        end: &str,
        tz: Option<&str>,
        exempt: bool,
    ) -> HostNotificationSettings {
        HostNotificationSettings {
            quiet_hours: Some(QuietHoursSettings {
                enabled: true,
                start: start.into(),
                end: end.into(),
                timezone: tz.map(str::to_owned),
            }),
            mute_exempt_needs_you: exempt,
            ..Default::default()
        }
    }

    #[test]
    fn midnight_wrap_and_mute_exempt_needs_you() {
        let s = settings("22:00", "08:00", Some("UTC"), true);
        // 23:30 UTC: inside quiet hours.
        let late = utc(2026, 12, 10, 23, 30);
        assert!(is_muted_by_quiet_hours(&s, PushKind::BotReply, late));
        assert!(is_muted_by_quiet_hours(&s, PushKind::TurnCompleted, late));
        assert!(is_muted_by_quiet_hours(&s, PushKind::TurnFailed, late));
        assert!(!is_muted_by_quiet_hours(&s, PushKind::NeedsYou, late));
        assert!(!is_muted_by_quiet_hours(&s, PushKind::Dismiss, late));

        // 00:00 and 07:59 are inside; 08:00 and 21:59 are outside.
        assert!(is_muted_by_quiet_hours(
            &s,
            PushKind::BotReply,
            utc(2026, 12, 11, 0, 0)
        ));
        assert!(is_muted_by_quiet_hours(
            &s,
            PushKind::BotReply,
            utc(2026, 12, 11, 7, 59)
        ));
        assert!(!is_muted_by_quiet_hours(
            &s,
            PushKind::BotReply,
            utc(2026, 12, 11, 8, 0)
        ));
        assert!(!is_muted_by_quiet_hours(
            &s,
            PushKind::BotReply,
            utc(2026, 12, 11, 21, 59)
        ));

        // With mute_exempt_needs_you = false, NeedsYou is also muted.
        let strict = settings("22:00", "08:00", Some("UTC"), false);
        assert!(is_muted_by_quiet_hours(&strict, PushKind::NeedsYou, late));
    }

    #[test]
    fn iana_dst_and_fixed_offset_evaluation() {
        let ny = settings("22:00", "08:00", Some("America/New_York"), true);
        // Winter EST (UTC-5): 03:30 UTC == 22:30 EST -> muted.
        assert!(is_muted_by_quiet_hours(
            &ny,
            PushKind::BotReply,
            utc(2026, 1, 15, 3, 30)
        ));
        // Summer EDT (UTC-4): 12:30 UTC == 08:30 EDT -> not muted; 11:30 UTC == 07:30 EDT -> muted.
        assert!(!is_muted_by_quiet_hours(
            &ny,
            PushKind::BotReply,
            utc(2026, 7, 15, 12, 30)
        ));
        assert!(is_muted_by_quiet_hours(
            &ny,
            PushKind::BotReply,
            utc(2026, 7, 15, 11, 30)
        ));

        // Fixed offset +09:00 (Asia/Seoul): 14:00 UTC == 23:00 KST -> muted.
        let kst = settings("22:00", "08:00", Some("+09:00"), true);
        assert!(is_muted_by_quiet_hours(
            &kst,
            PushKind::BotReply,
            utc(2026, 12, 10, 14, 0)
        ));
    }

    #[test]
    fn equal_start_end_and_invalid_inputs_fail_open() {
        let same = settings("22:00", "22:00", Some("UTC"), false);
        assert!(!is_muted_by_quiet_hours(
            &same,
            PushKind::BotReply,
            utc(2026, 12, 10, 22, 0)
        ));
        let bad_tz = settings("22:00", "08:00", Some("Mars/Olympus"), false);
        assert!(!is_muted_by_quiet_hours(
            &bad_tz,
            PushKind::BotReply,
            utc(2026, 12, 10, 23, 0)
        ));
        let bad_time = settings("25:99", "08:00", Some("UTC"), false);
        assert!(!is_muted_by_quiet_hours(
            &bad_time,
            PushKind::BotReply,
            utc(2026, 12, 10, 23, 0)
        ));
    }
}
