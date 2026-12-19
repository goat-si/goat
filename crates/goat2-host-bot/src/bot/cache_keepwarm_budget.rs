//! The shared keepwarm budget of [super::BotCacheLifecycleManager]: a rolling-hour token cap,
//! held while a request is planned and settled at the provider's total, or at the estimate when a
//! dispatched request is aborted.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use super::{ROLLING_HOUR, Shared};

pub(super) fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) struct Spend {
    pub(super) at: SystemTime,
    pub(super) tokens: u64,
}

pub(super) struct KeepwarmBudget {
    pub(super) cap: u64,
    pub(super) reserved: u64,
    pub(super) settled: Vec<Spend>,
}

impl KeepwarmBudget {
    pub(super) fn new(cap: u64) -> Self {
        Self {
            cap,
            reserved: 0,
            settled: Vec::new(),
        }
    }

    pub(super) fn prune(&mut self, now: SystemTime) {
        self.settled
            .retain(|spend| match now.duration_since(spend.at) {
                Ok(age) => age < ROLLING_HOUR,
                Err(_) => true,
            });
    }

    pub(super) fn settled_sum(&self) -> u64 {
        self.settled
            .iter()
            .fold(0u64, |total, spend| total.saturating_add(spend.tokens))
    }

    pub(super) fn try_reserve(&mut self, estimate: u64, now: SystemTime) -> bool {
        self.prune(now);
        let used = self.settled_sum().saturating_add(self.reserved);
        if used.saturating_add(estimate) > self.cap {
            return false;
        }
        self.reserved = self.reserved.saturating_add(estimate);
        true
    }

    pub(super) fn commit(&mut self, estimate: u64, actual: u64, now: SystemTime) {
        self.reserved = self.reserved.saturating_sub(estimate);
        if actual > 0 {
            self.settled.push(Spend {
                at: now,
                tokens: actual,
            });
        }
        self.prune(now);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReserveState {
    Held,
    Dispatched,
    Closed,
}

/// Outstanding hold on the shared cap.
///
/// [`BudgetReservation::release`] records nothing because the request never left. [`Drop`] after
/// [`BudgetReservation::mark_dispatched`] records the estimate, including when the task is aborted
/// while the ping is in flight. [`BudgetReservation::settle`] records the provider's total.
pub(super) struct BudgetReservation {
    pub(super) shared: Arc<Shared>,
    pub(super) estimate: u64,
    pub(super) state: ReserveState,
}

impl BudgetReservation {
    pub(super) fn try_new(shared: &Arc<Shared>, estimate: u64, now: SystemTime) -> Option<Self> {
        if !lock(&shared.budget).try_reserve(estimate, now) {
            return None;
        }
        Some(Self {
            shared: Arc::clone(shared),
            estimate,
            state: ReserveState::Held,
        })
    }

    pub(super) fn mark_dispatched(&mut self) {
        if self.state == ReserveState::Held {
            self.state = ReserveState::Dispatched;
        }
    }

    pub(super) fn settle(mut self, actual: u64) {
        self.close(actual);
    }

    pub(super) fn release(mut self) {
        self.close(0);
    }

    pub(super) fn close(&mut self, actual: u64) {
        if self.state == ReserveState::Closed {
            return;
        }
        let now = self.shared.clock.now();
        lock(&self.shared.budget).commit(self.estimate, actual, now);
        self.state = ReserveState::Closed;
    }
}

impl Drop for BudgetReservation {
    fn drop(&mut self) {
        match self.state {
            ReserveState::Closed => {}
            ReserveState::Held => self.close(0),
            ReserveState::Dispatched => {
                let estimate = self.estimate;
                self.close(estimate);
            }
        }
    }
}
