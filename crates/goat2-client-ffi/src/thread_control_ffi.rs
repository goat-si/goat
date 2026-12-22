//! Sync-only, panic-contained UniFFI exports for Wave 20-R (R-20A + R-20B):
//! - **R-20A**: `model_switch_plan`, `sanitize_model_options`, and `ModelSwitchGuardHandle`
//!   (`begin_switch`, `confirm_switch`, `fail_switch`, `reconcile_snapshot`).
//! - **R-20B**: `project_thread_control_fold`, and `ThreadControlFoldProjectorHandle`
//!   (`apply_checkpoint_fold_json`, `apply_card_overlay_json`, `apply_event_json`,
//!   `apply_events_json`, `snapshot`, `reset`).
//!
//! 100% additive, sync-only, panic-contained, zero `.unwrap()`/`.expect()` in production paths.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use goat2_client_core::thread_control::{
    self as core_tc, EffectiveComposerConfig, MappedModelOption, ModelSwitchGuard,
    ModelSwitchGuardConfig, ModelSwitchKind, ModelSwitchPlan, ModelSwitchReconcileAction,
    ModelSwitchReconcileResult, PendingModelSwitch, PendingSwitchPhase, ProjectedOpenRequest,
    ProjectedQueuedInput, ProjectedResendItem, ProjectedStartHold, SanitizedModelOption,
    StartHoldReasonKind, SwitchBlockerKind, SwitchBlockerState, SwitchConfirmOutcome,
    SwitchConfirmResult, SwitchFailOutcome, SwitchFailResult, ThreadControlError,
    ThreadControlFoldProjector, ThreadControlFoldSnapshot,
};

/// Typed UniFFI error surface for thread-control model switch and fold projector APIs.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiThreadControlError {
    #[error("thread control lock was poisoned")]
    Poisoned,
    #[error("payload exceeded maximum allowed byte size ({max_bytes} bytes)")]
    PayloadTooLarge { max_bytes: u64 },
    #[error("invalid JSON in `{field}`: {reason}")]
    InvalidJson { field: String, reason: String },
    #[error("invalid input `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error("missing real providerInstanceId: refusing to downgrade to 'default'")]
    MissingProviderInstanceId,
    #[error("item count limit exceeded for `{field}` (max {max_items})")]
    LimitExceeded { field: String, max_items: u64 },
    #[error("internal thread control error")]
    InternalError,
}

impl From<ThreadControlError> for FfiThreadControlError {
    fn from(err: ThreadControlError) -> Self {
        match err {
            ThreadControlError::PayloadTooLarge { max_bytes } => Self::PayloadTooLarge {
                max_bytes: u64::try_from(max_bytes).unwrap_or(u64::MAX),
            },
            ThreadControlError::InvalidJson { field, reason } => {
                Self::InvalidJson { field, reason }
            }
            ThreadControlError::InvalidInput { field, reason } => {
                Self::InvalidInput { field, reason }
            }
            ThreadControlError::MissingProviderInstanceId => Self::MissingProviderInstanceId,
            ThreadControlError::LimitExceeded { field, max_items } => Self::LimitExceeded {
                field,
                max_items: u64::try_from(max_items).unwrap_or(u64::MAX),
            },
        }
    }
}

fn run_contained<T>(
    f: impl FnOnce() -> Result<T, FfiThreadControlError>,
) -> Result<T, FfiThreadControlError> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(result) => result,
        Err(_) => Err(FfiThreadControlError::InternalError),
    }
}

// ---------------------------------------------------------------------------
// R-20A: ModelSwitch optionDescriptors sanitizer & snap-back guard DTOs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiModelSwitchKind {
    Initial,
    SameProvider,
    CrossProvider,
}

impl From<ModelSwitchKind> for FfiModelSwitchKind {
    fn from(v: ModelSwitchKind) -> Self {
        match v {
            ModelSwitchKind::Initial => Self::Initial,
            ModelSwitchKind::SameProvider => Self::SameProvider,
            ModelSwitchKind::CrossProvider => Self::CrossProvider,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSanitizedModelOption {
    pub id: String,
    pub value_string: Option<String>,
    pub value_bool: Option<bool>,
    pub is_bool: bool,
}

impl From<SanitizedModelOption> for FfiSanitizedModelOption {
    fn from(v: SanitizedModelOption) -> Self {
        Self {
            id: v.id,
            value_string: v.value_string,
            value_bool: v.value_bool,
            is_bool: v.is_bool,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMappedModelOption {
    pub from_id: String,
    pub to_id: String,
    pub from_value_json: String,
    pub to_value_json: String,
}

impl From<MappedModelOption> for FfiMappedModelOption {
    fn from(v: MappedModelOption) -> Self {
        Self {
            from_id: v.from_id,
            to_id: v.to_id,
            from_value_json: v.from_value_json,
            to_value_json: v.to_value_json,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiModelSwitchPlan {
    pub target_model_id: String,
    pub resolved_provider_instance_id: String,
    pub prior_provider_instance_id: Option<String>,
    pub preserved_prior_provider_instance_id: bool,
    pub switch_kind: FfiModelSwitchKind,
    pub command_type: String,
    pub requires_handoff: bool,
    pub model_selection_json: String,
    pub sanitized_options: Vec<FfiSanitizedModelOption>,
    pub mapped_options: Vec<FfiMappedModelOption>,
    pub stripped_option_ids: Vec<String>,
}

impl From<ModelSwitchPlan> for FfiModelSwitchPlan {
    fn from(v: ModelSwitchPlan) -> Self {
        Self {
            target_model_id: v.target_model_id,
            resolved_provider_instance_id: v.resolved_provider_instance_id,
            prior_provider_instance_id: v.prior_provider_instance_id,
            preserved_prior_provider_instance_id: v.preserved_prior_provider_instance_id,
            switch_kind: v.switch_kind.into(),
            command_type: v.command_type,
            requires_handoff: v.requires_handoff,
            model_selection_json: v.model_selection_json,
            sanitized_options: v.sanitized_options.into_iter().map(Into::into).collect(),
            mapped_options: v.mapped_options.into_iter().map(Into::into).collect(),
            stripped_option_ids: v.stripped_option_ids,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPendingSwitchPhase {
    InFlight,
    AwaitingEcho,
}

impl From<PendingSwitchPhase> for FfiPendingSwitchPhase {
    fn from(v: PendingSwitchPhase) -> Self {
        match v {
            PendingSwitchPhase::InFlight => Self::InFlight,
            PendingSwitchPhase::AwaitingEcho => Self::AwaitingEcho,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPendingModelSwitch {
    pub thread_key: String,
    pub generation: u64,
    pub request_id: String,
    pub phase: FfiPendingSwitchPhase,
    pub switch_kind: FfiModelSwitchKind,
    pub target_selection_json: String,
    pub target_runtime_mode: Option<String>,
    pub target_interaction_mode: Option<String>,
    pub baseline_selection_json: Option<String>,
    pub started_at_ms: i64,
    pub confirmed_at_ms: Option<i64>,
    pub min_confirm_seq: Option<u64>,
}

impl From<PendingModelSwitch> for FfiPendingModelSwitch {
    fn from(v: PendingModelSwitch) -> Self {
        Self {
            thread_key: v.thread_key,
            generation: v.generation,
            request_id: v.request_id,
            phase: v.phase.into(),
            switch_kind: v.switch_kind.into(),
            target_selection_json: v.target_selection_json,
            target_runtime_mode: v.target_runtime_mode,
            target_interaction_mode: v.target_interaction_mode,
            baseline_selection_json: v.baseline_selection_json,
            started_at_ms: v.started_at_ms,
            confirmed_at_ms: v.confirmed_at_ms,
            min_confirm_seq: v.min_confirm_seq,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSwitchConfirmOutcome {
    AwaitingHostEcho,
    AlreadyEchoed,
    StaleRequestIgnored,
}

impl From<SwitchConfirmOutcome> for FfiSwitchConfirmOutcome {
    fn from(v: SwitchConfirmOutcome) -> Self {
        match v {
            SwitchConfirmOutcome::AwaitingHostEcho => Self::AwaitingHostEcho,
            SwitchConfirmOutcome::AlreadyEchoed => Self::AlreadyEchoed,
            SwitchConfirmOutcome::StaleRequestIgnored => Self::StaleRequestIgnored,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSwitchConfirmResult {
    pub outcome: FfiSwitchConfirmOutcome,
    pub effective_selection_json: Option<String>,
    pub pending: Option<FfiPendingModelSwitch>,
}

impl From<SwitchConfirmResult> for FfiSwitchConfirmResult {
    fn from(v: SwitchConfirmResult) -> Self {
        Self {
            outcome: v.outcome.into(),
            effective_selection_json: v.effective_selection_json,
            pending: v.pending.map(Into::into),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSwitchFailOutcome {
    RolledBack,
    StaleRequestIgnored,
}

impl From<SwitchFailOutcome> for FfiSwitchFailOutcome {
    fn from(v: SwitchFailOutcome) -> Self {
        match v {
            SwitchFailOutcome::RolledBack => Self::RolledBack,
            SwitchFailOutcome::StaleRequestIgnored => Self::StaleRequestIgnored,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSwitchFailResult {
    pub outcome: FfiSwitchFailOutcome,
    pub effective_selection_json: Option<String>,
    pub error_message: Option<String>,
    pub pending: Option<FfiPendingModelSwitch>,
}

impl From<SwitchFailResult> for FfiSwitchFailResult {
    fn from(v: SwitchFailResult) -> Self {
        Self {
            outcome: v.outcome.into(),
            effective_selection_json: v.effective_selection_json,
            error_message: v.error_message,
            pending: v.pending.map(Into::into),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiModelSwitchReconcileAction {
    AdoptSnapshot,
    ConfirmedBySnapshot,
    HoldPendingStaleBaseline,
    HoldPendingStaleSeq,
    HoldPendingInFlight,
    SupersededByExternalSnapshot,
    ExpiredAdoptSnapshot,
    HoldPendingSupersededTarget,
}

impl From<ModelSwitchReconcileAction> for FfiModelSwitchReconcileAction {
    fn from(v: ModelSwitchReconcileAction) -> Self {
        match v {
            ModelSwitchReconcileAction::AdoptSnapshot => Self::AdoptSnapshot,
            ModelSwitchReconcileAction::ConfirmedBySnapshot => Self::ConfirmedBySnapshot,
            ModelSwitchReconcileAction::HoldPendingStaleBaseline => Self::HoldPendingStaleBaseline,
            ModelSwitchReconcileAction::HoldPendingStaleSeq => Self::HoldPendingStaleSeq,
            ModelSwitchReconcileAction::HoldPendingInFlight => Self::HoldPendingInFlight,
            ModelSwitchReconcileAction::SupersededByExternalSnapshot => {
                Self::SupersededByExternalSnapshot
            }
            ModelSwitchReconcileAction::ExpiredAdoptSnapshot => Self::ExpiredAdoptSnapshot,
            ModelSwitchReconcileAction::HoldPendingSupersededTarget => {
                Self::HoldPendingSupersededTarget
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiModelSwitchReconcileResult {
    pub action: FfiModelSwitchReconcileAction,
    pub effective_selection_json: String,
    pub effective_runtime_mode: Option<String>,
    pub effective_interaction_mode: Option<String>,
    pub snapped_back_prevented: bool,
    pub pending: Option<FfiPendingModelSwitch>,
}

impl From<ModelSwitchReconcileResult> for FfiModelSwitchReconcileResult {
    fn from(v: ModelSwitchReconcileResult) -> Self {
        Self {
            action: v.action.into(),
            effective_selection_json: v.effective_selection_json,
            effective_runtime_mode: v.effective_runtime_mode,
            effective_interaction_mode: v.effective_interaction_mode,
            snapped_back_prevented: v.snapped_back_prevented,
            pending: v.pending.map(Into::into),
        }
    }
}

/// Model selection and modes the composer should show for a thread.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiEffectiveComposerConfig {
    pub selection_json: String,
    pub runtime_mode: Option<String>,
    pub interaction_mode: Option<String>,
}

impl From<EffectiveComposerConfig> for FfiEffectiveComposerConfig {
    fn from(v: EffectiveComposerConfig) -> Self {
        Self {
            selection_json: v.selection_json,
            runtime_mode: v.runtime_mode,
            interaction_mode: v.interaction_mode,
        }
    }
}

/// Plans a canonical model switch, preserving real `providerInstanceId` (never downgrading to
/// `"default"`), sanitizing/mapping options against `optionDescriptors`, and classifying
/// same-provider vs cross-provider switches. option_descriptors_json is the descriptor array or the
/// whole catalog model object (which adds supportsReasoning).
#[uniffi::export]
pub fn model_switch_plan(
    target_model_id: String,
    target_provider_instance_id: Option<String>,
    prior_provider_instance_id: Option<String>,
    requested_options_json: Option<String>,
    option_descriptors_json: Option<String>,
) -> Result<FfiModelSwitchPlan, FfiThreadControlError> {
    run_contained(|| {
        core_tc::model_switch_plan(
            &target_model_id,
            target_provider_instance_id.as_deref(),
            prior_provider_instance_id.as_deref(),
            requested_options_json.as_deref(),
            option_descriptors_json.as_deref(),
        )
        .map(Into::into)
        .map_err(Into::into)
    })
}

/// Sanitizes and maps model options against `optionDescriptors`, returning the canonical wire
/// `ModelSelection` JSON string.
#[uniffi::export]
pub fn sanitize_model_options(
    target_model_id: String,
    target_provider_instance_id: Option<String>,
    prior_provider_instance_id: Option<String>,
    requested_options_json: Option<String>,
    option_descriptors_json: Option<String>,
) -> Result<String, FfiThreadControlError> {
    run_contained(|| {
        core_tc::sanitize_model_options(
            &target_model_id,
            target_provider_instance_id.as_deref(),
            prior_provider_instance_id.as_deref(),
            requested_options_json.as_deref(),
            option_descriptors_json.as_deref(),
        )
        .map_err(Into::into)
    })
}

/// Thread-safe UniFFI handle for the deterministic pending-switch snap-back guard. Selection JSON
/// may be a ModelSelection with runtimeMode and interactionMode beside it, or ThreadCard.engine.
#[derive(Debug, uniffi::Object)]
pub struct ModelSwitchGuardHandle {
    inner: Mutex<ModelSwitchGuard>,
}

#[uniffi::export]
impl ModelSwitchGuardHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        catch_unwind(AssertUnwindSafe(|| {
            Arc::new(Self {
                inner: Mutex::new(ModelSwitchGuard::default()),
            })
        }))
        .unwrap_or_else(|_| {
            Arc::new(Self {
                inner: Mutex::new(ModelSwitchGuard::default()),
            })
        })
    }

    #[uniffi::constructor]
    pub fn with_timeouts(in_flight_timeout_ms: i64, echo_timeout_ms: i64) -> Arc<Self> {
        catch_unwind(AssertUnwindSafe(|| {
            Arc::new(Self {
                inner: Mutex::new(ModelSwitchGuard::new(ModelSwitchGuardConfig {
                    in_flight_timeout_ms,
                    echo_timeout_ms,
                })),
            })
        }))
        .unwrap_or_else(|_| {
            Arc::new(Self {
                inner: Mutex::new(ModelSwitchGuard::default()),
            })
        })
    }

    pub fn begin_switch(
        &self,
        thread_key: String,
        request_id: String,
        target_selection_json: String,
        baseline_selection_json: Option<String>,
        baseline_seq: Option<u64>,
        now_ms: i64,
    ) -> Result<FfiPendingModelSwitch, FfiThreadControlError> {
        run_contained(|| {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| FfiThreadControlError::Poisoned)?;
            guard
                .begin_switch(
                    &thread_key,
                    &request_id,
                    &target_selection_json,
                    baseline_selection_json.as_deref(),
                    baseline_seq,
                    now_ms,
                )
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn confirm_switch(
        &self,
        thread_key: String,
        request_id: String,
        confirmed_seq: Option<u64>,
        now_ms: i64,
    ) -> Result<FfiSwitchConfirmResult, FfiThreadControlError> {
        run_contained(|| {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| FfiThreadControlError::Poisoned)?;
            guard
                .confirm_switch(&thread_key, &request_id, confirmed_seq, now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn fail_switch(
        &self,
        thread_key: String,
        request_id: String,
        error_message: Option<String>,
    ) -> Result<FfiSwitchFailResult, FfiThreadControlError> {
        run_contained(|| {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| FfiThreadControlError::Poisoned)?;
            guard
                .fail_switch(&thread_key, &request_id, error_message.as_deref())
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn reconcile_snapshot(
        &self,
        thread_key: String,
        snapshot_selection_json: String,
        snapshot_seq: Option<u64>,
        now_ms: i64,
    ) -> Result<FfiModelSwitchReconcileResult, FfiThreadControlError> {
        run_contained(|| {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| FfiThreadControlError::Poisoned)?;
            guard
                .reconcile_snapshot(&thread_key, &snapshot_selection_json, snapshot_seq, now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn pending_switch(
        &self,
        thread_key: String,
    ) -> Result<Option<FfiPendingModelSwitch>, FfiThreadControlError> {
        run_contained(|| {
            let guard = self
                .inner
                .lock()
                .map_err(|_| FfiThreadControlError::Poisoned)?;
            guard
                .pending_switch(&thread_key)
                .map(|opt| opt.map(Into::into))
                .map_err(Into::into)
        })
    }

    pub fn effective_selection_json(
        &self,
        thread_key: String,
    ) -> Result<Option<String>, FfiThreadControlError> {
        run_contained(|| {
            let guard = self
                .inner
                .lock()
                .map_err(|_| FfiThreadControlError::Poisoned)?;
            guard
                .effective_selection_json(&thread_key)
                .map_err(Into::into)
        })
    }

    pub fn effective_config(
        &self,
        thread_key: String,
    ) -> Result<Option<FfiEffectiveComposerConfig>, FfiThreadControlError> {
        run_contained(|| {
            let guard = self
                .inner
                .lock()
                .map_err(|_| FfiThreadControlError::Poisoned)?;
            guard
                .effective_config(&thread_key)
                .map(|opt| opt.map(Into::into))
                .map_err(Into::into)
        })
    }

    /// Call from a timer while a switch is pending: ends it once its timeout passed, so a held
    /// change shows even when no further card arrives.
    pub fn expire_switch(
        &self,
        thread_key: String,
        now_ms: i64,
    ) -> Result<Option<FfiModelSwitchReconcileResult>, FfiThreadControlError> {
        run_contained(|| {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| FfiThreadControlError::Poisoned)?;
            guard
                .expire_switch(&thread_key, now_ms)
                .map(|opt| opt.map(Into::into))
                .map_err(Into::into)
        })
    }

    pub fn clear_thread(&self, thread_key: String) -> Result<bool, FfiThreadControlError> {
        run_contained(|| {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| FfiThreadControlError::Poisoned)?;
            Ok(guard.clear_thread(&thread_key))
        })
    }

    pub fn clear_all(&self) -> Result<(), FfiThreadControlError> {
        run_contained(|| {
            let mut guard = self
                .inner
                .lock()
                .map_err(|_| FfiThreadControlError::Poisoned)?;
            guard.clear_all();
            Ok(())
        })
    }
}

// ---------------------------------------------------------------------------
// R-20B: Resend / heldInputs / startHold / Open Runless Requests Fold Projector
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiProjectedQueuedInput {
    pub input_id: String,
    pub text: String,
    pub mode: String,
    pub source_kind: String,
    pub is_child_wake: bool,
    pub attachments_count: u32,
    pub context_records_count: u32,
    pub has_model_override: bool,
}

impl From<ProjectedQueuedInput> for FfiProjectedQueuedInput {
    fn from(v: ProjectedQueuedInput) -> Self {
        Self {
            input_id: v.input_id,
            text: v.text,
            mode: v.mode,
            source_kind: v.source_kind,
            is_child_wake: v.is_child_wake,
            attachments_count: v.attachments_count,
            context_records_count: v.context_records_count,
            has_model_override: v.has_model_override,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiProjectedResendItem {
    pub request_id: String,
    pub run_id: Option<String>,
    pub summary: String,
    pub opened_at: Option<String>,
    pub held_inputs: Vec<FfiProjectedQueuedInput>,
    pub held_input_texts: Vec<String>,
}

impl From<ProjectedResendItem> for FfiProjectedResendItem {
    fn from(v: ProjectedResendItem) -> Self {
        Self {
            request_id: v.request_id,
            run_id: v.run_id,
            summary: v.summary,
            opened_at: v.opened_at,
            held_inputs: v.held_inputs.into_iter().map(Into::into).collect(),
            held_input_texts: v.held_input_texts,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiProjectedOpenRequest {
    pub request_id: String,
    pub run_id: Option<String>,
    pub item_id: Option<String>,
    pub kind: String,
    pub summary: String,
    pub context: Option<String>,
    pub origin: Option<String>,
    pub response_mode: Option<String>,
    pub resumed_after_restart: bool,
    pub opened_at: Option<String>,
    pub expires_at: Option<String>,
    pub is_runless: bool,
    pub is_engine_session_request: bool,
    pub blocks_provider_switch: bool,
    pub blocks_composer_input: bool,
}

impl From<ProjectedOpenRequest> for FfiProjectedOpenRequest {
    fn from(v: ProjectedOpenRequest) -> Self {
        Self {
            request_id: v.request_id,
            run_id: v.run_id,
            item_id: v.item_id,
            kind: v.kind,
            summary: v.summary,
            context: v.context,
            origin: v.origin,
            response_mode: v.response_mode,
            resumed_after_restart: v.resumed_after_restart,
            opened_at: v.opened_at,
            expires_at: v.expires_at,
            is_runless: v.is_runless,
            is_engine_session_request: v.is_engine_session_request,
            blocks_provider_switch: v.blocks_provider_switch,
            blocks_composer_input: v.blocks_composer_input,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiStartHoldReasonKind {
    UnownedTurn,
    RestartSurvivor,
    Other { raw: String },
}

impl From<StartHoldReasonKind> for FfiStartHoldReasonKind {
    fn from(v: StartHoldReasonKind) -> Self {
        match v {
            StartHoldReasonKind::UnownedTurn => Self::UnownedTurn,
            StartHoldReasonKind::RestartSurvivor => Self::RestartSurvivor,
            StartHoldReasonKind::Other { raw } => Self::Other { raw },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiProjectedStartHold {
    pub run_id: String,
    pub reason: FfiStartHoldReasonKind,
    pub native_turn_id: Option<String>,
    pub is_active: bool,
    pub stoppable_native_turn_id: Option<String>,
    pub title: String,
    pub description: String,
}

impl From<ProjectedStartHold> for FfiProjectedStartHold {
    fn from(v: ProjectedStartHold) -> Self {
        Self {
            run_id: v.run_id,
            reason: v.reason.into(),
            native_turn_id: v.native_turn_id,
            is_active: v.is_active,
            stoppable_native_turn_id: v.stoppable_native_turn_id,
            title: v.title,
            description: v.description,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSwitchBlockerKind {
    None,
    Fenced,
    ActiveRun,
    PendingSteer,
    StartingInput,
    UnconfirmedResend,
    OpenRunlessRequest,
    StartHold,
}

impl From<SwitchBlockerKind> for FfiSwitchBlockerKind {
    fn from(v: SwitchBlockerKind) -> Self {
        match v {
            SwitchBlockerKind::None => Self::None,
            SwitchBlockerKind::Fenced => Self::Fenced,
            SwitchBlockerKind::ActiveRun => Self::ActiveRun,
            SwitchBlockerKind::PendingSteer => Self::PendingSteer,
            SwitchBlockerKind::StartingInput => Self::StartingInput,
            SwitchBlockerKind::UnconfirmedResend => Self::UnconfirmedResend,
            SwitchBlockerKind::OpenRunlessRequest => Self::OpenRunlessRequest,
            SwitchBlockerKind::StartHold => Self::StartHold,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSwitchBlockerState {
    pub can_switch_cross_provider: bool,
    pub blocked_before_session_stop: bool,
    pub blocked_after_session_stop: bool,
    pub blocked_by_fence: bool,
    pub blocked_by_active_run: bool,
    pub blocked_by_pending_steer: bool,
    pub blocked_by_starting_input: bool,
    pub blocked_by_resend: bool,
    pub blocked_by_open_runless_request: bool,
    pub blocked_by_non_engine_runless_request: bool,
    pub blocked_by_start_hold: bool,
    pub primary_kind: FfiSwitchBlockerKind,
    pub message: Option<String>,
}

impl From<SwitchBlockerState> for FfiSwitchBlockerState {
    fn from(v: SwitchBlockerState) -> Self {
        Self {
            can_switch_cross_provider: v.can_switch_cross_provider,
            blocked_before_session_stop: v.blocked_before_session_stop,
            blocked_after_session_stop: v.blocked_after_session_stop,
            blocked_by_fence: v.blocked_by_fence,
            blocked_by_active_run: v.blocked_by_active_run,
            blocked_by_pending_steer: v.blocked_by_pending_steer,
            blocked_by_starting_input: v.blocked_by_starting_input,
            blocked_by_resend: v.blocked_by_resend,
            blocked_by_open_runless_request: v.blocked_by_open_runless_request,
            blocked_by_non_engine_runless_request: v.blocked_by_non_engine_runless_request,
            blocked_by_start_hold: v.blocked_by_start_hold,
            primary_kind: v.primary_kind.into(),
            message: v.message,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadControlFoldSnapshot {
    pub active_run_id: Option<String>,
    pub active_run_started_at: Option<String>,
    pub active_run_reached_engine: bool,
    pub last_run_outcome: Option<String>,
    pub queue_revision: Option<u64>,
    pub fenced: bool,
    pub has_pending_handoff: bool,
    pub visible_queued_inputs: Vec<FfiProjectedQueuedInput>,
    pub starting_inputs: Vec<FfiProjectedQueuedInput>,
    pub pending_steers: Vec<FfiProjectedQueuedInput>,
    pub steered_inputs: Vec<FfiProjectedQueuedInput>,
    pub open_resend_items: Vec<FfiProjectedResendItem>,
    pub open_runless_requests: Vec<FfiProjectedOpenRequest>,
    pub all_open_requests: Vec<FfiProjectedOpenRequest>,
    pub start_hold: Option<FfiProjectedStartHold>,
    pub switch_blocker: FfiSwitchBlockerState,
}

impl From<ThreadControlFoldSnapshot> for FfiThreadControlFoldSnapshot {
    fn from(v: ThreadControlFoldSnapshot) -> Self {
        Self {
            active_run_id: v.active_run_id,
            active_run_started_at: v.active_run_started_at,
            active_run_reached_engine: v.active_run_reached_engine,
            last_run_outcome: v.last_run_outcome,
            queue_revision: v.queue_revision,
            fenced: v.fenced,
            has_pending_handoff: v.has_pending_handoff,
            visible_queued_inputs: v
                .visible_queued_inputs
                .into_iter()
                .map(Into::into)
                .collect(),
            starting_inputs: v.starting_inputs.into_iter().map(Into::into).collect(),
            pending_steers: v.pending_steers.into_iter().map(Into::into).collect(),
            steered_inputs: v.steered_inputs.into_iter().map(Into::into).collect(),
            open_resend_items: v.open_resend_items.into_iter().map(Into::into).collect(),
            open_runless_requests: v
                .open_runless_requests
                .into_iter()
                .map(Into::into)
                .collect(),
            all_open_requests: v.all_open_requests.into_iter().map(Into::into).collect(),
            start_hold: v.start_hold.map(Into::into),
            switch_blocker: v.switch_blocker.into(),
        }
    }
}

/// One-shot projection over an optional `checkpoint.fold`, optional `card` overlay, and optional
/// JSON array of live thread events.
#[uniffi::export]
pub fn project_thread_control_fold(
    checkpoint_fold_json: Option<String>,
    card_json: Option<String>,
    events_json: Option<String>,
) -> Result<FfiThreadControlFoldSnapshot, FfiThreadControlError> {
    run_contained(|| {
        core_tc::project_thread_control_fold(
            checkpoint_fold_json.as_deref(),
            card_json.as_deref(),
            events_json.as_deref(),
        )
        .map(Into::into)
        .map_err(Into::into)
    })
}

/// Thread-safe UniFFI handle for incremental projection over `checkpoint.fold`, card overlays,
/// and live thread log events.
#[derive(Debug, uniffi::Object)]
pub struct ThreadControlFoldProjectorHandle {
    inner: Mutex<ThreadControlFoldProjector>,
}

#[uniffi::export]
impl ThreadControlFoldProjectorHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        catch_unwind(AssertUnwindSafe(|| {
            Arc::new(Self {
                inner: Mutex::new(ThreadControlFoldProjector::new()),
            })
        }))
        .unwrap_or_else(|_| {
            Arc::new(Self {
                inner: Mutex::new(ThreadControlFoldProjector::new()),
            })
        })
    }

    pub fn apply_checkpoint_fold_json(
        &self,
        fold_json: String,
        card_json: Option<String>,
    ) -> Result<(), FfiThreadControlError> {
        run_contained(|| {
            let mut proj = self
                .inner
                .lock()
                .map_err(|_| FfiThreadControlError::Poisoned)?;
            proj.apply_checkpoint_fold_json(&fold_json, card_json.as_deref())
                .map_err(Into::into)
        })
    }

    pub fn apply_card_overlay_json(&self, card_json: String) -> Result<(), FfiThreadControlError> {
        run_contained(|| {
            let mut proj = self
                .inner
                .lock()
                .map_err(|_| FfiThreadControlError::Poisoned)?;
            proj.apply_card_overlay_json(&card_json).map_err(Into::into)
        })
    }

    /// Applies one log line or card frame. For startHold: run.started of the held run keeps it,
    /// run.started of another run, run.accepted, an accepted turn and run.finished end it.
    pub fn apply_event_json(&self, event_json: String) -> Result<(), FfiThreadControlError> {
        run_contained(|| {
            let mut proj = self
                .inner
                .lock()
                .map_err(|_| FfiThreadControlError::Poisoned)?;
            proj.apply_event_json(&event_json).map_err(Into::into)
        })
    }

    pub fn apply_events_json(&self, events_json: String) -> Result<u64, FfiThreadControlError> {
        run_contained(|| {
            let mut proj = self
                .inner
                .lock()
                .map_err(|_| FfiThreadControlError::Poisoned)?;
            proj.apply_events_json(&events_json).map_err(Into::into)
        })
    }

    pub fn snapshot(&self) -> Result<FfiThreadControlFoldSnapshot, FfiThreadControlError> {
        run_contained(|| {
            let proj = self
                .inner
                .lock()
                .map_err(|_| FfiThreadControlError::Poisoned)?;
            Ok(proj.snapshot().into())
        })
    }

    pub fn reset(&self) -> Result<(), FfiThreadControlError> {
        run_contained(|| {
            let mut proj = self
                .inner
                .lock()
                .map_err(|_| FfiThreadControlError::Poisoned)?;
            proj.reset();
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_handle_exposes_modes_and_expiry() {
        let plan = r#"{"instanceId":"codex","model":"m","interactionMode":"plan"}"#;
        let guard = ModelSwitchGuardHandle::with_timeouts(10, 10);
        let pending = guard
            .begin_switch("t".into(), "r".into(), plan.into(), None, None, 0)
            .expect("begin");
        assert_eq!(pending.target_interaction_mode.as_deref(), Some("plan"));
        let config = guard.effective_config("t".into()).expect("config");
        assert_eq!(config.and_then(|c| c.interaction_mode), Some("plan".into()));
        assert_eq!(guard.expire_switch("t".into(), 9), Ok(None));
        let expired = guard.expire_switch("t".into(), 10).expect("expire");
        assert!(expired.is_some_and(|result| result.pending.is_none()));
    }
}
