//! Canonical Rust thread-control logic for Wave 20-R (R-20A + R-20B):
//! - **R-20A (`model_switch`, `model_switch_guard`)**: `optionDescriptors` sanitizer,
//!   cross-provider option mapper, `providerInstanceId` preservation (never downgrading to
//!   `"default"`), same-provider vs cross-provider switch classification, and deterministic
//!   pending-switch snap-back guard (`ModelSwitchGuard`).
//! - **R-20B (`resend_fold`, `resend_fold_types`)**: Canonical projector over `checkpoint.fold`
//!   (`heldInputs`, `openRequests`, `queuedInputs`, `steeredInputs`, `pendingSteers`,
//!   `startingInputIds`, `startHold`) and live log events producing structured snapshots of
//!   visible queued inputs, open unconfirmed resend holds, open runless requests, start holds,
//!   and host-parity switch-blocker state.
//! - **Wave 22-R R1 (`turn_state`, `turn_signals`, `provider_wait`, `compaction`)**: Stop and Force
//!   stop, steering, follow-up mode, the wait for a model, compaction and the starting label.
//! - **Wave 22-R R1 (`tool_visibility`, `tool_failure`)**: which activity rows the person's
//!   tool-call setting shows.
//!
//! Pure, deterministic, sync-only, zero `.unwrap()`/`.expect()` in production paths.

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

/// Maximum JSON payload accepted for model-switch option/descriptor helpers (512 KiB).
pub const MAX_MODEL_SWITCH_JSON_BYTES: usize = 512 * 1024;
/// Maximum JSON payload accepted for checkpoint fold / event batch projection (2 MiB).
pub const MAX_THREAD_CONTROL_FOLD_JSON_BYTES: usize = 2 * 1024 * 1024;
/// Maximum number of options or descriptors processed in a single model-switch plan.
pub const MAX_MODEL_SWITCH_ITEMS: usize = 128;
/// Maximum number of log events processed in one fold projection batch.
pub const MAX_FOLD_EVENTS_PER_BATCH: usize = 10_000;
/// Maximum number of tracked threads in a single `ModelSwitchGuard`.
pub const MAX_GUARDED_THREADS: usize = 2_048;

/// Canonical error surface for `thread_control` pure-logic operations.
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
pub use model_descriptors::{
    ModelCapabilitySummary, ModelEffortOption, format_context_window_tokens,
    summarize_model_capabilities_json,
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
