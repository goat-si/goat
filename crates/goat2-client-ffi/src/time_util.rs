//! Shared wall-clock UNIX millisecond helpers for `goat2-client-ffi`.
//!
//! Wall-clock reads live strictly in `goat2-client-ffi` so `goat2-client-core` stays pure and
//! deterministic.

use std::time::{SystemTime, UNIX_EPOCH};

/// Current UNIX epoch timestamp in milliseconds (`u64`), saturating to `u64::MAX` on overflow and
/// returning `0` if the system clock precedes the UNIX epoch.
pub(crate) fn unix_now_ms_u64() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Current UNIX epoch timestamp in milliseconds (`i64`), saturating to `i64::MAX` on overflow and
/// returning `0` if the system clock precedes the UNIX epoch.
pub(crate) fn unix_now_ms_i64() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}
