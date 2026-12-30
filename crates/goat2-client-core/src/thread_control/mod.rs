//!   cross-provider option mapper, `providerInstanceId` preservation (never downgrading to
//!   and host-parity switch-blocker state.

mod compaction;
mod composer_config;
mod model_descriptors;
pub mod model_switch;
pub mod model_switch_guard;
pub mod provider_sources;
mod provider_wait;
pub mod resend_fold;
pub mod resend_fold_types;
mod tool_failure;
pub mod tool_visibility;
mod turn_signals;
pub mod turn_state;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_guard;
#[cfg(test)]
mod tests_guard_model;
#[cfg(test)]
mod tests_hold;
#[cfg(test)]
mod tests_options;
#[cfg(test)]
mod tests_turn;
#[cfg(test)]
mod tests_visibility;

use serde::de::DeserializeOwned;
use thiserror::Error;

pub const MAX_MODEL_SWITCH_JSON_BYTES: usize = 512 * 1024;
pub const MAX_THREAD_CONTROL_FOLD_JSON_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_MODEL_SWITCH_ITEMS: usize = 128;
pub const MAX_FOLD_EVENTS_PER_BATCH: usize = 10_000;
pub const MAX_GUARDED_THREADS: usize = 2_048;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ThreadControlError {
    #[error("payload exceeded maximum allowed byte size ({max_bytes} bytes)")]
    PayloadTooLarge { max_bytes: usize },
    #[error("invalid JSON in `{field}`: {reason}")]
    InvalidJson { field: String, reason: String },
    #[error("invalid input `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error(
        "missing real providerInstanceId: refusing to downgrade model switch to placeholder 'default'"
    )]
    MissingProviderInstanceId,
    #[error("item count limit exceeded for `{field}` (max {max_items})")]
    LimitExceeded { field: String, max_items: usize },
}

pub use compaction::{
    COMPACTION_SUGGESTION_MIN_TOKENS, CompactBeforeSendBlock, CompactBeforeSendDecision,
    CompactBeforeSendInput, CompactionPhase, CompactionState, IdleCompactionMode,
    RESUME_COMPACTION_FALLBACK_MS, compact_before_send, compaction_state, format_token_count,
    is_compact_command, resolve_idle_compaction, resume_compaction_dismissed,
};
pub use model_switch::{
    MappedModelOption, ModelSwitchKind, ModelSwitchPlan, SanitizedModelOption,
    model_selections_match, model_switch_plan, sanitize_model_options,
};
pub use model_switch_guard::{
    DEFAULT_ECHO_TIMEOUT_MS, DEFAULT_IN_FLIGHT_TIMEOUT_MS, EffectiveComposerConfig,
    MAX_REMEMBERED_SWITCH_TARGETS, ModelSwitchGuard, ModelSwitchGuardConfig,
    ModelSwitchReconcileAction, ModelSwitchReconcileResult, PendingModelSwitch, PendingSwitchPhase,
    SwitchConfirmOutcome, SwitchConfirmResult, SwitchFailOutcome, SwitchFailResult,
};
pub use provider_sources::{
    MAX_PROVIDER_SOURCES, ProviderModelSourceRecord, ProviderSourceModelRef,
    ProviderSourceSelection, filter_models_for_provider_source, model_matches_provider_source,
    normalize_provider_sources, provider_source_brand_driver, resolve_active_provider_source,
    source_for_model,
};
pub use provider_wait::{
    PROVIDER_WAIT_TIME_PLACEHOLDER, ProviderWaitDetailPart, ProviderWaitPresentation,
    ProviderWaitState, ProviderWaitTone, SILENCE_ACTIVITY_MARGIN_MS, present_provider_wait_json,
};
pub use resend_fold::{ThreadControlFoldProjector, project_thread_control_fold};
pub use resend_fold_types::{
    ProjectedOpenRequest, ProjectedQueuedInput, ProjectedResendItem, ProjectedStartHold,
    SESSION_REQUEST_ITEM_PREFIX, StartHoldReasonKind, SwitchBlockerKind, SwitchBlockerState,
    ThreadControlFoldSnapshot,
};
pub use tool_failure::output_text_indicates_failure;
pub use tool_visibility::{
    ToolCallVisibility, ToolVisibilityDecision, ToolVisibilityItem, ToolVisibilityReason,
    tool_visibilities_json, tool_visibility, tool_visibility_json,
};
pub use turn_state::{
    FollowUpBehavior, FollowUpDecision, FollowUpMode, FollowUpModeInput, LocalStopRequest,
    LocalTurnInput, RunStopInput, RunStopPhase, RunStopSignal, RunStopState, STOP_UNRESPONSIVE_MS,
    SteerBlockReason, SteerInput, TurnControlState, force_stop_supported, provider_starting_label,
    resolve_follow_up_mode, resolve_run_stop, steer_block_reason,
};

pub(crate) fn trim_non_empty(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

pub(crate) fn check_json_size(raw: &str, max_bytes: usize) -> Result<(), ThreadControlError> {
    if raw.len() > max_bytes {
        return Err(ThreadControlError::PayloadTooLarge { max_bytes });
    }
    Ok(())
}

pub(crate) fn parse_json<T: DeserializeOwned>(
    raw: &str,
    field: &str,
    max_bytes: usize,
) -> Result<T, ThreadControlError> {
    check_json_size(raw, max_bytes)?;
    serde_json::from_str(raw).map_err(|err| ThreadControlError::InvalidJson {
        field: field.to_owned(),
        reason: err.to_string(),
    })
}
