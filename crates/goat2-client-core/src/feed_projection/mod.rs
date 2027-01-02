//! Canonical stateless feed, request, board, and history-pagination projector for GOAT 2 mobile.
//!
//! Pure JSON -> structured Rust projections shared identically by iOS Swift and Android Kotlin
//! via `goat2-client-ffi` (`mobile_wire_ffi.rs`), fixing Blind-Spot Audit #1 findings
//! `P0-06`, `P0-07`, `P0-09`, `P0-10`, `P0-11`, `P0-12`, `P1-06`, `P1-07`, `P1-08`, `P1-10`,
//! and `P1-11`.

pub mod approval_options;
pub mod board;
pub mod log_lines;
pub mod pagination;
pub mod replay_gap;
pub mod requests;
pub mod steer_attempts;
pub mod todo_list;
pub mod turn_items;
pub mod usage_limit;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_replay_gap;
#[cfg(test)]
mod tests_steer_attempts;
#[cfg(test)]
mod tests_track_c;
#[cfg(test)]
mod tests_typed_items;
#[cfg(test)]
mod tests_usage_limit;

use crate::indexes::js_trim;
use serde_json::{Map, Value};
use thiserror::Error;

/// Errors raised when decoding malformed wire JSON in stateless mobile projectors.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FeedProjectionError {
    #[error("invalid wire JSON: {0}")]
    InvalidJson(String),
    #[error("missing required field: {0}")]
    MissingField(&'static str),
}

pub(crate) fn parse_json_object(json: &str) -> Result<Map<String, Value>, FeedProjectionError> {
    match serde_json::from_str(json) {
        Ok(Value::Object(object)) => Ok(object),
        Ok(_) => Err(FeedProjectionError::InvalidJson(
            "expected JSON object".into(),
        )),
        Err(error) => Err(FeedProjectionError::InvalidJson(error.to_string())),
    }
}

pub(crate) fn json_string_array(obj: &Map<String, Value>, key: &str) -> Vec<String> {
    obj.get(key)
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn trimmed_str<'a>(obj: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    crate::text_util::non_empty_json_str(obj.get(key))
}

/// Returns `true` ONLY when `stream_kind` is the assistant markdown stream (`None` — wire default
/// for `assistant_text` — or `Some("assistant_text")`).
///
/// Strictly rejects `command_output`, `reasoning_text`, `reasoning_summary_text`, `plan_text`,
/// `file_change_output`, `widget_html`, `unknown`, and any unrecognized stream kind (`P0-08`).
pub fn is_assistant_markdown_stream(stream_kind: Option<&str>) -> bool {
    match stream_kind.map(js_trim) {
        None | Some("") | Some("assistant_text") => true,
        Some(_) => false,
    }
}

pub use crate::composer_subagent::secret_request::ProjectedRequestSecret;
pub use approval_options::{
    normalize_approval_decision, project_thread_approval_options, supports_accept_always,
};
pub use board::{
    ProjectedBoardChannel, ProjectedBoardEvent, ProjectedBoardMember, ProjectedBoardOutcome,
    ProjectedBoardPlan, ProjectedBoardPrincipal, ProjectedBoardReadResult, ProjectedBoardReceipt,
    ProjectedBoardUpdate, ProjectedBoardUpdateKind, project_board_read_result,
    project_board_update,
};
pub use log_lines::{
    ProjectedLogEvent, ProjectedLogLine, ProjectedWorkStall, classify_log_line,
    extract_inherited_input_role,
};
pub use pagination::{
    HISTORY_BACKFILL_MAX_LIMIT, HistoryPaginationState, PaginationNextAction,
    ProjectedEngineDriver, ProjectedFoldedTurn, ProjectedHistoryBackfill,
    ProjectedInheritedHistory, ProjectedNativeAgentSummary, ProjectedReplayGap,
    ProjectedThreadCaughtUp, advance_replay_gap, compute_history_pagination_state,
    merge_replay_gap, project_history_backfill, project_thread_caught_up,
};
pub use replay_gap::{
    DEFAULT_HISTORY_BACKFILL_LIMIT, HistoryBackfillApplyOutcome, HistoryBackfillCommand,
    MAX_TRACKED_BACKFILL_SESSIONS, ReplayBackfillError, ThreadBackfillState,
    ThreadReplayBackfillStore, build_history_backfill_wire_json, should_offer_allow_replay_gap,
};
pub use requests::{
    ProjectedApprovalOption, ProjectedDecisionOption, ProjectedHandoffNeed, ProjectedHandoffTarget,
    ProjectedInboxItem, ProjectedProviderRequestKind, ProjectedQuestion, ProjectedQuestionOption,
    ProjectedRequestHandoff, ProjectedRequestInteraction, ProjectedRequestKind,
    ProjectedRequestOpened, ProjectedRequestResolutionState, ProjectedRequestResolved,
    project_inbox_item, project_request_opened, project_request_resolved,
};
pub use steer_attempts::{ProjectedSteerCutAttempt, project_steer_cut_attempts};
pub use todo_list::{ProjectedTodoListSnapshot, project_latest_todo_list};
pub use turn_items::{
    InheritedInputRole, ProjectedAutoReviewDecision, ProjectedCommandAction,
    ProjectedFileChangeDetail, ProjectedFileSearchResult, ProjectedMessageRole, ProjectedPlanStep,
    ProjectedPlanStepStatus, ProjectedToolOutputMeta, ProjectedTurnItem, ProjectedWebSearchResult,
    is_human_input_source_kind, is_placeholder_reply,
};
pub use usage_limit::{
    ProjectedUsageLimitRecovery, USAGE_LIMIT_UNKNOWN_RESET_CONTEXT, project_usage_limit_recovery,
};
