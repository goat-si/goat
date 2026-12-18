//! Go's `time.Time` as the policy and accounting code use it: Unix seconds that wrap as Go's `time.Unix` does, `Add`
//! and `Sub` that saturate as Go's do, the strict RFC 3339 reader `time.Time.UnmarshalJSON` uses
//! (`parseStrictRFC3339`), and the RFC 3339 writers (`MarshalJSON`'s nanosecond form, `Format(time.RFC3339)`).
//!
//! Go keeps a time as seconds since 0001-01-01 UTC plus nanoseconds; so does [`GoTime`], so values Go wraps or clamps
//! (an `exp` of `i64::MAX`, say) compare as they do in Go.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Seconds from 0001-01-01 to 1970-01-01 (Go's `unixToInternal`).
const UNIX_TO_INTERNAL: i64 = 62_135_596_800;
const NANOS: i64 = 1_000_000_000;

/// A Go `time.Time` in UTC: seconds since 0001-01-01 and nanoseconds. The zero value is Go's zero time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GoTime {
    sec: i64,
    nsec: u32,
}

impl GoTime {
    /// Go's zero time, 0001-01-01T00:00:00Z.
    pub const ZERO: GoTime = GoTime { sec: 0, nsec: 0 };

    /// `time.Unix(sec, nsec)`: `nsec` outside [0, 1e9) carries into `sec`, and the seconds wrap as Go's do.
    pub fn unix(mut sec: i64, mut nsec: i64) -> GoTime {
        if !(0..NANOS).contains(&nsec) {
            let n = nsec / NANOS;
            sec = sec.wrapping_add(n);
            nsec -= n * NANOS;
            if nsec < 0 {
                nsec += NANOS;
                sec = sec.wrapping_sub(1);
            }
        }
        GoTime {
            sec: sec.wrapping_add(UNIX_TO_INTERNAL),
            nsec: nsec as u32,
        }
    }

    /// `time.UnixMilli(ms)`.
    pub fn unix_milli(ms: i64) -> GoTime {
        GoTime::unix(ms / 1000, (ms % 1000) * 1_000_000)
    }

    /// A wall clock reading.
    pub fn from_system(t: SystemTime) -> GoTime {
        match t.duration_since(UNIX_EPOCH) {
            Ok(d) => GoTime::unix(d.as_secs() as i64, i64::from(d.subsec_nanos())),
            Err(e) => {
                let d = e.duration();
                GoTime::unix(-(d.as_secs() as i64), -i64::from(d.subsec_nanos()))
            }
        }
    }

    /// `IsZero`.
    pub fn is_zero(&self) -> bool {
        self.sec == 0 && self.nsec == 0
    }

    /// `Unix()` (wrapping, as Go's).
    pub fn unix_secs(&self) -> i64 {
        self.sec.wrapping_sub(UNIX_TO_INTERNAL)
    }

    /// `UnixMilli()` (wrapping, as Go's).
    pub fn unix_millis(&self) -> i64 {
        self.unix_secs()
            .wrapping_mul(1000)
            .wrapping_add(i64::from(self.nsec) / 1_000_000)
    }

    /// `UnixNano()` (wrapping, as Go's).
    pub fn unix_nanos(&self) -> i64 {
        self.unix_secs()
            .wrapping_mul(NANOS)
            .wrapping_add(i64::from(self.nsec))
    }

    /// `Before`.
    pub fn before(&self, u: GoTime) -> bool {
        *self < u
    }

    /// `After`.
    pub fn after(&self, u: GoTime) -> bool {
        *self > u
    }

    /// `Add(d)` for a Go `Duration` in nanoseconds; the seconds saturate as Go's `addSec` does.
    pub fn add_nanos(self, d: i64) -> GoTime {
        let mut dsec = d / NANOS;
        let mut nsec = i64::from(self.nsec) + d % NANOS;
        if nsec >= NANOS {
            dsec += 1;
            nsec -= NANOS;
        } else if nsec < 0 {
            dsec -= 1;
            nsec += NANOS;
        }
        let sum = self.sec.wrapping_add(dsec);
        let sec = if (sum > self.sec) == (dsec > 0) {
            sum
        } else if dsec > 0 {
            i64::MAX
        } else {
            -i64::MAX
        };
        GoTime {
            sec,
            nsec: nsec as u32,
        }
    }

    /// `Add(d)`.
    pub fn add_duration(self, d: Duration) -> GoTime {
        self.add_nanos(duration_nanos(d))
    }

    /// `Sub(u)` in nanoseconds, clamped to Go's `Duration` range.
    pub fn nanos_since(self, u: GoTime) -> i64 {
        let d = (i128::from(self.sec) - i128::from(u.sec)) * i128::from(NANOS)
            + (i128::from(self.nsec) - i128::from(u.nsec));
        d.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
    }

    fn civil(&self) -> Civil {
        let days = self.sec.div_euclid(86_400);
        let secs = self.sec.rem_euclid(86_400);
        // Days since 0001-01-01 to a proleptic Gregorian date (Hinnant's algorithm, shifted to 0000-03-01).
        let z = i128::from(days) + 306;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let year = yoe + era * 400 + i128::from(month <= 2);
        Civil {
            year: year as i64,
            month,
            day,
            hour: (secs / 3600) as u32,
            min: (secs / 60 % 60) as u32,
            sec: (secs % 60) as u32,
        }
    }

    /// `Year()` and `Month()` in UTC.
    pub fn year_month(&self) -> (i64, u32) {
        let c = self.civil();
        (c.year, c.month)
    }

    /// `Format(time.RFC3339)` of a UTC time (the traffic log's `stamp`).
    pub fn format_rfc3339(&self) -> String {
        let c = self.civil();
        format!(
            "{}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            go_year(c.year),
            c.month,
            c.day,
            c.hour,
            c.min,
            c.sec
        )
    }

    /// `MarshalJSON`'s text (RFC 3339 with nanoseconds, trailing zeros cut), without the quotes; `None` where Go fails
    /// ("year outside of range [0,9999]").
    pub fn format_rfc3339_nano(&self) -> Option<String> {
        let c = self.civil();
        if !(0..=9999).contains(&c.year) {
            return None;
        }
        let mut out = format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            c.year, c.month, c.day, c.hour, c.min, c.sec
        );
        if self.nsec != 0 {
            let frac = format!("{:09}", self.nsec);
            out.push('.');
            out.push_str(frac.trim_end_matches('0'));
        }
        out.push('Z');
        Some(out)
    }

    /// `time.Time.UnmarshalJSON`'s parse of the bytes between the quotes (`parseStrictRFC3339`), in UTC. Go reads them
    /// raw: an escape is never decoded, so a value holding one is refused. Go 1.26 has the strict checks switched off
    /// (`format_rfc3339.go:168-171`): what the fast RFC 3339 reader refuses goes to `time.Parse(time.RFC3339, s)`, which
    /// also takes a one-digit hour, a comma before the fraction and zone offsets up to 24:60.
    pub fn parse_rfc3339(s: &[u8]) -> Option<GoTime> {
        GoTime::parse_rfc3339_fast(s).or_else(|| GoTime::parse_rfc3339_layout(s))
    }

    /// `time.Parse(time.RFC3339, s)` (`format.go `parse` with the layout `2006-01-02T15:04:05Z07:00`).
    fn parse_rfc3339_layout(s: &[u8]) -> Option<GoTime> {
        // getnum: one or two digits; `fixed` requires two.
        fn getnum(v: &[u8], fixed: bool) -> Option<(i64, &[u8])> {
            let d = |i: usize| {
                v.get(i)
                    .filter(|c| c.is_ascii_digit())
                    .map(|c| i64::from(c - b'0'))
            };
            let a = d(0)?;
            match d(1) {
                Some(b) => Some((a * 10 + b, &v[2..])),
                None if fixed => None,
                None => Some((a, &v[1..])),
            }
        }
        fn lit(v: &[u8], c: u8) -> Option<&[u8]> {
            (v.first() == Some(&c)).then(|| &v[1..])
        }
        if s.len() < 4 || !s[0].is_ascii_digit() || !s[..4].iter().all(u8::is_ascii_digit) {
            return None;
        }
        let year: i64 = std::str::from_utf8(&s[..4]).ok()?.parse().ok()?;
        let v = lit(&s[4..], b'-')?;
        let (month, v) = getnum(v, true)?;
        if !(1..=12).contains(&month) {
            return None;
        }
        let v = lit(v, b'-')?;
        let (day, v) = getnum(v, true)?;
        let v = lit(v, b'T')?;
        let (hour, v) = getnum(v, false)?;
        if hour >= 24 {
            return None;
        }
        let v = lit(v, b':')?;
        let (min, v) = getnum(v, true)?;
        if min >= 60 {
            return None;
        }
        let v = lit(v, b':')?;
        let (sec, mut v) = getnum(v, true)?;
        if sec >= 60 {
            return None;
        }
        let mut nsec: u32 = 0;
        if v.len() >= 2 && (v[0] == b'.' || v[0] == b',') && v[1].is_ascii_digit() {
            let mut n = 2;
            while n < v.len() && v[n].is_ascii_digit() {
                n += 1;
            }
            let digits = &v[1..n.min(10)];
            let mut x: u32 = 0;
            for &c in digits {
                x = x * 10 + u32::from(c - b'0');
            }
            for _ in digits.len()..9 {
                x *= 10;
            }
            nsec = x;
            v = &v[n..];
        }
        let offset = if let Some(rest) = lit(v, b'Z') {
            v = rest;
            0
        } else {
            if v.len() < 6 || v[3] != b':' {
                return None;
            }
            let (hr, _) = getnum(&v[1..3], true)?;
            let (mm, _) = getnum(&v[4..6], true)?;
            if hr > 24 || mm > 60 {
                return None;
            }
            let off = (hr * 60 + mm) * 60;
            let off = match v[0] {
                b'+' => off,
                b'-' => -off,
                _ => return None,
            };
            v = &v[6..];
            off
        };
        if !v.is_empty() || day < 1 || day > i64::from(days_in(month as u32, year)) {
            return None;
        }
        let base = GoTime::date(
            year,
            month as u32,
            day as u32,
            hour * 3600 + min * 60 + sec,
            nsec,
        );
        Some(base.add_nanos(-offset * NANOS))
    }

    /// `parseRFC3339`, the fast reader.
    fn parse_rfc3339_fast(s: &[u8]) -> Option<GoTime> {
        if s.len() < 19 {
            return None;
        }
        let num = |b: &[u8], lo: u32, hi: u32| -> Option<u32> {
            let mut x: u32 = 0;
            for &c in b {
                if !c.is_ascii_digit() {
                    return None;
                }
                x = x * 10 + u32::from(c - b'0');
            }
            (lo..=hi).contains(&x).then_some(x)
        };
        let year = num(&s[0..4], 0, 9999)?;
        let month = num(&s[5..7], 1, 12)?;
        let day = num(&s[8..10], 1, days_in(month, i64::from(year)))?;
        let hour = num(&s[11..13], 0, 23)?;
        let min = num(&s[14..16], 0, 59)?;
        let sec = num(&s[17..19], 0, 59)?;
        if !(s[4] == b'-' && s[7] == b'-' && s[10] == b'T' && s[13] == b':' && s[16] == b':') {
            return None;
        }
        let mut rest = &s[19..];
        let mut nsec: u32 = 0;
        if rest.len() >= 2 && rest[0] == b'.' && rest[1].is_ascii_digit() {
            let mut n = 2;
            while n < rest.len() && rest[n].is_ascii_digit() {
                n += 1;
            }
            // parseNanoseconds: at most nine digits count, the rest are read and dropped.
            let digits = &rest[1..n.min(10)];
            let mut v: u32 = 0;
            for &c in digits {
                v = v * 10 + u32::from(c - b'0');
            }
            for _ in digits.len()..9 {
                v *= 10;
            }
            nsec = v;
            rest = &rest[n..];
        }
        let base = GoTime::date(
            i64::from(year),
            month,
            day,
            i64::from(hour) * 3600 + i64::from(min) * 60 + i64::from(sec),
            nsec,
        );
        if rest == b"Z" {
            return Some(base);
        }
        if rest.len() != 6 {
            return None;
        }
        let hr = num(&rest[1..3], 0, 23)?;
        let mm = num(&rest[4..6], 0, 59)?;
        if !((rest[0] == b'-' || rest[0] == b'+') && rest[3] == b':') {
            return None;
        }
        let mut offset = i64::from(hr * 60 + mm) * 60;
        if rest[0] == b'-' {
            offset = -offset;
        }
        Some(base.add_nanos(-offset * NANOS))
    }

    fn date(year: i64, month: u32, day: u32, secs_of_day: i64, nsec: u32) -> GoTime {
        // Days from 0001-01-01 to year-month-day (proleptic Gregorian).
        let y = if month <= 2 { year - 1 } else { year };
        let era = y.div_euclid(400);
        let yoe = y.rem_euclid(400);
        let m = i64::from(month);
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(day) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 306;
        GoTime {
            sec: days * 86_400 + secs_of_day,
            nsec,
        }
    }
}

struct Civil {
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    min: u32,
    sec: u32,
}

fn go_year(y: i64) -> String {
    // Go's appendInt(b, year, 4): zero-padded to four digits, a sign before negative years.
    if y < 0 {
        format!("-{:04}", -y)
    } else {
        format!("{y:04}")
    }
}

fn is_leap(y: i64) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

fn days_in(month: u32, year: i64) -> u32 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// A `time.Duration` in nanoseconds, saturated at Go's range.
pub fn duration_nanos(d: Duration) -> i64 {
    i64::try_from(d.as_nanos()).unwrap_or(i64::MAX)
}

/// `Duration.Seconds()` of a Go duration in nanoseconds.
pub fn duration_seconds(d: i64) -> f64 {
    let sec = d / NANOS;
    let nsec = d % NANOS;
    sec as f64 + nsec as f64 / 1e9
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_round_trips_and_zero_is_go_zero() {
        let t = GoTime::unix(1_700_000_000, 5);
        assert_eq!(t.unix_secs(), 1_700_000_000);
        assert_eq!(t.unix_nanos(), 1_700_000_000_000_000_005);
        assert!(GoTime::ZERO.is_zero());
        assert_eq!(GoTime::unix(-62_135_596_800, 0), GoTime::ZERO);
        assert_eq!(
            GoTime::ZERO.format_rfc3339_nano().as_deref(),
            Some("0001-01-01T00:00:00Z")
        );
        assert_eq!(GoTime::unix_milli(-1).unix_millis(), -1);
    }

    #[test]
    fn huge_unix_seconds_wrap_as_go_does() {
        // time.Unix(math.MaxInt64, 0) wraps far into the past in Go.
        assert!(GoTime::unix(i64::MAX, 0).before(GoTime::unix(0, 0)));
        // Add saturates instead of wrapping.
        let t = GoTime::unix(0, 0).add_nanos(i64::MAX).add_nanos(i64::MAX);
        assert!(t.after(GoTime::unix(0, 0)));
    }

    #[test]
    fn strict_rfc3339_matches_go() {
        let p = |s: &str| GoTime::parse_rfc3339(s.as_bytes()).map(|t| t.unix_nanos());
        assert_eq!(p("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(p("1970-01-01T01:00:00+01:00"), Some(0));
        assert_eq!(p("1970-01-01T00:00:00.1234567891Z"), Some(123_456_789));
        // Go 1.26 falls back to time.Parse, which takes these.
        assert_eq!(p("1970-01-01T0:00:00Z"), Some(0));
        assert_eq!(p("1970-01-01T00:00:00,5Z"), Some(500_000_000));
        assert_eq!(p("1970-01-02T00:00:00+24:00"), Some(0));
        assert_eq!(p("1970-01-01T01:00:00+00:60"), Some(0));
        assert!(p("2024-02-29T00:00:00Z").is_some());
        for bad in [
            "2023-02-29T00:00:00Z",
            "1970-01-01t00:00:00Z",
            "1970-01-01T00:00:00z",
            "1970-01-01T00:00:60Z",
            "1970-01-01T00:00:00+0100",
            "1970-01-01T00:00:00.Z",
            "1970-01-01T00:00:00",
        ] {
            assert_eq!(p(bad), None, "{bad}");
        }
    }

    #[test]
    fn formats_match_go() {
        let t = GoTime::unix(1_767_225_600, 120_000_000);
        assert_eq!(t.format_rfc3339(), "2026-01-01T00:00:00Z");
        assert_eq!(
            t.format_rfc3339_nano().as_deref(),
            Some("2026-01-01T00:00:00.12Z")
        );
        assert_eq!(t.year_month(), (2026, 1));
        let neg = GoTime::parse_rfc3339(b"0000-01-01T00:00:00+01:00").unwrap();
        assert_eq!(neg.format_rfc3339_nano(), None);
        assert_eq!(duration_seconds(1_500_000_000), 1.5);
    }
}
