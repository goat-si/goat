//! Lock-free atomic telemetry counters measuring FFI boundary crossings & zero-ping-pong efficiency.

use std::sync::atomic::{AtomicU64, Ordering};

use super::types::FfiBoundaryMetrics;

/// Lock-free `AtomicU64` counters updated directly inside the Rust megazord pipeline without
/// participating in any mutex hierarchy.
#[derive(Debug, Default)]
pub(crate) struct AtomicBoundaryMetrics {
    pub(crate) rust_internal_events_total: AtomicU64,
    pub(crate) ffi_calls_total: AtomicU64,
    pub(crate) ffi_bytes_out_total: AtomicU64,
    pub(crate) wake_signals_total: AtomicU64,
    pub(crate) coalesced_batches_total: AtomicU64,
    pub(crate) offscreen_suppressed_events_total: AtomicU64,
}

impl AtomicBoundaryMetrics {
    pub(crate) fn inc_rust_internal_event(&self) {
        self.rust_internal_events_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn inc_ffi_call(&self) {
        self.ffi_calls_total.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn add_ffi_bytes_out(&self, bytes: u64) {
        if bytes > 0 {
            self.ffi_bytes_out_total.fetch_add(bytes, Ordering::Relaxed);
        }
    }

    pub(crate) fn inc_wake_signal(&self) {
        self.wake_signals_total.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn inc_coalesced_batch(&self) {
        self.coalesced_batches_total.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn inc_offscreen_suppressed(&self) {
        self.offscreen_suppressed_events_total
            .fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn snapshot(&self) -> FfiBoundaryMetrics {
        FfiBoundaryMetrics {
            rust_internal_events_total: self.rust_internal_events_total.load(Ordering::Relaxed),
            ffi_calls_total: self.ffi_calls_total.load(Ordering::Relaxed),
            ffi_bytes_out_total: self.ffi_bytes_out_total.load(Ordering::Relaxed),
            wake_signals_total: self.wake_signals_total.load(Ordering::Relaxed),
            coalesced_batches_total: self.coalesced_batches_total.load(Ordering::Relaxed),
            offscreen_suppressed_events_total: self
                .offscreen_suppressed_events_total
                .load(Ordering::Relaxed),
        }
    }

    pub(crate) fn reset(&self) {
        self.rust_internal_events_total.store(0, Ordering::Relaxed);
        self.ffi_calls_total.store(0, Ordering::Relaxed);
        self.ffi_bytes_out_total.store(0, Ordering::Relaxed);
        self.wake_signals_total.store(0, Ordering::Relaxed);
        self.coalesced_batches_total.store(0, Ordering::Relaxed);
        self.offscreen_suppressed_events_total
            .store(0, Ordering::Relaxed);
    }
}
