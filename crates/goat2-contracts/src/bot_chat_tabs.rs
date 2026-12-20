//! Chronological ordering for `BotChatTab::closed_at` RFC 3339 timestamps without external
//! date-time dependencies in Layer 0 `goat2-contracts`.

/// Parse an RFC 3339 timestamp to `(utc_seconds, nanoseconds)` for chronological ordering.
/// Returns `None` for non-RFC3339 strings so callers can fall back deterministically.
pub fn parse_rfc3339_utc(s: &str) -> Option<(i64, u32)> {
    if !crate::serde_util::is_rfc3339(s) {
        return None;
    }
    let u = |r: std::ops::Range<usize>| s[r].parse::<i64>().ok();
    let (y, m, d) = (u(0..4)?, u(5..7)?, u(8..10)?);
    let (hh, mm, ss) = (u(11..13)?, u(14..16)?, u(17..19)?);
    // Howard Hinnant's civil-to-days algorithm (proleptic Gregorian, 1970-01-01 = 0).
    let (yr, mp) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = yr.div_euclid(400);
    let yoe = yr.rem_euclid(400);
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let mut secs = days * 86_400 + hh * 3_600 + mm * 60 + ss;
    let b = s.as_bytes();
    let mut i = 19;
    let mut nanos = 0u32;
    if b[i] == b'.' {
        i += 1;
        let mut scale = 100_000_000u32;
        while i < b.len() && b[i].is_ascii_digit() {
            if scale > 0 {
                nanos += u32::from(b[i] - b'0') * scale;
                scale /= 10;
            }
            i += 1;
        }
    }
    if b[i] != b'Z' {
        let sign = if b[i] == b'+' { 1 } else { -1 };
        let off = (u(i + 1..i + 3)? * 60 + u(i + 4..i + 6)?) * 60;
        secs -= sign * off;
    }
    Some((secs, nanos))
}

/// Strict total-order sort key for `BotChatTab::closed_at`:
/// - Valid RFC 3339 timestamps sort chronologically by UTC instant (`1`, `Some((secs, nanos))`),
///   regardless of fractional-second precision or timezone offset.
/// - Unparseable legacy strings sort before valid timestamps (`0`, `None`, raw string) so
///   `last_closed_chat()` prefers valid timestamps and eviction cleans corrupt timestamps first.
pub fn closed_at_order_key(at: &str) -> (u8, Option<(i64, u32)>, &str) {
    match parse_rfc3339_utc(at) {
        Some(instant) => (1, Some(instant), ""),
        None => (0, None, at),
    }
}
