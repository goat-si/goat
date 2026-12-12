//! Bounded exponential restart backoff (moved from `goat2-host/src/pen_supervisor.rs`, Perf-R7, to keep the
//! goat2-host facade from growing).

use std::time::Duration;

/// Bounded exponential backoff policy that resets after a stable run.
#[derive(Debug, Clone)]
pub struct BackoffPolicy {
    initial: Duration,
    max: Duration,
    stable_run_threshold: Duration,
    current: Duration,
}

impl BackoffPolicy {
    pub fn new(initial: Duration, max: Duration, stable_run_threshold: Duration) -> Self {
        let safe_initial = initial.max(Duration::from_millis(1));
        let safe_max = max.max(safe_initial);
        Self {
            initial: safe_initial,
            max: safe_max,
            stable_run_threshold,
            current: Duration::ZERO,
        }
    }

    /// Computes the next retry delay given how long the previous run lasted.
    pub fn next_delay(&mut self, run_duration: Duration) -> Duration {
        if run_duration >= self.stable_run_threshold {
            self.current = self.initial;
            return self.current;
        }
        if self.current.is_zero() {
            self.current = self.initial;
        } else {
            self.current = self.current.saturating_mul(2).clamp(self.initial, self.max);
        }
        self.current
    }

    /// Resets the backoff state so the next failure starts at `initial`.
    pub fn reset(&mut self) {
        self.current = Duration::ZERO;
    }
}

/// Pacing for a background writer that retries a failed write, as the host's ui-state.json writer does (#5619). A
/// full disk made that writer retry every 500 ms and warn every time; with this the wait doubles with each failure in a
/// row up to 30 s, a failure is logged when it starts or its error changes, and one line says when writes work again.
/// The caller keeps its state dirty while writes fail, so a shutdown flush still writes it.
#[derive(Debug, Default)]
pub struct WriteRetryBackoff {
    failures: u32,
    last_error: Option<String>,
}

impl WriteRetryBackoff {
    const BASE_MS: u64 = 500;
    const MAX_MS: u64 = 30_000;

    /// The wait before the next write: 500 ms, doubled for each failure in a row, at most 30 s.
    pub fn delay(&self) -> Duration {
        Duration::from_millis((Self::BASE_MS << self.failures.min(6)).min(Self::MAX_MS))
    }

    /// A failed write; true when it should be logged (the first failure in a row, or a different error).
    pub fn failed(&mut self, error: &str) -> bool {
        self.failures = self.failures.saturating_add(1);
        let new = self.last_error.as_deref() != Some(error);
        if new {
            self.last_error = Some(error.to_owned());
        }
        new
    }

    /// A write that went through: how many failed before it, when any did.
    pub fn succeeded(&mut self) -> Option<u32> {
        let failures = std::mem::take(&mut self.failures);
        self.last_error = None;
        (failures > 0).then_some(failures)
    }

    /// Records one write of \`file\` and logs it the backoff way; true when it failed (the caller stays dirty).
    pub fn settle(&mut self, file: &str, outcome: Result<(), String>) -> bool {
        match outcome {
            Ok(()) => {
                if let Some(failed) = self.succeeded() {
                    tracing::info!(file, failed, "written again after failed writes");
                }
                false
            }
            Err(error) => {
                if self.failed(&error) {
                    let retry_ms = u64::try_from(self.delay().as_millis()).unwrap_or(u64::MAX);
                    tracing::warn!(file, %error, retry_ms, "not written; retrying with backoff");
                }
                true
            }
        }
    }
}

#[cfg(test)]
mod write_retry_tests {
    use super::WriteRetryBackoff;
    use std::time::Duration;

    /// #5619: failures in a row stretch the wait to 30 s, the same error is logged once, and the first write that works
    /// says so once and resets the wait.
    #[test]
    fn failed_writes_back_off_log_once_per_error_and_reset_on_success() {
        let mut backoff = WriteRetryBackoff::default();
        assert_eq!(backoff.delay(), Duration::from_millis(500));
        let enospc = "No space left on device (os error 28)";
        let mut logged = 0;
        let mut delays = Vec::new();
        for _ in 0..10 {
            if backoff.failed(enospc) {
                logged += 1;
            }
            delays.push(backoff.delay().as_millis());
        }
        assert_eq!(logged, 1, "the same error is logged once");
        assert_eq!(
            delays,
            vec![
                1_000, 2_000, 4_000, 8_000, 16_000, 30_000, 30_000, 30_000, 30_000, 30_000
            ]
        );
        assert!(
            backoff.failed("Permission denied (os error 13)"),
            "a different error is logged"
        );
        assert_eq!(backoff.succeeded(), Some(11));
        assert_eq!(backoff.delay(), Duration::from_millis(500));
        assert_eq!(
            backoff.succeeded(),
            None,
            "a write after a write says nothing"
        );
        assert!(
            backoff.failed(enospc),
            "the same error after a recovery is logged again"
        );
    }

    #[test]
    fn settle_says_whether_the_caller_stays_dirty() {
        let mut backoff = WriteRetryBackoff::default();
        assert!(backoff.settle("ui-state.json", Err("disk full".into())));
        assert_eq!(backoff.delay(), Duration::from_millis(1_000));
        assert!(!backoff.settle("ui-state.json", Ok(())));
        assert_eq!(backoff.delay(), Duration::from_millis(500));
    }
}
