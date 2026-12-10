//! The pause a 429 starts for one credential (v1 `SourceControlRateLimit`,
//! `packages/v1/source-control-core/src/server/SourceControlRateLimit.ts`): while it lasts a background read
//! fails at once; a write still goes out. A success after the pause ends clears it. The helper kept
//! this per helper generation; here it lives as long as the backend.

use std::collections::HashMap;
use std::sync::Mutex;

const FALLBACK_COOLDOWN_MS: u64 = 30_000;
const MAX_FALLBACK_COOLDOWN_MS: u64 = 15 * 60_000;
const MAX_ENTRIES: usize = 1024;

#[derive(Clone, Copy, Debug, Default)]
struct Entry {
    attempt: u32,
    generation: u64,
    retry_at: u64,
}

#[derive(Default)]
pub(super) struct RateLimits {
    entries: Mutex<HashMap<String, Entry>>,
}

fn fallback_cooldown_ms(attempt: u32) -> u64 {
    let factor = 2u64.saturating_pow(attempt.saturating_sub(1));
    FALLBACK_COOLDOWN_MS
        .saturating_mul(factor)
        .min(MAX_FALLBACK_COOLDOWN_MS)
}

/// `retryAtFromHeader`: whole seconds, or an HTTP date in the future, in epoch milliseconds.
pub(super) fn retry_at_from_header(value: Option<&str>, now: u64) -> Option<u64> {
    let value = value?.trim();
    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        let seconds: u64 = value.parse().ok()?;
        return now
            .checked_add(seconds.checked_mul(1000)?)
            .filter(|at| *at <= 9_007_199_254_740_991);
    }
    let at = chrono::DateTime::parse_from_rfc2822(value)
        .ok()?
        .timestamp_millis();
    u64::try_from(at).ok().filter(|at| *at > now)
}

impl RateLimits {
    /// `check`: the lease, or the time the pause ends.
    pub(super) fn check(&self, key: &str, allow_paused: bool, now: u64) -> Result<u64, u64> {
        let entries = self.entries.lock().map_err(|_| now)?;
        match entries.get(key) {
            Some(entry) if entry.retry_at > now && !allow_paused => Err(entry.retry_at),
            Some(entry) => Ok(entry.generation),
            None => Ok(0),
        }
    }

    /// `recordRateLimit` (no decay or minimum cooldown: Bitbucket passes neither).
    pub(super) fn record_rate_limit(&self, key: &str, lease: u64, retry_at: Option<u64>, now: u64) {
        let Ok(mut entries) = self.entries.lock() else {
            return;
        };
        let previous = entries.get(key).copied();
        if let Some(previous) = previous.filter(|previous| previous.generation > lease) {
            if previous.retry_at <= now && retry_at.is_none_or(|at| at <= now) {
                return;
            }
            let later = retry_at
                .filter(|at| *at > previous.retry_at)
                .unwrap_or(previous.retry_at);
            entries.insert(
                key.to_owned(),
                Entry {
                    retry_at: later,
                    ..previous
                },
            );
            return;
        }
        let attempt = previous.map_or(0, |previous| previous.attempt) + 1;
        let proposed = retry_at
            .filter(|at| *at > now)
            .unwrap_or_else(|| now + fallback_cooldown_ms(attempt));
        let retry_at = match previous {
            Some(previous) if previous.retry_at > now => previous.retry_at.max(proposed),
            _ => proposed,
        };
        if entries.len() >= MAX_ENTRIES && !entries.contains_key(key) {
            entries.retain(|_, entry| entry.retry_at > now);
        }
        entries.insert(
            key.to_owned(),
            Entry {
                attempt,
                generation: previous
                    .map_or(0, |previous| previous.generation)
                    .max(lease)
                    + 1,
                retry_at,
            },
        );
    }

    /// `recordSuccess`: a success under the current lease, after the pause, clears it.
    pub(super) fn record_success(&self, key: &str, lease: u64, now: u64) {
        let Ok(mut entries) = self.entries.lock() else {
            return;
        };
        if let Some(previous) = entries.get(key).copied() {
            if previous.generation == lease && previous.retry_at <= now {
                entries.insert(
                    key.to_owned(),
                    Entry {
                        attempt: 0,
                        generation: previous.generation,
                        retry_at: 0,
                    },
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_429_pauses_background_reads_until_its_time() {
        let limits = RateLimits::default();
        let lease = limits.check("k", false, 1_000).unwrap();
        limits.record_rate_limit("k", lease, Some(5_000), 1_000);
        assert_eq!(limits.check("k", false, 2_000), Err(5_000));
        assert!(limits.check("k", true, 2_000).is_ok());
        assert!(limits.check("other", false, 2_000).is_ok());
        let lease = limits.check("k", false, 6_000).unwrap();
        limits.record_success("k", lease, 6_000);
        assert_eq!(limits.check("k", false, 6_000), Ok(lease));
        // Without a Retry-After the pause backs off from 30 seconds.
        limits.record_rate_limit("k", lease, None, 10_000);
        assert_eq!(limits.check("k", false, 10_001), Err(40_000));
    }

    #[test]
    fn retry_after_reads_seconds_and_dates() {
        assert_eq!(retry_at_from_header(Some("3"), 1_000), Some(4_000));
        assert_eq!(retry_at_from_header(Some(" 0 "), 1_000), Some(1_000));
        assert_eq!(retry_at_from_header(Some("soon"), 1_000), None);
        assert_eq!(retry_at_from_header(None, 1_000), None);
        assert!(retry_at_from_header(Some("Wed, 21 Oct 2099 07:28:00 GMT"), 1_000).is_some());
    }
}
