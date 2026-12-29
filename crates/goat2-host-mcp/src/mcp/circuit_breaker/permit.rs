//! RAII call permit for [`super::McpCircuitBreaker`].

use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;
use std::time::Instant;

use super::types::CircuitKey;
use super::{BreakerInner, EntryState, prune_failures};

/// RAII call permit returned by [`super::McpCircuitBreaker::acquire`] /
/// [`super::McpCircuitBreaker::acquire_at`].
///
/// Callers record the outcome via [`CircuitPermit::record_success`],
/// [`CircuitPermit::record_failure`], or [`CircuitPermit::release_neutral`] (or their `*_at`
/// variants). If a half-open probe permit is dropped without settling (e.g. on task cancellation
/// or panic), `Drop` releases the in-flight slot and re-opens the circuit so the half-open state
/// can never deadlock.
pub struct CircuitPermit {
    inner: Arc<BreakerInner>,
    key: CircuitKey,
    is_half_open: bool,
    epoch: u64,
    settled: bool,
}

impl fmt::Debug for CircuitPermit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CircuitPermit")
            .field("key", &self.key)
            .field("is_half_open", &self.is_half_open)
            .field("settled", &self.settled)
            .finish()
    }
}

impl CircuitPermit {
    pub(super) fn new(
        inner: Arc<BreakerInner>,
        key: CircuitKey,
        is_half_open: bool,
        epoch: u64,
    ) -> Self {
        Self {
            inner,
            key,
            is_half_open,
            epoch,
            settled: false,
        }
    }

    /// Whether this permit represents an admitted half-open recovery probe.
    pub fn is_half_open_probe(&self) -> bool {
        self.is_half_open
    }

    /// Key associated with this permit.
    pub fn key(&self) -> &CircuitKey {
        &self.key
    }

    /// Record call success at `Instant::now()`.
    pub fn record_success(self) {
        self.record_success_at(Instant::now());
    }

    /// Record call success at an explicit monotonic instant `now`.
    pub fn record_success_at(mut self, now: Instant) {
        self.settled = true;
        let mut table = self.inner.lock_table();
        let config = self.inner.config;
        let Some(entry) = table.entries.get_mut(&self.key) else {
            return;
        };
        entry.last_activity = now;
        match &mut entry.state {
            EntryState::Closed { failures } => {
                if entry.epoch != self.epoch {
                    return;
                }
                prune_failures(failures, config.window, now);
            }
            EntryState::HalfOpen {
                in_flight,
                consecutive_successes,
                ..
            } => {
                if self.is_half_open && entry.epoch == self.epoch {
                    *in_flight = in_flight.saturating_sub(1);
                    *consecutive_successes = consecutive_successes.saturating_add(1);
                    if *consecutive_successes >= config.half_open_success_threshold {
                        entry.state = EntryState::Closed {
                            failures: VecDeque::new(),
                        };
                        entry.epoch = entry.epoch.wrapping_add(1);
                    }
                }
            }
            EntryState::Open { .. } => {}
        }
    }

    /// Record call failure at `Instant::now()`.
    pub fn record_failure(self) {
        self.record_failure_at(Instant::now());
    }

    /// Record call failure at an explicit monotonic instant `now`.
    pub fn record_failure_at(mut self, now: Instant) {
        self.settled = true;
        let mut table = self.inner.lock_table();
        let config = self.inner.config;
        let Some(entry) = table.entries.get_mut(&self.key) else {
            return;
        };
        entry.last_activity = now;
        match &mut entry.state {
            EntryState::Closed { failures } => {
                if entry.epoch != self.epoch {
                    return;
                }
                prune_failures(failures, config.window, now);
                failures.push_back(now);
                if failures.len() >= config.failure_threshold {
                    let count = failures.len();
                    entry.state = EntryState::Open {
                        opened_at: now,
                        failure_count: count,
                    };
                    entry.epoch = entry.epoch.wrapping_add(1);
                }
            }
            EntryState::HalfOpen {
                failure_count,
                in_flight,
                ..
            } => {
                if self.is_half_open && entry.epoch == self.epoch {
                    *in_flight = in_flight.saturating_sub(1);
                    let count = failure_count.saturating_add(1);
                    entry.state = EntryState::Open {
                        opened_at: now,
                        failure_count: count,
                    };
                    entry.epoch = entry.epoch.wrapping_add(1);
                }
            }
            EntryState::Open { .. } => {}
        }
    }

    /// Release this permit neutrally at `Instant::now()` without penalizing downstream health.
    ///
    /// Used for caller/domain refusals (`PermissionDenied`, `InvalidRequest`, `NotFound`,
    /// `Conflict`, etc.) so a bad caller request during a half-open probe does not re-open the
    /// circuit for another full cooldown.
    pub fn release_neutral(self) {
        self.release_neutral_at(Instant::now());
    }

    /// Release this permit neutrally at an explicit monotonic instant `now`.
    ///
    /// In `HalfOpen`, decrements `in_flight` while keeping the circuit in `HalfOpen` so the next
    /// valid probe can run immediately. In `Closed` or `Open`, this is a no-op.
    pub fn release_neutral_at(mut self, now: Instant) {
        self.settled = true;
        if !self.is_half_open {
            return;
        }
        let mut table = self.inner.lock_table();
        let Some(entry) = table.entries.get_mut(&self.key) else {
            return;
        };
        if entry.epoch != self.epoch {
            return;
        }
        if let EntryState::HalfOpen { in_flight, .. } = &mut entry.state {
            *in_flight = in_flight.saturating_sub(1);
            entry.last_activity = now;
        }
    }
}

impl Drop for CircuitPermit {
    fn drop(&mut self) {
        if self.settled || !self.is_half_open {
            return;
        }
        let mut table = self.inner.lock_table();
        let Some(entry) = table.entries.get_mut(&self.key) else {
            return;
        };
        if entry.epoch != self.epoch {
            return;
        }
        if let EntryState::HalfOpen {
            failure_count,
            in_flight,
            ..
        } = &mut entry.state
        {
            *in_flight = in_flight.saturating_sub(1);
            // Keep monotonic ordering when callers drive tests with future synthetic instants.
            let reopen_at = Instant::now().max(entry.last_activity);
            let count = *failure_count;
            entry.state = EntryState::Open {
                opened_at: reopen_at,
                failure_count: count,
            };
            entry.last_activity = reopen_at;
            entry.epoch = entry.epoch.wrapping_add(1);
        }
    }
}
