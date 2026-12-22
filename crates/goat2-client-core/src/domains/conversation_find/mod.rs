//! Conversation Find Engine, Cross-Thread & In-Thread History Search, NewTask Normalizer,
//! and Agent Awareness Projections (`MIG-14`).
//!
//! Pure, deterministic Rust core shared across iOS Swift and Android Kotlin through
//! `goat2-client-ffi::domains_parity_ffi::conversation_find` (`ConversationFindHandle`).
//! Zero production `.unwrap()`/`.expect()`, zero async runtime coupling, and closed-schema
//! wire validation against `goat2_contracts::ClientFrame`.

pub mod awareness;
pub mod background_work;
pub mod engine;
pub mod find_text;
pub mod new_task;
pub mod timestamp;
pub mod wire;
pub mod wire_parse;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_edge_cases;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Version tag stamped onto every compact JSON envelope crossing `ConversationFindHandle`.
pub const CONVERSATION_FIND_SCHEMA_VERSION: i32 = 1;

/// Compact versioned JSON envelope used across the UniFFI boundary (`schemaVersion: 1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionedEnvelope<T> {
    #[serde(alias = "schema_version")]
    pub schema_version: i32,
    pub payload: T,
}

impl<T> VersionedEnvelope<T> {
    pub fn v1(payload: T) -> Self {
        Self {
            schema_version: CONVERSATION_FIND_SCHEMA_VERSION,
            payload,
        }
    }

    pub fn validate_v1(self) -> Result<T, ConversationFindError> {
        if self.schema_version != CONVERSATION_FIND_SCHEMA_VERSION {
            return Err(ConversationFindError::UnsupportedSchemaVersion {
                version: self.schema_version,
            });
        }
        Ok(self.payload)
    }
}

/// Errors returned by `conversation_find` operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConversationFindError {
    #[error("unsupported schema version: {version} (expected {CONVERSATION_FIND_SCHEMA_VERSION})")]
    UnsupportedSchemaVersion { version: i32 },
    #[error("invalid input `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error("invalid wire json: {reason}")]
    InvalidJson { reason: String },
    #[error("host response missing expected payload: {reason}")]
    MissingResponsePayload { reason: String },
    /// The host answered with its own error envelope instead of a result.
    #[error("host rejected the request ({code}): {reason}")]
    HostRejected { code: String, reason: String },
}

impl ConversationFindError {
    /// Host error code, when the host sent one.
    pub fn host_code(&self) -> Option<&str> {
        match self {
            Self::HostRejected { code, .. } => Some(code),
            _ => None,
        }
    }

    /// Text for the failed-search row: the host's own words when it sent them.
    pub fn user_message(&self) -> String {
        match self {
            Self::HostRejected { reason, .. } | Self::MissingResponsePayload { reason } => {
                reason.clone()
            }
            _ => self.to_string(),
        }
    }
}

pub use awareness::{
    AgentChildKind, AgentOpenTarget, AgentOrigin, AgentPillSegment, AgentRowModel, AgentRowTone,
    AgentRunInput, AgentRunStatus, AgentSheetRow, AgentSnapshotInput, AgentStatus,
    AgentStopConfirmation, AgentStopTarget, AgentTurnRoster, derive_agent_turn_roster,
    format_agent_duration, format_subagent_display_title, resolve_agent_pill_segment,
    resolve_agent_row, resolve_agent_sheet_row, resolve_agent_stop_target,
};
pub use background_work::{
    AgentAwarenessRollup, BackgroundWorkItemInput, BackgroundWorkKind, BackgroundWorkPrWatchInput,
    BackgroundWorkRollup, BackgroundWorkRow, project_agent_awareness_rollup,
    project_background_work_rollup,
};
pub use engine::{
    ConversationFindEngine, FindInThreadApplyOutcome, FindInThreadState, FindInThreadTicket,
    HistorySearchApplyOutcome, HistorySearchState, HistorySearchStatus, HistorySearchTicket,
    InThreadFindSnapshot,
};
pub use find_text::{
    ConversationFindEntry, ConversationFindExcerpt, ConversationFindMatch, DEFAULT_EXCERPT_RADIUS,
    MatchSnippet, PLAIN_CACHE_MAX_BYTES, PLAIN_CACHE_MAX_ENTRIES, Utf16Span, clamp_utf16_safely,
    extract_snippet_with_highlights, find_conversation_matches, find_excerpt,
    find_utf16_highlight_spans, fold_thread_search_case, plain_find_text, step_find_index,
    strip_conversation_link_targets,
};
pub use new_task::{
    ModelCapabilitiesInput, ModelCatalogEntryInput, NewTaskDraftNormalizeInput,
    NewTaskDraftNormalized, NewTaskOptionDescriptor, NewTaskOptionValue, NewTaskPendingSubmission,
    NewTaskProjectModelContext, NewTaskProviderInput, NewTaskSendBlockCode, NewTaskSendGate,
    NewTaskSendGateInput, NewTaskUnavailableModelReason, NewTaskWorkspaceMode,
    NormalizedModelOption, NormalizedModelSelection, ProviderOptionSelection,
    build_normalized_model_options, normalize_new_task_draft, provider_display_label,
    resolve_new_task_selection, resolve_new_task_send_gate, strip_persistence_option,
};
pub use timestamp::{format_iso8601_utc_ms, parse_iso8601_timestamp_ms};
pub use wire::{
    DecodedRemoteThreadId, FindInThreadRequestInput, HISTORY_CONTEXT_MESSAGES, HISTORY_DEBOUNCE_MS,
    HISTORY_HITS_PER_THREAD, HISTORY_PAGE_SIZE, HISTORY_QUERY_MAX_UTF16, HISTORY_QUERY_MIN_UTF16,
    HistorySearchHit, HistorySearchHitSource, HistorySearchProjectedResult,
    HistorySearchProjectionFilter, HistorySearchRequestInput, HistorySearchScope,
    HistorySearchThreadStatus, ThreadFindMatchCoord, ThreadFindResult, UnavailableSearchHost,
    WireMachineRefInput, build_find_in_thread_frame, build_find_in_thread_params,
    build_history_search_frame, build_history_search_params, decode_remote_thread_id,
    encode_remote_thread_id, normalize_find_in_thread_query, normalize_history_query,
    parse_find_in_thread_response, parse_history_search_response, strip_host_scoped_prefix,
};
