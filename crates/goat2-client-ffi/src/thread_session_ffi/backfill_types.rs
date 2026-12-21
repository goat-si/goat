//! Flat UniFFI DTOs for latest-first `replayGap` & `historyBackfill` (`#6886`) on
//! [`crate::thread_session_ffi::ThreadSessionHandle`].

use goat2_client_core::feed_projection::{
    HistoryBackfillApplyOutcome, HistoryBackfillCommand, ProjectedReplayGap, ReplayBackfillError,
    ThreadBackfillState,
};
use goat2_client_core::routing::WireMachineRef;

use super::types::FfiActivityError;

/// Remote machine routing target for `ClientFrame::HistoryBackfill`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBackfillMachineRef {
    pub node_id: String,
    pub name: String,
}

impl From<WireMachineRef> for FfiBackfillMachineRef {
    fn from(v: WireMachineRef) -> Self {
        Self {
            node_id: v.node_id,
            name: v.name,
        }
    }
}

impl From<FfiBackfillMachineRef> for WireMachineRef {
    fn from(v: FfiBackfillMachineRef) -> Self {
        Self {
            node_id: v.node_id,
            name: v.name,
        }
    }
}

/// Decoded `ReplayGap` omitted sequence boundary `[from_seq..=to_seq]` (`#6886`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiReplayGap {
    pub from_seq: u64,
    pub to_seq: u64,
    pub omitted_count: u64,
    pub cursor_epoch: String,
    pub cursor_seq: u64,
}

impl From<ProjectedReplayGap> for FfiReplayGap {
    fn from(v: ProjectedReplayGap) -> Self {
        Self {
            from_seq: v.from_seq,
            to_seq: v.to_seq,
            omitted_count: v.omitted_count,
            cursor_epoch: v.cursor_epoch,
            cursor_seq: v.cursor_seq,
        }
    }
}

/// Snapshot of one thread's latest-first `replayGap` & backfill state.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadBackfillState {
    pub environment_id: String,
    pub thread_id: String,
    pub cursor_epoch: String,
    pub cursor_seq: u64,
    pub replay_gap: Option<FfiReplayGap>,
    pub in_flight_req_id: Option<String>,
    pub last_error: Option<String>,
    pub has_older: bool,
}

impl From<ThreadBackfillState> for FfiThreadBackfillState {
    fn from(v: ThreadBackfillState) -> Self {
        Self {
            environment_id: v.environment_id,
            thread_id: v.thread_id,
            cursor_epoch: v.cursor_epoch,
            cursor_seq: v.cursor_seq,
            replay_gap: v.replay_gap.map(Into::into),
            in_flight_req_id: v.in_flight_req_id,
            last_error: v.last_error,
            has_older: v.has_older,
        }
    }
}

/// Outbound `ClientFrame::HistoryBackfill` command built by `ThreadSessionHandle`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiHistoryBackfillCommand {
    pub req_id: String,
    pub thread_id: String,
    pub machine: Option<FfiBackfillMachineRef>,
    pub from_seq: u64,
    pub before_seq: u64,
    pub limit: u32,
    pub max_bytes: Option<u32>,
    pub wire_json: String,
}

impl From<HistoryBackfillCommand> for FfiHistoryBackfillCommand {
    fn from(v: HistoryBackfillCommand) -> Self {
        Self {
            req_id: v.req_id,
            thread_id: v.thread_id,
            machine: v.machine.map(Into::into),
            from_seq: v.from_seq,
            before_seq: v.before_seq,
            limit: v.limit,
            max_bytes: v.max_bytes,
            wire_json: v.wire_json,
        }
    }
}

/// Result of applying an inbound `HostFrame::HistoryBackfill` JSON frame.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiHistoryBackfillApplyResult {
    pub applied: bool,
    pub thread_id: String,
    pub req_id: String,
    pub line_count: u32,
    pub has_more: bool,
    pub next_before_seq: Option<u64>,
    pub replay_gap: Option<FfiReplayGap>,
    pub has_older: bool,
}

impl From<HistoryBackfillApplyOutcome> for FfiHistoryBackfillApplyResult {
    fn from(v: HistoryBackfillApplyOutcome) -> Self {
        Self {
            applied: v.applied,
            thread_id: v.thread_id,
            req_id: v.req_id,
            line_count: v.line_count,
            has_more: v.has_more,
            next_before_seq: v.next_before_seq,
            replay_gap: v.replay_gap.map(Into::into),
            has_older: v.has_older,
        }
    }
}

impl From<ReplayBackfillError> for FfiActivityError {
    fn from(err: ReplayBackfillError) -> Self {
        match err {
            ReplayBackfillError::InvalidInput { field, reason } => Self::InvalidInput {
                field: field.to_owned(),
                reason,
            },
            ReplayBackfillError::NoActiveGap { thread_id } => Self::NotFound {
                entity: "replay_gap".into(),
                id: thread_id,
            },
            ReplayBackfillError::BackfillInFlight { thread_id, req_id } => Self::Conflict {
                reason: format!(
                    "history backfill `{req_id}` is already in flight for thread `{thread_id}`"
                ),
            },
            ReplayBackfillError::Projection(e) => Self::InvalidPayload {
                reason: e.to_string(),
            },
        }
    }
}
