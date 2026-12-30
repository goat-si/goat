//! Data types for [`super::ThreadSessionCoalescer`].

use serde::{Deserialize, Serialize};

/// Maximum buffered delta bytes per session before forcing an immediate flush.
pub const MAX_SESSION_BUFFER_BYTES: usize = 64 * 1024;

/// Metadata atomically bound to buffered deltas inside [`super::ThreadSessionCoalescer`] so text
/// and its item/stream-kind/epoch identity can never diverge across split locks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionDeltaMeta {
    pub item_id: String,
    pub first_offset_utf16: u64,
    pub next_expected_offset_utf16: u64,
    pub stream_kind: Option<String>,
    pub stream_epoch: u64,
    pub is_final: bool,
}

/// Coalesced delta packet returned together with its atomic [`SessionDeltaMeta`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaggedSessionDeltaPacket {
    pub packet: SessionDeltaPacket,
    pub meta: SessionDeltaMeta,
}

/// Input for [`super::ThreadSessionCoalescer::enqueue_tagged_delta`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaggedDeltaInput {
    pub environment_id: String,
    pub thread_id: String,
    pub item_id: String,
    pub offset_utf16: u64,
    pub text: String,
    pub stream_kind: Option<String>,
    pub stream_epoch: u64,
    pub is_final: bool,
    pub replace: bool,
}

/// Outcome of one atomic [`super::ThreadSessionCoalescer::enqueue_tagged_delta`] call.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TaggedEnqueueOutcome {
    /// Previous item's buffered deltas flushed atomically when `item_id` changed.
    pub switched_out: Option<TaggedSessionDeltaPacket>,
    /// Current item's buffered deltas flushed immediately (e.g., byte cap, window elapsed, or `is_final`).
    pub flushed: Option<TaggedSessionDeltaPacket>,
    /// True when the incoming chunk was rejected because `stream_epoch` was already fenced out.
    pub rejected_stale_epoch: bool,
}

/// Coalesced batch of deltas ready to forward to a thread session UI surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDeltaPacket {
    pub environment_id: String,
    pub thread_id: String,
    pub deltas: Vec<String>,
    pub total_bytes: u64,
    pub coalesce_window_ms: u64,
}

/// Decision returned when pushing a streaming delta into [`super::ThreadSessionCoalescer`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCoalesceDecision {
    pub flushed: Option<SessionDeltaPacket>,
    pub next_flush_at_ms: Option<u64>,
    pub effective_window_ms: u64,
}

/// Report returned when evicting offscreen thread sessions under OS memory pressure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryEvictionReport {
    pub evicted_thread_ids: Vec<String>,
    pub retained_session_count: u32,
    pub freed_buffered_bytes: u64,
}

/// Telemetry counters for [`super::ThreadSessionCoalescer`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadSessionStats {
    pub open_sessions: u32,
    pub deltas_in: u64,
    pub packets_flushed: u64,
    pub memory_evictions: u64,
}
