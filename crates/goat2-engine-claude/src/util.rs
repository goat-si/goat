//! Small helpers: timestamps, ids, base64.

use std::time::{SystemTime, UNIX_EPOCH};

/// Milliseconds since the epoch.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// RFC 3339 UTC with milliseconds (same conversion as the Codex driver's `rfc3339_ms`).
pub fn rfc3339_ms(ms: i64) -> String {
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

/// Current time as RFC 3339.
pub fn now_rfc3339() -> String {
    rfc3339_ms(now_ms())
}

/// RFC 3339 UTC time `after` from now.
pub fn rfc3339_after(after: std::time::Duration) -> String {
    rfc3339_ms(now_ms().saturating_add(after.as_millis() as i64))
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

/// Parse a strict RFC 3339 / ISO-8601 timestamp with timezone (`Z` or `±HH:MM`) into UTC
/// milliseconds since the Unix epoch. Rejects surrounding whitespace and impossible calendar dates.
pub fn parse_rfc3339_ms(value: &str) -> Option<i64> {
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

/// Normalize a valid RFC 3339 timestamp to canonical UTC (`YYYY-MM-DDTHH:MM:SS.sssZ`).
pub fn normalize_rfc3339(value: &str) -> Option<String> {
    parse_rfc3339_ms(value).map(rfc3339_ms)
}

/// A random UUID v4 string.
pub fn uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Standard base64 with padding.
pub fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Diagnostic text without credentials: the GOAT MCP bearer token and any `Bearer <value>` are
/// replaced, as Claude's errors can echo request headers.
pub fn redact_secrets(text: &str, token: &str) -> String {
    redact_secrets_with_extra(text, token, &[])
}

/// Like [redact_secrets], also scrubbing `extra` exact-match secret needles (longest-first,
/// single-pass so replacement text is never re-scanned).
pub fn redact_secrets_with_extra(text: &str, token: &str, extra: &[String]) -> String {
    let mut needles: Vec<&str> = Vec::with_capacity(extra.len() + usize::from(!token.is_empty()));
    if !token.is_empty() {
        needles.push(token);
    }
    for secret in extra {
        if !secret.is_empty() {
            needles.push(secret.as_str());
        }
    }
    needles.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    needles.dedup();

    let mut out = if needles.is_empty() {
        text.to_string()
    } else {
        let mut scrubbed = String::with_capacity(text.len());
        let mut rest = text;
        'scan: while !rest.is_empty() {
            for needle in &needles {
                if rest.starts_with(needle) {
                    scrubbed.push_str("[redacted]");
                    rest = &rest[needle.len()..];
                    continue 'scan;
                }
            }
            let c = rest.chars().next().expect("non-empty");
            scrubbed.push(c);
            rest = &rest[c.len_utf8()..];
        }
        scrubbed
    };
    let mut from = 0;
    while let Some(found) = out[from..].find("Bearer ") {
        let start = from + found + "Bearer ".len();
        let end = out[start..]
            .find(|c: char| c.is_whitespace() || matches!(c, ')' | '"' | '\'' | ',' | ';'))
            .map_or(out.len(), |n| start + n);
        if &out[start..end] != "[redacted]" {
            out.replace_range(start..end, "[redacted]");
        }
        from = start + "[redacted]".len();
    }
    out
}

/// Reads a regular file without following a symlink at its final component (`O_NOFOLLOW`), so a
/// file swapped for a symlink after the host checked it is refused.
pub fn read_no_follow(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn rfc3339_epoch() {
        assert_eq!(rfc3339_ms(0), "1970-01-01T00:00:00.000Z");
    }

    #[cfg(unix)]
    #[test]
    fn read_no_follow_refuses_a_symlink() {
        let dir = std::env::temp_dir().join(format!("goat2-claude-nofollow-{}", super::uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("real.png"), b"png").unwrap();
        std::os::unix::fs::symlink(dir.join("real.png"), dir.join("link.png")).unwrap();
        assert_eq!(
            super::read_no_follow(&dir.join("real.png")).unwrap(),
            b"png"
        );
        assert!(super::read_no_follow(&dir.join("link.png")).is_err());
        assert!(
            super::read_no_follow(&dir).is_err(),
            "a directory is not read"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn redact_secrets_with_extra_scrubs_real_secrets_without_poisoning_benign_values() {
        let extra = vec![
            "sk-claude-canary-99999".to_string(),
            "linear-claude-header-secret".to_string(),
        ];
        let text = "step 1 in production failed with sk-claude-canary-99999 and linear-claude-header-secret and goat-tok-01234567";
        let scrubbed = redact_secrets_with_extra(text, "goat-tok-01234567", &extra);
        assert_eq!(
            scrubbed,
            "step 1 in production failed with [redacted] and [redacted] and [redacted]"
        );
    }
}
