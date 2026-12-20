//! Pure std fractional ISO-8601 / RFC 3339 timestamp parser & UTC formatter.
//!
//! Zero external date crates, zero panics, and full Gregorian leap-year validation so
//! fractional timestamps (`2026-12-20T12:34:56.789Z`, `.5Z`, `+09:00`, `-05:30`) parse
//! identically across iOS and Android without `ISO8601DateFormatter` mismatches (`BS-2`).

const MS_PER_SECOND: i64 = 1_000;
const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_HOUR: i64 = 3_600;
const SECONDS_PER_DAY: i64 = 86_400;

/// Parses an RFC 3339 / ISO-8601 timestamp string (with or without fractional seconds)
/// into signed Unix epoch milliseconds.
pub fn parse_iso8601_timestamp_ms(input: &str) -> Option<i64> {
    let bytes = input.trim().as_bytes();
    // Minimum valid length: "YYYY-MM-DDTHH:MM:SSZ" (20 bytes)
    if bytes.len() < 20 {
        return None;
    }

    let year = parse_digits(bytes.get(0..4)?)?;
    if *bytes.get(4)? != b'-' {
        return None;
    }
    let month = parse_digits(bytes.get(5..7)?)?;
    if *bytes.get(7)? != b'-' {
        return None;
    }
    let day = parse_digits(bytes.get(8..10)?)?;

    let sep = *bytes.get(10)?;
    if !matches!(sep, b'T' | b't' | b' ') {
        return None;
    }

    let hour = parse_digits(bytes.get(11..13)?)?;
    if *bytes.get(13)? != b':' {
        return None;
    }
    let minute = parse_digits(bytes.get(14..16)?)?;
    if *bytes.get(16)? != b':' {
        return None;
    }
    let second = parse_digits(bytes.get(17..19)?)?;

    if !(1..=12).contains(&month) {
        return None;
    }
    let max_day = days_in_month(year, month);
    if !(1..=max_day).contains(&day) {
        return None;
    }
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }

    let mut cursor = 19usize;
    let mut millis: i64 = 0;

    if bytes.get(cursor) == Some(&b'.') {
        cursor += 1;
        let frac_start = cursor;
        let mut scale: i64 = 100;
        while let Some(&b) = bytes.get(cursor) {
            if !b.is_ascii_digit() {
                break;
            }
            if scale > 0 {
                millis += i64::from(b - b'0') * scale;
                scale /= 10;
            }
            cursor += 1;
        }
        if cursor == frac_start {
            // Bare decimal point without fractional digits is invalid RFC 3339.
            return None;
        }
    }

    let tz_offset_seconds: i64 = match *bytes.get(cursor)? {
        b'Z' | b'z' => {
            cursor += 1;
            0
        }
        sign @ (b'+' | b'-') => {
            cursor += 1;
            let tz_hour = parse_digits(bytes.get(cursor..cursor + 2)?)?;
            cursor += 2;
            if bytes.get(cursor) == Some(&b':') {
                cursor += 1;
            }
            let tz_min = parse_digits(bytes.get(cursor..cursor + 2)?)?;
            cursor += 2;
            if tz_hour > 23 || tz_min > 59 {
                return None;
            }
            let total = tz_hour
                .checked_mul(SECONDS_PER_HOUR)?
                .checked_add(tz_min.checked_mul(SECONDS_PER_MINUTE)?)?;
            if sign == b'+' { total } else { -total }
        }
        _ => return None,
    };

    if cursor != bytes.len() {
        return None;
    }

    let days = days_from_civil(year, month, day)?;
    let day_seconds = days.checked_mul(SECONDS_PER_DAY)?;
    let time_seconds = hour
        .checked_mul(SECONDS_PER_HOUR)?
        .checked_add(minute.checked_mul(SECONDS_PER_MINUTE)?)?
        .checked_add(second)?;
    let utc_seconds = day_seconds
        .checked_add(time_seconds)?
        .checked_sub(tz_offset_seconds)?;
    utc_seconds.checked_mul(MS_PER_SECOND)?.checked_add(millis)
}

/// Formats signed Unix epoch milliseconds as canonical UTC RFC 3339 (`YYYY-MM-DDTHH:MM:SS.sssZ`).
pub fn format_iso8601_utc_ms(epoch_ms: i64) -> Option<String> {
    let total_seconds = epoch_ms.div_euclid(MS_PER_SECOND);
    let millis = epoch_ms.rem_euclid(MS_PER_SECOND);
    let days = total_seconds.div_euclid(SECONDS_PER_DAY);
    let secs_of_day = total_seconds.rem_euclid(SECONDS_PER_DAY);

    let (year, month, day) = civil_from_days(days)?;
    if !(0..=9999).contains(&year) {
        return None;
    }
    let hour = secs_of_day / SECONDS_PER_HOUR;
    let minute = (secs_of_day % SECONDS_PER_HOUR) / SECONDS_PER_MINUTE;
    let second = secs_of_day % SECONDS_PER_MINUTE;

    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z"
    ))
}

fn parse_digits(slice: &[u8]) -> Option<i64> {
    let mut acc: i64 = 0;
    for &b in slice {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add(i64::from(b - b'0'))?;
    }
    Some(acc)
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Howard Hinnant's proleptic Gregorian days-from-civil algorithm (1970-01-01 -> 0).
fn days_from_civil(year: i64, month: i64, day: i64) -> Option<i64> {
    let y = if month <= 2 {
        year.checked_sub(1)?
    } else {
        year
    };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m_adj = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * m_adj + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era.checked_mul(146_097)?
        .checked_add(doe)?
        .checked_sub(719_468)
}

/// Inverse of [`days_from_civil`], mapping Unix days to `(year, month, day)`.
fn civil_from_days(days: i64) -> Option<(i64, i64, i64)> {
    let z = days.checked_add(719_468)?;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe.checked_add(era.checked_mul(400)?)?;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y.checked_add(1)? } else { y };
    Some((year, month, day))
}
