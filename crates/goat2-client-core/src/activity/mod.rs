//! Thread activity projection, Priority Inbox, OPT-7 streaming coalescing, and memory-warning
//! eviction (`M1-E`).
//!
//! Disjoint lane ownership: `M1-E` owns `crates/goat2-client-core/src/activity/**` and
//! `crates/goat2-client-ffi/src/thread_session_ffi.rs`.

mod inbox;
mod rules;
mod session;
mod session_types;
mod types;

#[cfg(test)]
mod tests;

use crate::contracts::CoreContractError;
use thiserror::Error;

/// OPT-7 (#6391) foreground streaming delta coalescing interval in milliseconds.
pub const DEFAULT_STREAM_COALESCE_MS: u64 = 48;

/// OPT-7 (#6391) offscreen backpressure coalescing interval in milliseconds.
pub const OFFSCREEN_BACKPRESSURE_MS: u64 = 250;

/// Maximum number of activity items retained in memory by [`ActivityInboxStore`].
pub const MAX_ACTIVITY_ITEMS: usize = 4_096;

/// Maximum number of open thread sessions tracked by [`ThreadSessionCoalescer`].
pub const MAX_OPEN_THREAD_SESSIONS: usize = 128;

/// Typed error surface for `M1-E` thread activity projection operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ActivityError {
    #[error("thread session `{thread_id}` is not open")]
    SessionNotOpen { thread_id: String },
    #[error("invalid activity payload: {reason}")]
    InvalidPayload { reason: String },
    #[error(transparent)]
    Contract(#[from] CoreContractError),
}

pub use inbox::ActivityInboxStore;
pub use session::{
    MemoryEvictionReport, SessionCoalesceDecision, SessionDeltaMeta, SessionDeltaPacket,
    TaggedDeltaInput, TaggedEnqueueOutcome, TaggedSessionDeltaPacket, ThreadSessionCoalescer,
    ThreadSessionStats,
};
pub use types::{
    ActivityBucket, ActivityChange, ActivityChangeBatch, ActivityFilter, ActivityItem,
    ActivityItemInput, ActivityItemKey, ActivityItemKind, ActivitySummary, ActivityTab,
    ActivityTabBadges, NeedsYouReason, SnoozeRecord,
};
