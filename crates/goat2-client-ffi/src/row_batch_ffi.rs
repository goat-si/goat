//! Typed synchronous UniFFI boundary for the mobile feed reducer (`FeedReducerHandle`) and
//! incremental projector (`RowProjectorHandle`).
//!
//! Design invariants:
//! - **Zero async UniFFI exports**: every constructor, method and free function is synchronous.
//! - **Naming isolation**: all FFI value types carry the `Ffi` prefix so single-module Swift
//!   compilation never collides with `GoatThreadFeedNative` types (`FeedRow`, `TextLane`, etc.).
//! - **Pre-lock hard bounds**: ops, rows, bytes, remove-IDs, nested items and raw JSON size are
//!   checked *before* acquiring any mutex.
//! - **Global acyclic lock order**:
//!   `RowProjectorHandle.inner` (1) -> `FeedReducerHandle.inner` (2) -> `CardIndexes.inner` (3) ->
//!   `ClientCoreEngine.state` (4). No callback is ever invoked while holding a lock.
//! - **Panic & poison safety**: every `Mutex::lock` maps poison to `ClientCoreError::Poisoned` /
//!   `RowProjectorError::Poisoned`; no `unwrap()` or `expect()` on untrusted FFI inputs.

mod bounds;
mod convert;
mod handles;
mod json_decode;
#[cfg(test)]
mod tests;
mod types;

pub use handles::{FeedReducerHandle, RowProjectorHandle};
pub use types::{
    FfiApprovalDecision, FfiDrainOutcome, FfiEntryRow, FfiFeedAppliedBatch, FfiFeedApplyOutcome,
    FfiFeedEntry, FfiFeedRow, FfiFeedRowKind, FfiFeedViewCommands, FfiFollowTitle, FfiLiveBinding,
    FfiMediaItem, FfiMediaItemKind, FfiMessageAction, FfiOpCounts, FfiPlanItem, FfiPlanItemState,
    FfiProjectorOptions, FfiProjectorStats, FfiRowBatch, FfiRowBatchDiff, FfiRowBatchInput,
    FfiRowBatchRejection, FfiRowBody, FfiRowOp, FfiRowOpInput, FfiRowPosition, FfiStatusTone,
    FfiTextLane, FfiTextLaneDelta, FfiTextLaneName, FfiTextLaneUpdate, FfiWorkStatus,
    RowProjectorError,
};

use goat2_client_core::projection::{DrainLimits, is_http_url};

/// Hard FFI cap on operations per row batch.
pub const MAX_ROW_BATCH_OPS: usize = 65_536;
/// Hard FFI cap on total rows carried in one batch or structural entry list.
pub const MAX_ROW_BATCH_ROWS: usize = 65_536;
/// Hard FFI cap on payload bytes per batch, JSON frame, or structural entry list (32 MiB).
pub const MAX_ROW_BATCH_BYTES: usize = 32 * 1024 * 1024;
/// Hard FFI cap on row IDs in a single `remove` operation.
pub const MAX_REMOVE_IDS_PER_OP: usize = 65_536;
/// Hard FFI cap on nested items (`actions`, `items`, `decisions`/`labels`, `frameDomains`) per row.
pub const MAX_NESTED_ITEMS_PER_ROW: usize = 4_096;

const FFI_DRAIN_LIMITS: DrainLimits = DrainLimits {
    max_ops: MAX_ROW_BATCH_OPS,
    max_rows: MAX_ROW_BATCH_ROWS,
    max_bytes: MAX_ROW_BATCH_BYTES,
    max_remove_ids_per_op: MAX_REMOVE_IDS_PER_OP,
    max_nested_items_per_row: MAX_NESTED_ITEMS_PER_ROW,
};

/// Exported FFI bounds so Swift and Kotlin bridges can pre-check payloads identically.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct FfiRowBatchLimits {
    pub max_ops: u64,
    pub max_rows: u64,
    pub max_bytes: u64,
    pub max_remove_ids_per_op: u64,
    pub max_nested_items_per_row: u64,
}

/// Returns the hard FFI limits enforced by `FeedReducerHandle` and `RowProjectorHandle`.
#[uniffi::export]
pub fn row_batch_limits() -> FfiRowBatchLimits {
    FfiRowBatchLimits {
        max_ops: MAX_ROW_BATCH_OPS as u64,
        max_rows: MAX_ROW_BATCH_ROWS as u64,
        max_bytes: MAX_ROW_BATCH_BYTES as u64,
        max_remove_ids_per_op: MAX_REMOVE_IDS_PER_OP as u64,
        max_nested_items_per_row: MAX_NESTED_ITEMS_PER_ROW as u64,
    }
}

/// Validates an HTTP(S) URL using the Rust SSOT predicate (`goat2_client_core::projection::is_http_url`).
#[uniffi::export]
pub fn feed_is_http_url(url: String) -> bool {
    is_http_url(&url)
}
