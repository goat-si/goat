//! UTC timestamp formatting and the existing provider and Codex parsing rules.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseMode {
    Provider,
    Strict,
}

/// Parse a timestamp using the selected engine's existing rules.
pub fn parse_rfc3339_ms(text: &str, mode: ParseMode) -> Option<i64> {
    match mode {
        ParseMode::Provider => parse_provider(text),
        ParseMode::Strict => parse_strict(text),
    }
}

/// Normalize a provider timestamp to UTC.
pub fn normalize_rfc3339(text: &str) -> Option<String> {
    parse_rfc3339_ms(text, ParseMode::Provider).map(format_rfc3339_ms)
}

pub fn format_rfc3339_ms(ms: i64) -> String {
    let seconds = ms.div_euclid(1000);
    let days = seconds.div_euclid(86400);
    let time = seconds.rem_euclid(86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        time / 3600,
        time % 3600 / 60,
        time % 60,
        ms.rem_euclid(1000)
    )
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> i64 {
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

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn parse_provider(value: &str) -> Option<i64> {
    if value.is_empty() || value != value.trim() || !value.is_ascii() {
        return None;
    }
    let bytes = value.as_bytes();
    if bytes.len() < 17 || bytes[4] != b'-' || bytes[7] != b'-' || !matches!(bytes[10], b'T' | b't')
    {
        return None;
    }
    let year: i64 = value[0..4].parse().ok()?;
    let month: i64 = value[5..7].parse().ok()?;
    let day: i64 = value[8..10].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=days_in_month(year, month)).contains(&day) {
        return None;
    }
    let rest = &value[11..];
    if rest.len() < 6 || rest.as_bytes()[2] != b':' {
        return None;
    }
    let hour: i64 = rest[0..2].parse().ok()?;
    let minute: i64 = rest[3..5].parse().ok()?;
    let mut pos = 5usize;
    let second: i64 = if rest.as_bytes().get(pos) == Some(&b':') {
        if rest.len() < pos + 3 {
            return None;
        }
        let sec: i64 = rest[pos + 1..pos + 3].parse().ok()?;
        pos += 3;
        sec
    } else {
        0
    };
    let mut frac_ms: i64 = 0;
    if rest.as_bytes().get(pos) == Some(&b'.') {
        pos += 1;
        let start = pos;
        while pos < rest.len() && rest.as_bytes()[pos].is_ascii_digit() {
            pos += 1;
        }
        if pos == start {
            return None;
        }
        let frac = &rest[start..pos];
        let mut digits = [b'0'; 3];
        for (i, b) in frac.bytes().take(3).enumerate() {
            digits[i] = b;
        }
        frac_ms = std::str::from_utf8(&digits).ok()?.parse().ok()?;
    }
    let tz = &rest[pos..];
    let tz_offset_secs: i64 = if tz == "Z" || tz == "z" {
        0
    } else if tz.len() == 6 && matches!(tz.as_bytes()[0], b'+' | b'-') && tz.as_bytes()[3] == b':' {
        let tz_h: i64 = tz[1..3].parse().ok()?;
        let tz_m: i64 = tz[4..6].parse().ok()?;
        if !(0..=23).contains(&tz_h) || !(0..=59).contains(&tz_m) {
            return None;
        }
        let sign = if tz.as_bytes()[0] == b'-' { -1 } else { 1 };
        sign * (tz_h * 3600 + tz_m * 60)
    } else {
        return None;
    };
    let (hour_secs, extra_day) = if hour == 24 && minute == 0 && second == 0 && frac_ms == 0 {
        (0, 1)
    } else if (0..=23).contains(&hour) && (0..=59).contains(&minute) && (0..=60).contains(&second) {
        (hour * 3600 + minute * 60 + second.min(59), 0)
    } else {
        return None;
    };
    let days = days_from_civil(year, month, day) + extra_day;
    let total_secs = days
        .checked_mul(86_400)?
        .checked_add(hour_secs)?
        .checked_sub(tz_offset_secs)?;
    total_secs.checked_mul(1000)?.checked_add(frac_ms)
}

fn parse_strict(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    let num = |s: usize, n: usize| -> Option<i64> {
        let part = text.get(s..s + n)?;
        part.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| part.parse().ok())
            .flatten()
    };
    if b.len() < 20
        || b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b't')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let (y, mo, d, h, mi, s) = (
        num(0, 4)?,
        num(5, 2)?,
        num(8, 2)?,
        num(11, 2)?,
        num(14, 2)?,
        num(17, 2)?,
    );
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let month_days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=12).contains(&mo)
        || d < 1
        || d > month_days[(mo - 1) as usize]
        || h > 23
        || mi > 59
        || s > 59
    {
        return None;
    }
    let mut i = 19;
    let mut millis = 0;
    if b.get(i) == Some(&b'.') {
        i += 1;
        let start = i;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == start {
            return None;
        }
        let padded: String = text[start..i]
            .chars()
            .chain(std::iter::repeat('0'))
            .take(3)
            .collect();
        millis = padded.parse::<i64>().ok()?;
    }
    let offset_min = match *b.get(i)? {
        b'Z' | b'z' => {
            i += 1;
            0
        }
        sign @ (b'+' | b'-') => {
            if b.get(i + 3) != Some(&b':') {
                return None;
            }
            let (oh, om) = (num(i + 1, 2)?, num(i + 4, 2)?);
            if oh > 23 || om > 59 {
                return None;
            }
            i += 6;
            if sign == b'+' {
                oh * 60 + om
            } else {
                -(oh * 60 + om)
            }
        }
        _ => return None,
    };
    if i != b.len() {
        return None;
    }
    let days = strict_days_from_civil(y, mo, d);
    Some(((days * 86_400 + h * 3600 + mi * 60 + s) - offset_min * 60) * 1000 + millis)
}

fn strict_days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    // Each implementation is retained verbatim from its original engine.
    include!("old_formatters.rs");

    #[test]
    fn formatters_match_all_original_copies() {
        fn check(ms: i64) {
            let actual = format_rfc3339_ms(ms);
            for (name, old) in [
                ("acp", old_acp as fn(i64) -> String),
                ("claude", old_claude),
                ("codex items", old_codex_items),
                ("codex probe", old_codex_probe),
                ("codex approvals", old_approvals),
            ] {
                assert_eq!(actual, old(ms), "{name} differs at {ms}");
            }
        }
        for ms in [
            i64::MIN,
            i64::MAX,
            0,
            1,
            -1,
            999,
            -999,
            1000,
            -1000,
            86_399_999,
            -86_399_999,
            86_400_000,
            -86_400_000,
            951_782_400_000,
            -2_203_891_200_000,
            4_107_542_400_000,
            -62_167_219_200_000,
            253_370_764_800_000,
            253_402_300_800_000,
            1_i64 << 50,
            -(1_i64 << 50),
        ] {
            check(ms);
        }
        let mut state = 0x1234_5678_9abc_def0_u64;
        for _ in 0..1_000_000 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            let ms = ((state >> 11) as i64) - (1_i64 << 52);
            check(ms);
        }
    }

    #[test]
    fn compatibility_table() {
        let cases = [
            (
                "1970-01-01T00:00:00.000Z",
                Some("1970-01-01T00:00:00.000Z"),
                true,
            ),
            (
                "2026-11-28T22:26:11.052+09:00",
                Some("2026-11-28T13:26:11.052Z"),
                true,
            ),
            (
                "2026-11-28T13:26:11.052123Z",
                Some("2026-11-28T13:26:11.052Z"),
                true,
            ),
            (
                "2024-02-29t00:00:00z",
                Some("2024-02-29T00:00:00.000Z"),
                true,
            ),
            ("2026-11-30T10:00Z", Some("2026-11-30T10:00:00.000Z"), false),
            (
                "2026-11-30T10:00.1Z",
                Some("2026-11-30T10:00:00.100Z"),
                false,
            ),
            (
                "2026-11-30T24:00:00.0009Z",
                Some("2026-12-01T00:00:00.000Z"),
                false,
            ),
            (
                "2026-11-30T23:59:60Z",
                Some("2026-11-30T23:59:59.000Z"),
                false,
            ),
            ("2024-02-30T00:00:00Z", None, false),
            (" 1970-01-01T00:00:00Z", None, false),
            ("1970-01-01T00:00:00", None, false),
            ("1970-01-01T00:00:00.Z", None, false),
            ("1970-01-01T00:00:00+24:00", None, false),
            (
                "+026-01-01T00:00:00Z",
                Some("0026-01-01T00:00:00.000Z"),
                false,
            ),
        ];
        for (text, expected, strict_accepts) in cases {
            let provider = parse_rfc3339_ms(text, ParseMode::Provider);
            let strict = parse_rfc3339_ms(text, ParseMode::Strict);
            assert_eq!(
                provider.map(format_rfc3339_ms).as_deref(),
                expected,
                "provider: {text}"
            );
            assert_eq!(
                strict.map(format_rfc3339_ms).as_deref(),
                if strict_accepts { expected } else { None },
                "strict: {text}"
            );
            assert_eq!(
                normalize_rfc3339(text).as_deref(),
                expected,
                "normalize: {text}"
            );
        }
    }

    #[test]
    fn original_time_round_trips_and_validation() {
        assert_eq!(format_rfc3339_ms(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            format_rfc3339_ms(1_795_872_371_052),
            "2026-11-28T13:26:11.052Z"
        );
        for text in [
            "2026-11-28T13:26:11.052Z",
            "2026-11-28T22:26:11.052+09:00",
            "2026-11-28T13:26:11.052123Z",
        ] {
            assert_eq!(
                parse_rfc3339_ms(text, ParseMode::Strict),
                Some(1_795_872_371_052)
            );
        }
        for bad in [
            "not a time",
            "2026-02-30T00:00:00Z",
            "2026-11-28T25:00:00Z",
            "2026-11-28T13:26:11Zjunk",
            "2026-11-28T13:26:11+0900",
            "2026-11-28T13:26:11+24:00",
            "2026-11-28T13:26:11.Z",
            "2026-13-01T00:00:00Z",
        ] {
            assert_eq!(parse_rfc3339_ms(bad, ParseMode::Strict), None, "{bad}");
        }
        assert!(parse_rfc3339_ms("2024-02-29T00:00:00Z", ParseMode::Strict).is_some());
    }
}
