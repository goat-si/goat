//! Shared UTC RFC 3339 timestamp formatting and strict parsing helpers.
//!
//! The pure formatting and parsing live in goat2-usage; only the functions that read the clock are here.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub use goat2_usage::time::{normalize_rfc3339, parse_rfc3339_ms, rfc3339_ms};

/// Current time in milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Current time as canonical UTC RFC 3339 (`YYYY-MM-DDTHH:MM:SS.sssZ`).
pub fn now_rfc3339() -> String {
    rfc3339_ms(now_ms())
}

/// Canonical UTC RFC 3339 time `after` from now.
pub fn rfc3339_after(after: Duration) -> String {
    let delta = i64::try_from(after.as_millis()).unwrap_or(i64::MAX);
    rfc3339_ms(now_ms().saturating_add(delta))
}
