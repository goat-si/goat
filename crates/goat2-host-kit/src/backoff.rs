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
