//! Non-screen parallel execution gate (cap 4), with a separate screen lane (cap 1).
//!
//! Security & resilience invariants:
//! - Up to [`NON_SCREEN_MAX_CONCURRENCY`] (`4`) non-screen executions run concurrently.
//! - At most [`SCREEN_MAX_CONCURRENCY`] (`1`) execution holds this gate's screen lane. Screen cells do
//!   not take it: they take a desktop, browser or phone lane at their first input
//!   (`goat2-host-screen`, `screen/lanes.rs`).
//! - Independent lane semaphores prevent screen exclusion from blocking the non-screen lane
//!   inside this gate itself; callers that layer an outer capacity semaphore (such as the screen
//!   supervisor's FIFO admission slots) acquire the outer slot first to maintain a strict,
//!   deadlock-free lock hierarchy.

use std::sync::Arc;

use thiserror::Error;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};

/// Maximum concurrent non-screen executions allowed in parallel.
pub const NON_SCREEN_MAX_CONCURRENCY: usize = 4;

/// Maximum concurrent screen executions allowed (strict single-screen exclusion).
pub const SCREEN_MAX_CONCURRENCY: usize = 1;

/// Execution lane classifying whether an execution touches the shared interactive screen surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExecutionLane {
    /// Non-screen execution (shell/tool/code cell): up to 4 concurrent executions.
    NonScreen,
    /// Interactive screen execution (desktop/browser/phone UI): strict single-screen exclusion.
    Screen,
}

/// Failure returned when acquiring an [`ExecutionPermit`] cannot proceed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConcurrencyError {
    #[error("non-screen parallel execution cap ({cap}) reached")]
    NonScreenCapacityFull { cap: usize },
    #[error("screen execution lane is busy (single-screen exclusion active)")]
    ScreenBusy,
    #[error("execution concurrency wait cancelled")]
    Cancelled,
    #[error("execution concurrency gate closed")]
    Closed,
}

/// RAII permit representing one active execution slot on its [`ExecutionLane`].
#[derive(Debug)]
pub struct ExecutionPermit {
    lane: ExecutionLane,
    _permit: OwnedSemaphorePermit,
}

impl ExecutionPermit {
    pub const fn lane(&self) -> ExecutionLane {
        self.lane
    }
}

/// Host execution concurrency gate enforcing non-screen parallelism (cap 4) alongside
/// strict single-screen exclusion (cap 1).
#[derive(Debug, Clone)]
pub struct ExecutionConcurrencyGate {
    non_screen_cap: usize,
    non_screen_slots: Arc<Semaphore>,
    screen_slot: Arc<Semaphore>,
}

impl Default for ExecutionConcurrencyGate {
    fn default() -> Self {
        Self::new()
    }
}

/// Upper safety clamp for custom non-screen concurrency caps (prevents `Semaphore::new` panic).
pub const MAX_CUSTOM_NON_SCREEN_CAP: usize = 1024;

impl ExecutionConcurrencyGate {
    /// Construct a gate with the default cap of 4 parallel non-screen executions and 1 exclusive
    /// screen execution.
    pub fn new() -> Self {
        Self::with_non_screen_cap(NON_SCREEN_MAX_CONCURRENCY)
    }

    /// Construct a gate with a custom non-screen cap (`1..=MAX_CUSTOM_NON_SCREEN_CAP`)
    /// while preserving strict single-screen exclusion (`1`).
    pub fn with_non_screen_cap(non_screen_cap: usize) -> Self {
        let cap = non_screen_cap.clamp(1, MAX_CUSTOM_NON_SCREEN_CAP);
        Self {
            non_screen_cap: cap,
            non_screen_slots: Arc::new(Semaphore::new(cap)),
            screen_slot: Arc::new(Semaphore::new(SCREEN_MAX_CONCURRENCY)),
        }
    }

    /// Non-blocking slot acquisition. Fails closed with [`ConcurrencyError::ScreenBusy`] or
    /// [`ConcurrencyError::NonScreenCapacityFull`] if the lane is currently full.
    pub fn try_acquire(&self, lane: ExecutionLane) -> Result<ExecutionPermit, ConcurrencyError> {
        let sem = match lane {
            ExecutionLane::NonScreen => &self.non_screen_slots,
            ExecutionLane::Screen => &self.screen_slot,
        };
        match sem.clone().try_acquire_owned() {
            Ok(permit) => Ok(ExecutionPermit {
                lane,
                _permit: permit,
            }),
            Err(_) => match lane {
                ExecutionLane::NonScreen => Err(ConcurrencyError::NonScreenCapacityFull {
                    cap: self.non_screen_cap,
                }),
                ExecutionLane::Screen => Err(ConcurrencyError::ScreenBusy),
            },
        }
    }

    /// Asynchronously wait for a permit on `lane`.
    pub async fn acquire(&self, lane: ExecutionLane) -> Result<ExecutionPermit, ConcurrencyError> {
        let sem = match lane {
            ExecutionLane::NonScreen => self.non_screen_slots.clone(),
            ExecutionLane::Screen => self.screen_slot.clone(),
        };
        let permit = sem
            .acquire_owned()
            .await
            .map_err(|_| ConcurrencyError::Closed)?;
        Ok(ExecutionPermit {
            lane,
            _permit: permit,
        })
    }

    /// Asynchronously wait for a permit on `lane`, aborting cleanly if `cancel` changes.
    pub async fn acquire_cancellable(
        &self,
        lane: ExecutionLane,
        cancel: &mut watch::Receiver<u64>,
    ) -> Result<ExecutionPermit, ConcurrencyError> {
        let sem = match lane {
            ExecutionLane::NonScreen => self.non_screen_slots.clone(),
            ExecutionLane::Screen => self.screen_slot.clone(),
        };
        tokio::select! {
            biased;
            _ = cancel.changed() => Err(ConcurrencyError::Cancelled),
            res = sem.acquire_owned() => {
                let permit = res.map_err(|_| ConcurrencyError::Closed)?;
                Ok(ExecutionPermit {
                    lane,
                    _permit: permit,
                })
            }
        }
    }

    /// Number of currently active non-screen executions (`0..=non_screen_cap`).
    pub fn active_non_screen(&self) -> usize {
        self.non_screen_cap
            .saturating_sub(self.non_screen_slots.available_permits())
    }

    /// Number of currently active screen executions (`0` or `1`).
    pub fn active_screen(&self) -> usize {
        SCREEN_MAX_CONCURRENCY.saturating_sub(self.screen_slot.available_permits())
    }

    /// Configured non-screen concurrency cap.
    pub const fn non_screen_cap(&self) -> usize {
        self.non_screen_cap
    }
}
