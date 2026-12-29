//! Shared FFI boundary, state-guard, and progress-dispatch helpers for `MediaSpillSource` and
//! `MediaSpillSink`.

use std::panic::AssertUnwindSafe;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use crate::pen_http_media_ffi::spill_progress::{
    DEFAULT_PROGRESS_MIN_BYTES, DEFAULT_PROGRESS_MIN_INTERVAL_MS, ProgressClock,
    ProgressDispatcher, ProgressThrottler, QueuedProgress,
};
use crate::pen_http_media_ffi::spill_types::{MediaSpillError, MediaSpillState};

/// Returns `Ok(())` iff `state` is [`MediaSpillState::Active`], mapping closed/canceled states
/// uniformly across spill source and sink operations.
pub(crate) fn ensure_active(state: MediaSpillState) -> Result<(), MediaSpillError> {
    match state {
        MediaSpillState::Active => Ok(()),
        MediaSpillState::Canceled => Err(MediaSpillError::Canceled),
        MediaSpillState::Finalized | MediaSpillState::Failed => Err(MediaSpillError::AlreadyClosed),
    }
}

/// Builds a [`ProgressThrottler`] applying canonical default thresholds when omitted.
pub(crate) fn build_progress_throttler(
    transfer_id: String,
    expected_total_bytes: Option<u64>,
    has_callback: bool,
    clock: Arc<dyn ProgressClock>,
    progress_min_interval_ms: Option<u64>,
    progress_min_bytes: Option<u64>,
) -> ProgressThrottler {
    let min_interval_ms = progress_min_interval_ms.unwrap_or(DEFAULT_PROGRESS_MIN_INTERVAL_MS);
    let min_bytes = progress_min_bytes.unwrap_or(DEFAULT_PROGRESS_MIN_BYTES);
    ProgressThrottler::new(
        transfer_id,
        expected_total_bytes,
        has_callback,
        clock,
        min_interval_ms,
        min_bytes,
    )
}

/// Runs `f` inside `catch_unwind`, converting any panic to [`MediaSpillError::Internal`].
pub(crate) fn catch_unwind_result<T>(
    f: impl FnOnce() -> Result<T, MediaSpillError>,
) -> Result<T, MediaSpillError> {
    match std::panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(res) => res,
        Err(_) => Err(MediaSpillError::Internal),
    }
}

/// Reads a snapshot value from `mutex` under `catch_unwind`, returning `default` on lock poison or
/// panic.
pub(crate) fn catch_unwind_lock_or<S, T>(
    mutex: &Mutex<S>,
    default: T,
    read: impl FnOnce(&S) -> T,
) -> T {
    std::panic::catch_unwind(AssertUnwindSafe(|| {
        mutex.lock().ok().map(|guard| read(&guard))
    }))
    .ok()
    .flatten()
    .unwrap_or(default)
}

/// Executes a fallible state mutation under `mutex`, enqueues any emitted progress update, drops
/// the mutex guard BEFORE draining the progress dispatcher, and wraps the entire call in
/// `catch_unwind`.
pub(crate) fn run_locked_with_progress<S, T>(
    mutex: &Mutex<S>,
    dispatcher: &ProgressDispatcher,
    callback_faults: &AtomicU64,
    op: impl FnOnce(&mut S) -> Result<(T, Option<QueuedProgress>), MediaSpillError>,
) -> Result<T, MediaSpillError> {
    catch_unwind_result(|| {
        let value = {
            let mut guard = mutex.lock().map_err(|_| MediaSpillError::Poisoned)?;
            let (value, update) = op(&mut guard)?;
            if let Some(u) = update {
                dispatcher.enqueue(u);
            }
            value
        };
        dispatcher.drain(callback_faults);
        Ok(value)
    })
}

/// Executes an idempotent cancel under `mutex`, enqueues any terminal progress update, drops the
/// mutex guard BEFORE draining the progress dispatcher, and returns `false` on poison or panic.
pub(crate) fn cancel_with_progress<S>(
    mutex: &Mutex<S>,
    dispatcher: &ProgressDispatcher,
    callback_faults: &AtomicU64,
    cancel_fn: impl FnOnce(&mut S) -> (bool, Option<QueuedProgress>),
) -> bool {
    std::panic::catch_unwind(AssertUnwindSafe(|| {
        let canceled = {
            let Ok(mut guard) = mutex.lock() else {
                return false;
            };
            let (canceled, update) = cancel_fn(&mut guard);
            if let Some(u) = update {
                dispatcher.enqueue(u);
            }
            canceled
        };
        dispatcher.drain(callback_faults);
        canceled
    }))
    .unwrap_or(false)
}
