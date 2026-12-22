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
#[cfg(test)]
mod tests_steer_and_wakes;

use goat2_client_core::feed_projection::{ProjectedSteerCutAttempt, project_steer_cut_attempts};
use goat2_client_core::internal_delivery::{
    ChildWakeOutcome, child_wake_report, parse_child_completion_wake_header,
};

use crate::mobile_wire_ffi::FfiMobileWireError;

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

/// One attempt that a steer cut off: a collapsed "Superseded attempt" row with the note "Cut off by
/// a steer". Word both in the app.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSteerCutAttempt {
    /// Stable row key: "attempt:<runId>".
    pub attempt_id: String,
    pub run_id: String,
    /// The message that cut the attempt off.
    pub steer_input_id: String,
    /// The run that took over, once it started.
    pub superseded_by_run_id: Option<String>,
    /// Draw the row in front of this item.
    pub anchor_item_id: String,
    /// Items to hide while the row is collapsed, in log order.
    pub hidden_item_ids: Vec<String>,
    pub created_at: Option<String>,
    pub cut_at: Option<String>,
}

impl From<ProjectedSteerCutAttempt> for FfiSteerCutAttempt {
    fn from(v: ProjectedSteerCutAttempt) -> Self {
        Self {
            attempt_id: v.attempt_id,
            run_id: v.run_id,
            steer_input_id: v.steer_input_id,
            superseded_by_run_id: v.superseded_by_run_id,
            anchor_item_id: v.anchor_item_id,
            hidden_item_ids: v.hidden_item_ids,
            created_at: v.created_at,
            cut_at: v.cut_at,
        }
    }
}

/// Lists the attempts a steer cut off, oldest first, from a JSON array of the thread's own log
/// lines in any order. Pass all loaded lines, so a run and the message that stopped it are together.
#[uniffi::export]
pub fn project_thread_steer_cut_attempts(
    lines_json: String,
) -> Result<Vec<FfiSteerCutAttempt>, FfiMobileWireError> {
    let lines: Vec<serde_json::Value> =
        serde_json::from_str(&lines_json).map_err(|e| FfiMobileWireError::InvalidJson {
            reason: e.to_string(),
        })?;
    let lines: Vec<_> = lines
        .iter()
        .filter_map(serde_json::Value::as_object)
        .collect();
    Ok(project_steer_cut_attempts(&lines)
        .into_iter()
        .map(Into::into)
        .collect())
}

/// How a delegated task ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiChildWakeOutcome {
    Completed,
    Failed,
    /// Interrupted, stopped by a restart, never started, or ended in an unknown way.
    Stopped,
}

/// A message that tells a thread how one of its child threads ended.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiChildWake {
    pub child_thread_id: String,
    /// Empty when the child has no title.
    pub title: String,
    /// The host's status word, such as completed, failed or interrupted_by_restart.
    pub status: String,
    pub outcome: FfiChildWakeOutcome,
    /// The child never started, because its workspace could not be prepared.
    pub workspace_preparation_failed: bool,
    /// The child's own report, without the header line. Empty when it sent none.
    pub report: String,
}

/// Reads a child wake, or returns None for any other text. Use it only for a message that
/// classify_internal_delivery reports as an internal delivery: a person can type the same text.
#[uniffi::export]
pub fn parse_child_wake(text: String) -> Option<FfiChildWake> {
    let text = text.trim();
    let header = parse_child_completion_wake_header(text)?;
    let outcome = match header.outcome() {
        ChildWakeOutcome::Completed => FfiChildWakeOutcome::Completed,
        ChildWakeOutcome::Failed => FfiChildWakeOutcome::Failed,
        ChildWakeOutcome::Stopped => FfiChildWakeOutcome::Stopped,
    };
    Some(FfiChildWake {
        child_thread_id: header.child_thread_id,
        title: header.title,
        status: header.status,
        outcome,
        workspace_preparation_failed: header.workspace_preparation_failed,
        report: child_wake_report(text).to_owned(),
    })
}
