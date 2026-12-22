//! Timezone-aware (`jiff` IANA+DST) Morning Briefing scheduling, deterministic top-of-hour
//! stagger, half-period catch-up grace, and quiet-hours evaluation.

use chrono::{DateTime, Utc};
use goat2_contracts::{
    DEFAULT_MORNING_BRIEFING_TIME, HostNotificationSettings, ProactiveBotSettings,
};
use goat2_host_kit::push::quiet_hours::is_muted_by_quiet_hours;
use goat2_host_kit::push::sign::PushKind;
use jiff::Timestamp;
use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use sha2::{Digest, Sha256};

/// Maximum top-of-hour stagger (120 seconds) to avoid `:00` spikes across machines.
const TOP_OF_HOUR_STAGGER_MAX_MS: i64 = 120_000;
/// See [daily_offset_ms].
const DAILY_OFFSET_MAX_MS: i64 = 15 * 60 * 1000;
/// Minimum half-period catch-up grace (2 minutes).
const MIN_GRACE_MS: i64 = 2 * 60 * 1000;
/// Maximum half-period catch-up grace (2 hours).
const MAX_GRACE_MS: i64 = 2 * 60 * 60 * 1000;
/// Daily period in ms.
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// Resolved next scheduled morning briefing slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduledBriefingSlot {
    pub due_at_ms: i64,
    pub firing_id: String,
    pub timezone_label: String,
    pub late_catch_up: bool,
}

/// Resolves the user's configured timezone (`None` / `"local"` -> host local, `"UTC"`, or IANA name).
pub fn resolve_timezone(tz_opt: Option<&str>) -> (TimeZone, String) {
    let Some(raw) = tz_opt.map(str::trim).filter(|s| !s.is_empty()) else {
        let local = TimeZone::system();
        let label = local
            .iana_name()
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| "local".to_owned());
        return (local, label);
    };
    if raw.eq_ignore_ascii_case("local") {
        let local = TimeZone::system();
        let label = local
            .iana_name()
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| "local".to_owned());
        return (local, label);
    }
    if raw.eq_ignore_ascii_case("utc") || raw.eq_ignore_ascii_case("z") {
        return (TimeZone::UTC, "UTC".to_owned());
    }
    if let Ok(tz) = TimeZone::get(raw) {
        return (tz, raw.to_owned());
    }
    let local = TimeZone::system();
    let label = local
        .iana_name()
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| "local".to_owned());
    (local, label)
}

/// Deterministic `0..120s` stagger for top-of-hour (`HH:00`) morning briefing slots.
pub fn top_of_hour_stagger_ms(bot_id: &str, hh_mm: &str) -> i64 {
    if !hh_mm.ends_with(":00") {
        return 0;
    }
    let digest = Sha256::digest(bot_id.as_bytes());
    let num = u64::from_be_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ]);
    (num % (TOP_OF_HOUR_STAGGER_MAX_MS as u64)) as i64
}

/// Half-period catch-up grace `clamp(period / 2, 2m, 2h)`.
pub fn catch_up_grace_ms(period_ms: i64) -> i64 {
    (period_ms / 2).clamp(MIN_GRACE_MS, MAX_GRACE_MS)
}

/// How long after the chosen time a briefing goes out. Nobody picked the default time, so it moves
/// by up to 15 minutes from day to day; a chosen time is kept, but for the top-of-hour spread.
fn daily_offset_ms(bot_id: &str, hh_mm: &str, date: Date) -> i64 {
    if hh_mm != DEFAULT_MORNING_BRIEFING_TIME {
        return top_of_hour_stagger_ms(bot_id, hh_mm);
    }
    let digest = Sha256::digest(format!("{bot_id}:{date}").as_bytes());
    let num = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]);
    i64::from(num) % DAILY_OFFSET_MAX_MS
}

/// Returns the YYYY-MM-DD local date key for daily budget tracking.
pub fn local_day_key(now_ms: i64, tz_opt: Option<&str>) -> String {
    let (tz, _) = resolve_timezone(tz_opt);
    let ts = Timestamp::from_millisecond(now_ms).unwrap_or_else(|_| Timestamp::now());
    let dt = tz.to_datetime(ts);
    format!("{:04}-{:02}-{:02}", dt.year(), dt.month(), dt.day())
}

/// Evaluates whether the host's configured notification quiet hours are active right now.
pub fn is_quiet_hours_now(notifications: &HostNotificationSettings, now_ms: i64) -> bool {
    let now = DateTime::<Utc>::from_timestamp_millis(now_ms).unwrap_or_else(Utc::now);
    is_muted_by_quiet_hours(notifications, PushKind::BotReply, now)
}

/// Computes the next eligible morning briefing slot (including a one-shot late catch-up if today's
/// slot was missed within `catch_up_grace_ms(24h) == 2h` and has not already fired).
pub fn next_morning_briefing_slot(
    settings: &ProactiveBotSettings,
    bot_id: &str,
    now_ms: i64,
    already_fired: impl Fn(&str) -> bool,
) -> Option<ScheduledBriefingSlot> {
    if !settings.enabled
        || !settings.morning_briefing_enabled
        || settings.morning_briefing_weekdays.is_empty()
    {
        return None;
    }
    let (hour, minute) = parse_hh_mm(&settings.morning_briefing_time)?;
    let (tz, tz_label) = resolve_timezone(settings.timezone.as_deref());
    let grace = catch_up_grace_ms(DAY_MS);

    let now_ts = Timestamp::from_millisecond(now_ms).ok()?;
    let today = tz.to_datetime(now_ts).date();

    for offset in 0..=8i64 {
        let date = today.checked_add(jiff::Span::new().days(offset)).ok()?;
        let weekday_sun0 = weekday_to_sun0(date.weekday());
        if !settings.morning_briefing_weekdays.contains(&weekday_sun0) {
            continue;
        }
        let slot_ms = wall_clock_to_ms(date, hour, minute, &tz)?
            + daily_offset_ms(bot_id, &settings.morning_briefing_time, date);
        let firing_id = format!(
            "morning:{bot_id}:{:04}-{:02}-{:02}:{:02}:{:02}",
            date.year(),
            date.month(),
            date.day(),
            hour,
            minute
        );
        if already_fired(&firing_id) {
            continue;
        }
        if slot_ms <= now_ms {
            let lateness = now_ms - slot_ms;
            if lateness <= grace {
                return Some(ScheduledBriefingSlot {
                    due_at_ms: now_ms,
                    firing_id,
                    timezone_label: tz_label,
                    late_catch_up: true,
                });
            }
            // Past half-period grace: skip without burst and continue to next weekday.
            continue;
        }
        return Some(ScheduledBriefingSlot {
            due_at_ms: slot_ms,
            firing_id,
            timezone_label: tz_label,
            late_catch_up: false,
        });
    }
    None
}

/// Checks if today's slot was missed beyond half-period grace and never fired (for quiet audit log).
pub fn missed_today_beyond_grace_firing_id(
    settings: &ProactiveBotSettings,
    bot_id: &str,
    now_ms: i64,
    already_fired: impl Fn(&str) -> bool,
) -> Option<String> {
    if !settings.enabled || !settings.morning_briefing_enabled {
        return None;
    }
    let (hour, minute) = parse_hh_mm(&settings.morning_briefing_time)?;
    let (tz, _) = resolve_timezone(settings.timezone.as_deref());
    let grace = catch_up_grace_ms(DAY_MS);

    let now_ts = Timestamp::from_millisecond(now_ms).ok()?;
    let today = tz.to_datetime(now_ts).date();
    let weekday_sun0 = weekday_to_sun0(today.weekday());
    if !settings.morning_briefing_weekdays.contains(&weekday_sun0) {
        return None;
    }
    let slot_ms = wall_clock_to_ms(today, hour, minute, &tz)?
        + daily_offset_ms(bot_id, &settings.morning_briefing_time, today);
    let firing_id = format!(
        "morning:{bot_id}:{:04}-{:02}-{:02}:{:02}:{:02}",
        today.year(),
        today.month(),
        today.day(),
        hour,
        minute
    );
    if now_ms > slot_ms + grace && !already_fired(&firing_id) {
        return Some(firing_id);
    }
    None
}

fn parse_hh_mm(raw: &str) -> Option<(i8, i8)> {
    let trimmed = raw.trim();
    if trimmed.len() != 5 || trimmed.as_bytes()[2] != b':' {
        return None;
    }
    let h: i8 = trimmed[0..2].parse().ok()?;
    let m: i8 = trimmed[3..5].parse().ok()?;
    if (0..24).contains(&h) && (0..60).contains(&m) {
        Some((h, m))
    } else {
        None
    }
}

fn wall_clock_to_ms(date: Date, hour: i8, minute: i8, tz: &TimeZone) -> Option<i64> {
    let time = Time::new(hour, minute, 0, 0).ok()?;
    let dt = date.to_datetime(time);
    // Compatible disambiguation handles DST spring-forward gaps & fall-back duplicates cleanly.
    let ts = tz.to_ambiguous_timestamp(dt).compatible().ok()?;
    Some(ts.as_millisecond())
}

fn weekday_to_sun0(wd: jiff::civil::Weekday) -> u8 {
    match wd {
        jiff::civil::Weekday::Sunday => 0,
        jiff::civil::Weekday::Monday => 1,
        jiff::civil::Weekday::Tuesday => 2,
        jiff::civil::Weekday::Wednesday => 3,
        jiff::civil::Weekday::Thursday => 4,
        jiff::civil::Weekday::Friday => 5,
        jiff::civil::Weekday::Saturday => 6,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn morning_slot_supports_half_period_catch_up_and_skips_past_grace() {
        let settings = ProactiveBotSettings {
            enabled: true,
            morning_briefing_time: "08:30".into(),
            morning_briefing_weekdays: vec![0, 1, 2, 3, 4, 5, 6],
            timezone: Some("UTC".into()),
            ..Default::default()
        };

        // 2026-12-12 09:30 UTC (1 hour late -> within 2h catch-up grace -> fires once now).
        let ts_late_1h = Timestamp::from_second(1_797_067_800)
            .expect("ts")
            .as_millisecond();
        let slot =
            next_morning_briefing_slot(&settings, "goat", ts_late_1h, |_| false).expect("slot");
        assert!(slot.late_catch_up);
        assert_eq!(slot.due_at_ms, ts_late_1h);
        assert!(slot.firing_id.contains("2026-12-12:08:30"));

        // 2026-12-12 12:00 UTC (3.5 hours late -> past 2h grace -> skips to 2026-12-13).
        let ts_late_3h = ts_late_1h + 150 * 60 * 1000;
        let next =
            next_morning_briefing_slot(&settings, "goat", ts_late_3h, |_| false).expect("next");
        assert!(!next.late_catch_up);
        assert!(next.firing_id.contains("2026-12-13:08:30"));
    }

    #[test]
    fn proactive_default_time_moves_daily_and_a_chosen_time_does_not() {
        let days: Vec<Date> = (1..=28)
            .map(|d| Date::new(2026, 12, d).expect("date"))
            .collect();
        let offsets: std::collections::BTreeSet<i64> = days
            .iter()
            .map(|d| daily_offset_ms("goat", "08:30", *d))
            .collect();
        assert!(offsets.len() > 20, "{offsets:?}");
        assert!(offsets.iter().all(|o| (0..DAILY_OFFSET_MAX_MS).contains(o)));
        for day in &days {
            assert_eq!(daily_offset_ms("goat", "08:45", *day), 0);
        }
    }

    #[test]
    fn top_of_hour_stagger_is_deterministic_and_bounded() {
        let s1 = top_of_hour_stagger_ms("goat", "09:00");
        let s2 = top_of_hour_stagger_ms("goat", "09:00");
        assert_eq!(s1, s2);
        assert!((0..TOP_OF_HOUR_STAGGER_MAX_MS).contains(&s1));
        assert_eq!(top_of_hour_stagger_ms("goat", "08:30"), 0);
    }
}
