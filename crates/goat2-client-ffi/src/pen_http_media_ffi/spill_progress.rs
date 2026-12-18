//! Byte-level throttled progress callbacks (`MediaProgressCallback`) with reentrancy-safe
//! serialized FIFO delivery for OPT-15 media spill.
//!
//! Guarantees:
//! - 120Hz native UI threads are never flooded: intermediate callbacks are throttled by both
//!   elapsed monotonic time (`min_interval_ms`) and byte delta (`min_bytes`).
//! - Important transitions (spill-to-disk transition, terminal completion, terminal cancellation)
//!   always emit immediately.
//! - Foreign callbacks run outside the transfer state mutex, inside `catch_unwind`, and in strict
//!   FIFO order across concurrent threads without deadlocking if a callback re-enters `cancel()`.

use std::collections::VecDeque;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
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

/// Maximum queued intermediate updates buffered while a slow foreign callback runs.
const MAX_QUEUED_PROGRESS_UPDATES: usize = 16;

/// Internal queued progress entry carrying whether this snapshot is a preserved boundary event
/// (spill transition or terminal update) that coalescing must never overwrite.
pub(super) struct QueuedProgress {
    pub(super) update: MediaProgressUpdate,
    pub(super) preserve: bool,
}

/// Reentrancy-safe bounded FIFO dispatcher separating callback delivery from transfer state locks.
///
/// Updates are enqueued while the state mutex is held (establishing a total order), and drained
/// after the state mutex is released. Only one thread owns `draining = true` at a time; normal
/// exit clears `draining` atomically under the mutex and disarms the unwind guard. When a slow
/// callback causes intermediate updates to accumulate past `MAX_QUEUED_PROGRESS_UPDATES`, the
/// newest non-preserved intermediate update is coalesced in place so memory remains bounded while
/// spill-transition and terminal snapshots are always preserved in strict FIFO order.
pub(super) struct ProgressDispatcher {
    callback: Option<Arc<dyn MediaProgressCallback>>,
    state: Mutex<DispatchState>,
}

struct DispatchState {
    queue: VecDeque<QueuedProgress>,
    draining: bool,
}

impl ProgressDispatcher {
    pub(super) fn new(callback: Option<Arc<dyn MediaProgressCallback>>) -> Self {
        Self {
            callback,
            state: Mutex::new(DispatchState {
                queue: VecDeque::new(),
                draining: false,
            }),
        }
    }

    /// Enqueues an update with bounded coalescing of intermediate updates (called under state lock).
    pub(super) fn enqueue(&self, item: QueuedProgress) {
        if self.callback.is_none() {
            return;
        }
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !item.preserve && st.queue.len() >= MAX_QUEUED_PROGRESS_UPDATES {
            // Coalesce onto the newest non-preserved intermediate entry without ever overwriting a
            // spill-transition snapshot or a terminal update.
            if let Some(last) = st.queue.back_mut()
                && !last.preserve
            {
                *last = item;
                return;
            }
        }
        st.queue.push_back(item);
    }

    /// Drains queued updates in strict FIFO order without holding any transfer state lock.
    pub(super) fn drain(&self, callback_faults: &AtomicU64) {
        let Some(cb) = self.callback.as_ref() else {
            return;
        };
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if st.draining {
                return;
            }
            st.draining = true;
        }

        // Unwind-only guard: disarmed atomically under the mutex on normal empty-queue exit so
        // `draining` is cleared at most once per ownership acquisition.
        struct DrainGuard<'a> {
            state: &'a Mutex<DispatchState>,
            armed: bool,
        }
        impl Drop for DrainGuard<'_> {
            fn drop(&mut self) {
                if self.armed {
                    let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.draining = false;
                }
            }
        }
        let mut guard = DrainGuard {
            state: &self.state,
            armed: true,
        };

        loop {
            let next = {
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                match st.queue.pop_front() {
                    Some(u) => u,
                    None => {
                        st.draining = false;
                        guard.armed = false;
                        return;
                    }
                }
            };
            if std::panic::catch_unwind(AssertUnwindSafe(|| cb.on_progress(next.update))).is_err() {
                callback_faults.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

/// Stateful throttle controller held inside a sink or source lock.
pub(super) struct ProgressThrottler {
    transfer_id: String,
    total_bytes: Option<u64>,
    has_callback: bool,
    clock: Arc<dyn ProgressClock>,
    min_interval_ms: u64,
    min_bytes: u64,
    last_emit_ms: Option<u64>,
    last_emit_bytes: u64,
    last_spilled: bool,
    terminal_sent: bool,
}

impl ProgressThrottler {
    pub(super) fn new(
        transfer_id: String,
        total_bytes: Option<u64>,
        has_callback: bool,
        clock: Arc<dyn ProgressClock>,
        min_interval_ms: u64,
        min_bytes: u64,
    ) -> Self {
        Self {
            transfer_id,
            total_bytes,
            has_callback,
            clock,
            min_interval_ms: min_interval_ms.min(MAX_PROGRESS_MIN_INTERVAL_MS),
            min_bytes,
            last_emit_ms: None,
            last_emit_bytes: 0,
            last_spilled: false,
            terminal_sent: false,
        }
    }

    pub(super) fn maybe_emit(
        &mut self,
        bytes_transferred: u64,
        spilled_to_disk: bool,
    ) -> Option<QueuedProgress> {
        if !self.has_callback || self.terminal_sent {
            return None;
        }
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
        Some(QueuedProgress {
            update: MediaProgressUpdate {
                transfer_id: self.transfer_id.clone(),
                bytes_transferred,
                total_bytes: self.total_bytes,
                spilled_to_disk,
                completed: false,
                canceled: false,
            },
            preserve: spilled_transition,
        })
    }

    pub(super) fn emit_terminal(
        &mut self,
        bytes_transferred: u64,
        spilled_to_disk: bool,
        completed: bool,
        canceled: bool,
    ) -> Option<QueuedProgress> {
        if !self.has_callback || self.terminal_sent {
            return None;
        }
        self.terminal_sent = true;
        self.last_emit_ms = Some(self.clock.now_ms());
        self.last_emit_bytes = bytes_transferred;
        self.last_spilled = spilled_to_disk;
        Some(QueuedProgress {
            update: MediaProgressUpdate {
                transfer_id: self.transfer_id.clone(),
                bytes_transferred,
                total_bytes: self.total_bytes,
                spilled_to_disk,
                completed,
                canceled,
            },
            preserve: true,
        })
    }
}
