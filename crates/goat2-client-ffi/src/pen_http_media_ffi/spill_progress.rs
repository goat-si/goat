//! Byte-level throttled progress callbacks (`MediaProgressCallback`) for OPT-15 media spill.
//!
//! Guarantees:
//! - 120Hz native UI threads are never flooded: intermediate callbacks are throttled by both
//!   elapsed monotonic time (`min_interval_ms`) and byte delta (`min_bytes`).
//! - Important transitions (spill-to-disk transition, terminal completion, terminal cancellation)
//!   always emit immediately.
//! - Foreign callbacks are invoked outside any Rust lock and inside `catch_unwind`.

use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Default minimum interval between non-terminal progress callbacks (~60Hz cap for 120Hz UIs).
pub const DEFAULT_PROGRESS_MIN_INTERVAL_MS: u64 = 16;
/// Default minimum byte delta between non-terminal progress callbacks (32 KiB).
pub const DEFAULT_PROGRESS_MIN_BYTES: u64 = 32 * 1024;
/// Upper cap on configured progress throttle interval (5 seconds).
pub const MAX_PROGRESS_MIN_INTERVAL_MS: u64 = 5_000;

/// Byte-level progress snapshot delivered to Swift/Kotlin via [`MediaProgressCallback`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MediaProgressUpdate {
    pub transfer_id: String,
    pub bytes_transferred: u64,
    pub total_bytes: Option<u64>,
    pub spilled_to_disk: bool,
    pub completed: bool,
    pub canceled: bool,
}

/// Foreign progress listener implemented by Swift/Kotlin UI layers.
#[uniffi::export(foreign)]
pub trait MediaProgressCallback: Send + Sync {
    fn on_progress(&self, update: MediaProgressUpdate);
}

/// Monotonic millisecond clock abstraction so progress throttling is deterministically testable
/// without wall-clock sleeps.
pub(super) trait ProgressClock: Send + Sync {
    fn now_ms(&self) -> u64;
}

pub(super) struct MonotonicProgressClock {
    origin: Instant,
}

impl MonotonicProgressClock {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            origin: Instant::now(),
        })
    }
}

impl ProgressClock for MonotonicProgressClock {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

/// Stateful throttle controller held inside a sink or source lock; returns a pending callback
/// payload to invoke AFTER the lock is dropped.
pub(super) struct ProgressThrottler {
    transfer_id: String,
    total_bytes: Option<u64>,
    callback: Option<Arc<dyn MediaProgressCallback>>,
    clock: Arc<dyn ProgressClock>,
    min_interval_ms: u64,
    min_bytes: u64,
    last_emit_ms: Option<u64>,
    last_emit_bytes: u64,
    last_spilled: bool,
    terminal_sent: bool,
}

pub(super) type PendingProgress = (Arc<dyn MediaProgressCallback>, MediaProgressUpdate);

impl ProgressThrottler {
    pub(super) fn new(
        transfer_id: String,
        total_bytes: Option<u64>,
        callback: Option<Arc<dyn MediaProgressCallback>>,
        clock: Arc<dyn ProgressClock>,
        min_interval_ms: u64,
        min_bytes: u64,
    ) -> Self {
        Self {
            transfer_id,
            total_bytes,
            callback,
            clock,
            min_interval_ms: min_interval_ms.min(MAX_PROGRESS_MIN_INTERVAL_MS),
            min_bytes,
            last_emit_ms: None,
            last_emit_bytes: 0,
            last_spilled: false,
            terminal_sent: false,
        }
    }

    /// Evaluates whether an intermediate progress update should fire right now.
    pub(super) fn maybe_emit(
        &mut self,
        bytes_transferred: u64,
        spilled_to_disk: bool,
    ) -> Option<PendingProgress> {
        if self.terminal_sent {
            return None;
        }
        let cb = self.callback.as_ref()?;
        let now = self.clock.now_ms();
        let spilled_transition = spilled_to_disk && !self.last_spilled;
        let first_emit = self.last_emit_ms.is_none();
        let interval_elapsed = self
            .last_emit_ms
            .is_none_or(|prev| now.saturating_sub(prev) >= self.min_interval_ms);
        let bytes_elapsed =
            bytes_transferred.saturating_sub(self.last_emit_bytes) >= self.min_bytes;

        let should_emit = spilled_transition
            || (first_emit && bytes_transferred > 0 && bytes_elapsed)
            || (interval_elapsed && bytes_elapsed);
        if !should_emit {
            return None;
        }

        self.last_emit_ms = Some(now);
        self.last_emit_bytes = bytes_transferred;
        self.last_spilled = spilled_to_disk;
        Some((
            Arc::clone(cb),
            MediaProgressUpdate {
                transfer_id: self.transfer_id.clone(),
                bytes_transferred,
                total_bytes: self.total_bytes,
                spilled_to_disk,
                completed: false,
                canceled: false,
            },
        ))
    }

    /// Always prepares a terminal completion or cancellation update once.
    pub(super) fn emit_terminal(
        &mut self,
        bytes_transferred: u64,
        spilled_to_disk: bool,
        completed: bool,
        canceled: bool,
    ) -> Option<PendingProgress> {
        if self.terminal_sent {
            return None;
        }
        self.terminal_sent = true;
        let cb = self.callback.as_ref()?;
        self.last_emit_ms = Some(self.clock.now_ms());
        self.last_emit_bytes = bytes_transferred;
        self.last_spilled = spilled_to_disk;
        Some((
            Arc::clone(cb),
            MediaProgressUpdate {
                transfer_id: self.transfer_id.clone(),
                bytes_transferred,
                total_bytes: self.total_bytes,
                spilled_to_disk,
                completed,
                canceled,
            },
        ))
    }
}

/// Invokes a foreign progress callback outside any Rust lock, catching any panic.
pub(super) fn deliver_progress(pending: Option<PendingProgress>, callback_faults: &AtomicU64) {
    let Some((cb, update)) = pending else {
        return;
    };
    if std::panic::catch_unwind(AssertUnwindSafe(|| cb.on_progress(update))).is_err() {
        callback_faults.fetch_add(1, Ordering::Relaxed);
    }
}
