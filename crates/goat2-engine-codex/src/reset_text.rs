//! The reset and retry times Codex writes into its error text. GOAT 1 @ 916b5ccc1b2:
//! apps/server/src/provider/codexUsageLimits.ts:247-307 (codexMessageResetAt) and its tests in
//! codexMessageResetAt.test.ts.
//!
//! A usage limit's reset is printed in Codex's own local time: "Try again at 3:37 PM." for today,
//! else "try again at Nov 11th, 2026 3:37 PM.". It is the only reset left when a proxy strips the
//! rate-limit snapshot. A rate limit names its wait instead ("Please try again in 6.5s.").

use jiff::civil::DateTime;
use jiff::tz::{AmbiguousOffset, TimeZone};

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// The longest wait a "try again in" text may name; anything longer is not a retry delay.
const MAX_RETRY_DELAY_MS: u64 = 60 * 60 * 1000;

/// A cursor over ASCII text (the parts of the message the formats are made of).
struct Cursor<'a> {
    rest: &'a str,
}

impl<'a> Cursor<'a> {
    fn eat(&mut self, prefix: &str) -> bool {
        match self.rest.strip_prefix(prefix) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    /// At most `max` ASCII digits, at least one.
    fn digits(&mut self, max: usize) -> Option<u32> {
        let len = self.rest.bytes().take_while(u8::is_ascii_digit).count();
        if len == 0 || len > max {
            return None;
        }
        let (number, rest) = self.rest.split_at(len);
        self.rest = rest;
        number.parse().ok()
    }
}

/// A reset's (year, month, day).
type ResetDate = (i16, i8, i8);
/// A reset's 24-hour (hour, minute).
type ResetClock = (i8, i8);

/// "Mon Dth, YYYY " (the dated form's date).
fn date(c: &mut Cursor<'_>) -> Option<ResetDate> {
    let month = MONTHS.iter().position(|m| c.eat(m))?;
    if !c.eat(" ") {
        return None;
    }
    let day = c.digits(2)?;
    if !["st", "nd", "rd", "th"].iter().any(|s| c.eat(s)) || !c.eat(", ") {
        return None;
    }
    let year = c.digits(4)?;
    if !c.eat(" ") {
        return None;
    }
    Some((
        i16::try_from(year).ok()?,
        i8::try_from(month + 1).ok()?,
        i8::try_from(day).ok()?,
    ))
}

/// "H:MM AM." as a 24-hour (hour, minute).
fn clock(c: &mut Cursor<'_>) -> Option<ResetClock> {
    let hour = c.digits(2)?;
    if !c.eat(":") {
        return None;
    }
    let minute = c.digits(2)?;
    if !c.eat(" ") {
        return None;
    }
    let pm = if c.eat("PM") {
        true
    } else if c.eat("AM") {
        false
    } else {
        return None;
    };
    if !c.eat(".") || !(1..=12).contains(&hour) || minute > 59 {
        return None;
    }
    let hour = hour % 12 + if pm { 12 } else { 0 };
    Some((i8::try_from(hour).ok()?, i8::try_from(minute).ok()?))
}

/// One reset text at the start of `text` (just after "try again at ").
fn reset_parts(text: &str) -> Option<(Option<ResetDate>, ResetClock)> {
    let mut c = Cursor { rest: text };
    let saved = c.rest;
    let day = date(&mut c);
    if day.is_none() {
        c.rest = saved;
    }
    let time = clock(&mut c)?;
    Some((day, time))
}

/// The reset named in `message`, as RFC 3339 UTC with milliseconds, when it is valid in `zone` and
/// later than `failed_at_ms` (when Codex reported the failure; it fixes the date of today's form).
/// The repeated hour at a DST fall-back takes its later instant so a resume never fires early; a
/// local time that does not exist (DST spring gap) is no reset. Codex drops the seconds, so the
/// next minute is the first one past the reset.
pub(crate) fn message_reset_at_in(
    message: &str,
    failed_at_ms: i64,
    zone: &TimeZone,
) -> Option<String> {
    let failed_at = jiff::Timestamp::from_millisecond(failed_at_ms).ok()?;
    let text = ["Try again at ", "try again at "]
        .iter()
        .filter_map(|needle| message.find(needle).map(|at| &message[at + needle.len()..]))
        .find_map(reset_parts);
    let (day, (hour, minute)) = text?;
    let (year, month, day) = match day {
        Some(day) => day,
        None => {
            let today = zone.to_datetime(failed_at);
            (today.year(), today.month(), today.day())
        }
    };
    let local = DateTime::new(year, month, day, hour, minute, 0, 0).ok()?;
    let ambiguous = zone.to_ambiguous_timestamp(local);
    let reset = match ambiguous.offset() {
        AmbiguousOffset::Gap { .. } => return None,
        AmbiguousOffset::Unambiguous { .. } | AmbiguousOffset::Fold { .. } => {
            ambiguous.later().ok()?
        }
    };
    let reset_ms = reset.as_millisecond().checked_add(60_000)?;
    (reset_ms > failed_at_ms).then(|| crate::items::rfc3339_ms(reset_ms))
}

/// The zone the Codex process prints its times in (GOAT 1 codexTimeZone,
/// codexUsageLimits.ts:251-258): the `TZ` its launch sets (`env_set`, the last one wins), else
/// the one it inherits from this process (`TZ`, else the system's). A leading `:` is dropped; an
/// IANA name or a POSIX rule is read; a `TZ` that is neither is UTC, as the C library reads it.
pub(crate) fn codex_time_zone(env_set: &[(std::ffi::OsString, std::ffi::OsString)]) -> TimeZone {
    match env_set.iter().rev().find(|(name, _)| name == "TZ") {
        Some((_, value)) => value.to_str().map_or(TimeZone::UTC, zone_from_tz),
        None => TimeZone::system(),
    }
}

fn zone_from_tz(value: &str) -> TimeZone {
    let name = value.strip_prefix(':').unwrap_or(value).trim();
    if name.is_empty() {
        return TimeZone::UTC;
    }
    TimeZone::get(name)
        .or_else(|_| TimeZone::posix(name))
        .unwrap_or(TimeZone::UTC)
}

/// The wait a rate limit names: "try again in 6.48s", "1m19.2s", "120ms", "20 seconds". At most
/// [MAX_RETRY_DELAY_MS]; a zero or unreadable wait is none.
pub(crate) fn message_retry_delay_ms(message: &str) -> Option<u64> {
    let lower = message.to_ascii_lowercase();
    let at = lower.find("try again in ")?;
    let mut rest = &lower[at + "try again in ".len()..];
    let mut total_ms = 0.0_f64;
    let mut parts = 0;
    loop {
        let bytes = rest.as_bytes();
        let mut len = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
        if len > 0 && bytes.get(len) == Some(&b'.') {
            let fraction = bytes[len + 1..]
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .count();
            if fraction > 0 {
                len += 1 + fraction;
            }
        }
        if len == 0 {
            break;
        }
        let value: f64 = rest[..len].parse().ok()?;
        rest = rest[len..].trim_start_matches(' ');
        let (unit_ms, unit_len) = if rest.starts_with("ms") {
            (1.0, 2)
        } else if rest.starts_with("seconds") {
            (1_000.0, 7)
        } else if rest.starts_with("second") {
            (1_000.0, 6)
        } else if rest.starts_with("minutes") {
            (60_000.0, 7)
        } else if rest.starts_with("minute") {
            (60_000.0, 6)
        } else if rest.starts_with('s') {
            (1_000.0, 1)
        } else if rest.starts_with('m') {
            (60_000.0, 1)
        } else if rest.starts_with('h') {
            (3_600_000.0, 1)
        } else {
            return None;
        };
        total_ms += value * unit_ms;
        parts += 1;
        rest = &rest[unit_len..];
        if rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
            return None;
        }
    }
    if parts == 0 || !total_ms.is_finite() {
        return None;
    }
    let ms = total_ms.ceil();
    (ms >= 1.0 && ms <= MAX_RETRY_DELAY_MS as f64).then_some(ms as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(rfc3339: &str) -> i64 {
        rfc3339.parse::<jiff::Timestamp>().unwrap().as_millisecond()
    }

    fn zone(name: &str) -> TimeZone {
        TimeZone::get(name).unwrap()
    }

    #[test]
    fn reads_local_same_day_and_dated_reset_times() {
        let dhaka = zone("Asia/Dhaka");
        let failed = ms("2026-11-07T03:00:00Z");
        assert_eq!(
            message_reset_at_in(
                "You've hit your usage limit. Try again at 3:37 PM.",
                failed,
                &dhaka
            )
            .as_deref(),
            Some("2026-11-07T09:38:00.000Z")
        );
        assert_eq!(
            message_reset_at_in("try again at Dec 1st, 2026 12:05 AM.", failed, &dhaka).as_deref(),
            Some("2026-11-30T18:06:00.000Z")
        );
    }

    #[test]
    fn rejects_invalid_or_past_reset_times() {
        let dhaka = zone("Asia/Dhaka");
        let failed = ms("2026-11-07T03:00:00Z");
        for text in [
            "Try again at 13:99 PM.",
            "Try again at Feb 31st, 2027 2:00 PM.",
            "Try again at 8:15 AM.",
            "Try again at 3:37 PM",
            "try later",
        ] {
            assert_eq!(message_reset_at_in(text, failed, &dhaka), None, "{text}");
        }
    }

    #[test]
    fn uses_the_later_instant_for_a_repeated_dst_hour() {
        assert_eq!(
            message_reset_at_in(
                "Try again at 1:30 AM.",
                ms("2026-11-01T05:15:00Z"),
                &zone("America/New_York"),
            )
            .as_deref(),
            Some("2026-11-01T06:31:00.000Z")
        );
    }

    #[test]
    fn rejects_a_nonexistent_local_time_in_a_dst_gap() {
        assert_eq!(
            message_reset_at_in(
                "Try again at Mar 8th, 2026 2:30 AM.",
                ms("2026-03-08T05:00:00Z"),
                &zone("America/New_York"),
            ),
            None
        );
    }

    #[test]
    fn reads_the_wait_a_rate_limit_names() {
        let cases = [
            (
                "Rate limit reached. Please try again in 6.48s.",
                Some(6_480),
            ),
            ("Please try again in 1m19.2s. Visit the docs.", Some(79_200)),
            ("try again in 120ms", Some(120)),
            ("Try again in 20 seconds.", Some(20_000)),
            ("try again in 0s", None),
            ("try again in 2 hours", None),
            ("try again in a moment", None),
            ("try again later", None),
        ];
        for (text, want) in cases {
            assert_eq!(message_retry_delay_ms(text), want, "{text}");
        }
    }

    #[test]
    fn the_codex_zone_is_the_tz_its_launch_sets() {
        use std::ffi::OsString;
        let set = |v: &str| vec![(OsString::from("TZ"), OsString::from(v))];
        let failed = ms("2026-11-07T03:00:00Z");
        let reset = |zone: TimeZone| message_reset_at_in("Try again at 3:37 PM.", failed, &zone);
        assert_eq!(
            reset(codex_time_zone(&set(":Asia/Dhaka"))).as_deref(),
            Some("2026-11-07T09:38:00.000Z")
        );
        assert_eq!(
            reset(codex_time_zone(&set("Asia/Seoul"))).as_deref(),
            Some("2026-11-07T06:38:00.000Z")
        );
        // A later TZ wins; a POSIX rule is read; nonsense is UTC.
        let mut both = set("Asia/Seoul");
        both.extend(set("UTC"));
        assert_eq!(
            reset(codex_time_zone(&both)).as_deref(),
            Some("2026-11-07T15:38:00.000Z")
        );
        assert_eq!(
            reset(codex_time_zone(&set("KST-9"))).as_deref(),
            Some("2026-11-07T06:38:00.000Z")
        );
        assert_eq!(
            reset(codex_time_zone(&set("not a zone!"))).as_deref(),
            Some("2026-11-07T15:38:00.000Z")
        );
        // No TZ in the launch: the inherited zone (whatever this process has) answers.
        let _ = codex_time_zone(&[]);
    }
}
