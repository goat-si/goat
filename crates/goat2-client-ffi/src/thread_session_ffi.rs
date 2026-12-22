//! UniFFI megazord seam for `M1-E` (`ThreadSessionHandle`, Priority Inbox, OPT-7 coalescing &
//! memory pressure eviction).
//!
//! Disjoint lane ownership: `M1-E` owns `crates/goat2-client-ffi/src/thread_session_ffi.rs` and
//! `crates/goat2-client-ffi/src/thread_session_ffi/**`.
//! Registered via `pub mod` in `lib.rs` (UniFFI exports items directly without root glob re-exports).

mod backfill_types;
mod handle;
mod session_types;
mod types;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_backfill;

pub use goat2_client_core::activity::{
    ActivityError, DEFAULT_STREAM_COALESCE_MS, OFFSCREEN_BACKPRESSURE_MS,
};

pub use backfill_types::{
    FfiBackfillMachineRef, FfiHistoryBackfillApplyResult, FfiHistoryBackfillCommand, FfiReplayGap,
    FfiThreadBackfillState,
};
pub use handle::ThreadSessionHandle;
pub use session_types::{
    FfiActivityHandleStats, FfiClientSurface, FfiMemoryEvictionReport, FfiSessionCoalesceDecision,
    FfiSessionDeltaPacket, FfiThreadSessionStats,
};
pub use types::{
    ActivityWakeListener, FfiActivityBucket, FfiActivityChange, FfiActivityChangeBatch,
    FfiActivityError, FfiActivityFilter, FfiActivityItem, FfiActivityItemInput, FfiActivityItemKey,
    FfiActivityItemKind, FfiActivitySummary, FfiActivityTab, FfiActivityTabBadges,
    FfiActivityWakeSignal, FfiNeedsYouReason, FfiSnoozeRecord,
};

/// True when subscribe_thread should send "allowReplayGap": true. Only a resume from a cursor
/// offers it, a fresh open leaves it out.
#[uniffi::export]
pub fn should_offer_allow_replay_gap(has_after_cursor: bool) -> bool {
    goat2_client_core::feed_projection::replay_gap::should_offer_allow_replay_gap(has_after_cursor)
}
