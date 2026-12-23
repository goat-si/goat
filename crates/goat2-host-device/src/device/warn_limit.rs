//! Rate limit for device hub failure warnings: a client that retries every second must not fill the host log.

use std::collections::HashMap;
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

/// The same failure on the same route is logged at most once in this time.
const WARN_INTERVAL: Duration = Duration::from_secs(60);

/// When each `(failure, route)` pair was last logged. Both are fixed labels, so the map stays small.
#[derive(Default)]
pub(crate) struct WarnLimiter {
    last: StdMutex<HashMap<(&'static str, &'static str), Instant>>,
}

impl WarnLimiter {
    /// Whether this failure should be logged now.
    pub(crate) fn admit(&self, failure: &'static str, route: &'static str) -> bool {
        self.admit_at(failure, route, Instant::now())
    }

    fn admit_at(&self, failure: &'static str, route: &'static str, now: Instant) -> bool {
        let mut last = self.last.lock().unwrap_or_else(|p| p.into_inner());
        let due = last
            .get(&(failure, route))
            .is_none_or(|at| now.saturating_duration_since(*at) >= WARN_INTERVAL);
        if due {
            last.insert((failure, route), now);
        }
        due
    }
}

/// The exit code of a process; on Unix a process ended by a signal reads as 128 plus the signal number.
pub(crate) fn exit_code(status: std::process::ExitStatus) -> Option<i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        status.code().or_else(|| status.signal().map(|s| 128 + s))
    }
    #[cfg(not(unix))]
    status.code()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b10_a_repeated_failure_is_logged_again_only_after_the_interval() {
        let limiter = WarnLimiter::default();
        let t0 = Instant::now();
        assert!(limiter.admit_at("gone", "devices", t0));
        assert!(!limiter.admit_at("gone", "devices", t0 + WARN_INTERVAL / 2));
        assert!(limiter.admit_at("gone", "simulator_api", t0));
        assert!(limiter.admit_at("broken", "devices", t0));
        assert!(limiter.admit_at("gone", "devices", t0 + WARN_INTERVAL));
    }
}
