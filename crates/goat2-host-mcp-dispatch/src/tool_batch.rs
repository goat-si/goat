//! Sequential tool-batch interruption state machine, paired `PostToolUse` terminal hook
//! notifications, and monotonic `execution_generation` fencing for interrupt/steer requests.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use goat2_contracts::RunId;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api::{ErrorCode, SurfaceError, SurfaceResult};

#[path = "tool_batch_registry.rs"]
mod registry;
pub(crate) use registry::stamp_rejection_details;
pub use registry::{ToolBatchRegistry, global_registry};

/// Terminal hook event name emitted for completed, interrupted, or mid-batch-cancelled calls.
pub const POST_TOOL_USE_HOOK_EVENT: &str = "PostToolUse";
/// Deterministic error reason stamped on stale interrupt or steer requests.
pub const GENERATION_MISMATCH_CODE: &str = "generation_mismatch";
/// Maximum retained notifications per coordinator to bound memory.
const MAX_HISTORY_PER_COORDINATOR: usize = 256;
/// Maximum tracked thread coordinators in [`ToolBatchRegistry`] before evicting inactive entries.
pub(super) const MAX_TRACKED_THREADS: usize = 1024;

/// Effect disposition of a call in a sequential tool batch.
///
/// An interrupted in-flight call MUST be marked [`Self::Unknown`] (never [`Self::Skipped`] or
/// [`Self::NotStarted`]) so downstream retries and planners never blindly replay side effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectDisposition {
    Completed,
    Unknown,
    NotStarted,
    Skipped,
}

impl EffectDisposition {
    /// Whether downstream planners may safely replay this call without reconciling side effects.
    #[must_use]
    pub const fn is_replay_safe(self) -> bool {
        matches!(self, Self::NotStarted | Self::Skipped)
    }
}

/// Control request kind guarded by the monotonic `execution_generation` fence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlRequestKind {
    Interrupt,
    Steer,
    Step,
}

impl ControlRequestKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Interrupt => "interrupt",
            Self::Steer => "steer",
            Self::Step => "step",
        }
    }
}

/// Specification of one call inside a sequential tool batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolBatchCallSpec {
    pub tool_call_id: String,
    pub tool_name: String,
    #[serde(default = "default_side_effects")]
    pub may_have_side_effects: bool,
}

const fn default_side_effects() -> bool {
    true
}

impl ToolBatchCallSpec {
    #[must_use]
    pub fn new(
        tool_call_id: impl Into<String>,
        tool_name: impl Into<String>,
        may_have_side_effects: bool,
    ) -> Self {
        Self {
            tool_call_id: tool_call_id.into(),
            tool_name: tool_name.into(),
            may_have_side_effects,
        }
    }
}

/// Lifecycle state of one call inside a sequential tool batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum ToolCallState {
    Pending,
    InFlight,
    Settled {
        disposition: EffectDisposition,
        reason: Option<String>,
    },
}

/// Snapshot of a single tool call within a sequential batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolBatchEntry {
    pub tool_call_id: String,
    pub tool_name: String,
    pub may_have_side_effects: bool,
    pub state: ToolCallState,
    pub post_hook_emitted: bool,
}

impl ToolBatchEntry {
    #[must_use]
    pub const fn disposition(&self) -> Option<EffectDisposition> {
        match self.state {
            ToolCallState::Settled { disposition, .. } => Some(disposition),
            ToolCallState::Pending | ToolCallState::InFlight => None,
        }
    }
}

/// Terminal `PostToolUse` hook notification paired 1-to-1 with a `tool_call_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostToolUseNotification {
    pub hook_event: String,
    pub batch_id: String,
    pub tool_call_id: String,
    pub tool_name: String,
    pub execution_generation: u64,
    pub disposition: EffectDisposition,
    pub cancelled_by_mid_batch_stop: bool,
    pub reason: String,
}

/// Observer sink receiving paired terminal `PostToolUse` hook notifications.
pub trait PostToolUseSink: Send + Sync {
    fn on_post_tool_use(&self, notification: PostToolUseNotification);
}

/// Structured rejection stamped with the monotonic `execution_generation` fence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenerationRejection {
    pub code: String,
    pub request_kind: ControlRequestKind,
    pub expected_generation: u64,
    pub current_generation: u64,
    pub execution_generation: u64,
    pub message: String,
}

impl GenerationRejection {
    #[must_use]
    pub fn mismatch(kind: ControlRequestKind, expected: u64, current: u64) -> Self {
        Self {
            code: GENERATION_MISMATCH_CODE.to_owned(),
            request_kind: kind,
            expected_generation: expected,
            current_generation: current,
            execution_generation: current,
            message: format!(
                "Stale {} request rejected: expected execution_generation {expected}, current is {current}.",
                kind.as_str()
            ),
        }
    }

    #[must_use]
    pub fn into_surface_error(self) -> SurfaceError {
        let mut err = SurfaceError::new(
            ErrorCode::Conflict,
            GENERATION_MISMATCH_CODE,
            self.message.clone(),
            false,
        );
        err.details = Some(json!({
            "code": self.code,
            "requestKind": self.request_kind,
            "expectedGeneration": self.expected_generation,
            "currentGeneration": self.current_generation,
            "executionGeneration": self.execution_generation,
        }));
        err
    }
}

/// Errors returned by sequential tool-batch execution and generation-fenced control requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolBatchError {
    EmptyBatch,
    InvalidToolCallId {
        index: usize,
    },
    DuplicateToolCallId {
        tool_call_id: String,
    },
    BatchAlreadyActive {
        active_batch_id: String,
        execution_generation: u64,
    },
    GenerationOverflow {
        execution_generation: u64,
    },
    GenerationMismatch(GenerationRejection),
    NoActiveBatch {
        request_kind: ControlRequestKind,
        execution_generation: u64,
    },
    BatchTerminated {
        batch_id: String,
        request_kind: ControlRequestKind,
        execution_generation: u64,
    },
    SteerRejected {
        reason: String,
        execution_generation: u64,
    },
    UnexpectedCallTransition {
        tool_call_id: String,
        detail: String,
        execution_generation: u64,
    },
}

impl ToolBatchError {
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::EmptyBatch
            | Self::InvalidToolCallId { .. }
            | Self::DuplicateToolCallId { .. } => "invalid_batch",
            Self::BatchAlreadyActive { .. } => "batch_already_active",
            Self::GenerationOverflow { .. } => "generation_overflow",
            Self::GenerationMismatch(_) => GENERATION_MISMATCH_CODE,
            Self::NoActiveBatch { .. } => "no_active_batch",
            Self::BatchTerminated { .. } => "batch_terminated",
            Self::SteerRejected { .. } => "steer_rejected",
            Self::UnexpectedCallTransition { .. } => "invalid_call_transition",
        }
    }

    #[must_use]
    pub const fn execution_generation(&self) -> Option<u64> {
        match self {
            Self::BatchAlreadyActive {
                execution_generation,
                ..
            }
            | Self::GenerationOverflow {
                execution_generation,
            }
            | Self::NoActiveBatch {
                execution_generation,
                ..
            }
            | Self::BatchTerminated {
                execution_generation,
                ..
            }
            | Self::SteerRejected {
                execution_generation,
                ..
            }
            | Self::UnexpectedCallTransition {
                execution_generation,
                ..
            } => Some(*execution_generation),
            Self::GenerationMismatch(rej) => Some(rej.execution_generation),
            Self::EmptyBatch
            | Self::InvalidToolCallId { .. }
            | Self::DuplicateToolCallId { .. } => None,
        }
    }

    #[must_use]
    pub fn into_surface_result(self) -> SurfaceResult {
        match self {
            Self::GenerationMismatch(rej) => rej.into_surface_error().into(),
            Self::NoActiveBatch {
                request_kind,
                execution_generation,
            } => {
                let mut err = SurfaceError::new(
                    ErrorCode::FailedPrecondition,
                    "no_active_batch",
                    format!(
                        "No active sequential tool batch for {} request.",
                        request_kind.as_str()
                    ),
                    false,
                );
                err.details = Some(json!({
                    "requestKind": request_kind,
                    "executionGeneration": execution_generation,
                }));
                err.into()
            }
            Self::BatchTerminated {
                batch_id,
                request_kind,
                execution_generation,
            } => {
                let mut err = SurfaceError::new(
                    ErrorCode::Conflict,
                    "batch_terminated",
                    format!(
                        "Batch '{batch_id}' already terminated before {} request.",
                        request_kind.as_str()
                    ),
                    false,
                );
                err.details = Some(json!({
                    "batchId": batch_id,
                    "requestKind": request_kind,
                    "executionGeneration": execution_generation,
                }));
                err.into()
            }
            Self::SteerRejected {
                reason,
                execution_generation,
            } => {
                let mut err =
                    SurfaceError::new(ErrorCode::Conflict, "steer_rejected", reason, false);
                err.details = Some(json!({
                    "requestKind": ControlRequestKind::Steer,
                    "executionGeneration": execution_generation,
                }));
                err.into()
            }
            other => {
                let mut err = SurfaceError::new(
                    ErrorCode::InvalidRequest,
                    other.code(),
                    format!("{other:?}"),
                    false,
                );
                if let Some(exec_gen) = other.execution_generation() {
                    err.details = Some(json!({ "executionGeneration": exec_gen }));
                }
                err.into()
            }
        }
    }
}

/// Result of interrupting an active sequential tool batch mid-flight.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InterruptBatchOutcome {
    pub batch_id: String,
    pub previous_generation: u64,
    pub execution_generation: u64,
    pub interrupted_in_flight_call_id: Option<String>,
    pub interrupted_in_flight_disposition: Option<EffectDisposition>,
    pub cancelled_trailing_call_ids: Vec<String>,
    pub notifications: Vec<PostToolUseNotification>,
}

/// Result of validating and applying a steer against the monotonic `execution_generation` fence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SteerBatchOutcome {
    pub previous_generation: u64,
    pub execution_generation: u64,
    pub interrupted_batch: Option<InterruptBatchOutcome>,
}

/// Active or recently terminated sequential tool batch state.
#[derive(Debug, Clone)]
pub struct SequentialToolBatch {
    pub batch_id: String,
    pub run_id: Option<RunId>,
    pub started_generation: u64,
    pub terminal_generation: Option<u64>,
    pub entries: Vec<ToolBatchEntry>,
    pub interrupted: bool,
    emitted_hooks: HashSet<String>,
}

impl SequentialToolBatch {
    fn new(
        batch_id: String,
        run_id: Option<RunId>,
        started_generation: u64,
        calls: Vec<ToolBatchCallSpec>,
    ) -> Result<Self, ToolBatchError> {
        let batch_id = batch_id.trim().to_owned();
        if batch_id.is_empty() || calls.is_empty() {
            return Err(ToolBatchError::EmptyBatch);
        }
        let mut seen = HashSet::with_capacity(calls.len());
        let mut entries = Vec::with_capacity(calls.len());
        for (index, spec) in calls.into_iter().enumerate() {
            let trimmed = spec.tool_call_id.trim();
            if trimmed.is_empty() {
                return Err(ToolBatchError::InvalidToolCallId { index });
            }
            if !seen.insert(trimmed.to_owned()) {
                return Err(ToolBatchError::DuplicateToolCallId {
                    tool_call_id: trimmed.to_owned(),
                });
            }
            entries.push(ToolBatchEntry {
                tool_call_id: trimmed.to_owned(),
                tool_name: spec.tool_name,
                may_have_side_effects: spec.may_have_side_effects,
                state: ToolCallState::Pending,
                post_hook_emitted: false,
            });
        }
        Ok(Self {
            batch_id,
            run_id,
            started_generation,
            terminal_generation: None,
            entries,
            interrupted: false,
            emitted_hooks: HashSet::new(),
        })
    }

    #[must_use]
    pub fn is_active(&self) -> bool {
        !self.interrupted
            && self
                .entries
                .iter()
                .any(|e| matches!(e.state, ToolCallState::Pending | ToolCallState::InFlight))
    }

    #[must_use]
    pub fn entry(&self, tool_call_id: &str) -> Option<&ToolBatchEntry> {
        self.entries.iter().find(|e| e.tool_call_id == tool_call_id)
    }

    #[must_use]
    pub fn in_flight(&self) -> Option<&ToolBatchEntry> {
        self.entries
            .iter()
            .find(|e| matches!(e.state, ToolCallState::InFlight))
    }

    fn emit_once(
        &mut self,
        index: usize,
        execution_generation: u64,
        disposition: EffectDisposition,
        cancelled_by_mid_batch_stop: bool,
        reason: String,
    ) -> Option<PostToolUseNotification> {
        let entry = self.entries.get_mut(index)?;
        if !self.emitted_hooks.insert(entry.tool_call_id.clone()) {
            return None;
        }
        entry.post_hook_emitted = true;
        Some(PostToolUseNotification {
            hook_event: POST_TOOL_USE_HOOK_EVENT.to_owned(),
            batch_id: self.batch_id.clone(),
            tool_call_id: entry.tool_call_id.clone(),
            tool_name: entry.tool_name.clone(),
            execution_generation,
            disposition,
            cancelled_by_mid_batch_stop,
            reason,
        })
    }
}

/// Deterministic coordinator for sequential tool batches and monotonic `execution_generation`
/// fences on one thread or execution lane.
pub struct ToolBatchCoordinator {
    execution_generation: u64,
    active: Option<SequentialToolBatch>,
    last_terminated: Option<SequentialToolBatch>,
    pub(super) sinks: Vec<Arc<dyn PostToolUseSink>>,
    history: VecDeque<PostToolUseNotification>,
}

impl Default for ToolBatchCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolBatchCoordinator {
    #[must_use]
    pub fn new() -> Self {
        Self::with_initial_generation(1)
    }

    #[must_use]
    pub fn with_initial_generation(initial: u64) -> Self {
        Self {
            execution_generation: initial.max(1),
            active: None,
            last_terminated: None,
            sinks: Vec::new(),
            history: VecDeque::new(),
        }
    }

    #[must_use]
    pub const fn execution_generation(&self) -> u64 {
        self.execution_generation
    }

    pub fn add_hook_sink(&mut self, sink: Arc<dyn PostToolUseSink>) {
        self.sinks.push(sink);
    }

    #[must_use]
    pub fn emitted_notifications(&self) -> Vec<PostToolUseNotification> {
        self.history.iter().cloned().collect()
    }

    #[must_use]
    pub fn active_batch(&self) -> Option<&SequentialToolBatch> {
        self.active.as_ref()
    }

    #[must_use]
    pub fn last_terminated_batch(&self) -> Option<&SequentialToolBatch> {
        self.last_terminated.as_ref()
    }

    pub(super) fn check_generation(
        &self,
        kind: ControlRequestKind,
        expected: u64,
    ) -> Result<(), ToolBatchError> {
        if expected != self.execution_generation {
            return Err(ToolBatchError::GenerationMismatch(
                GenerationRejection::mismatch(kind, expected, self.execution_generation),
            ));
        }
        Ok(())
    }

    fn next_generation(&self) -> Result<u64, ToolBatchError> {
        self.execution_generation
            .checked_add(1)
            .ok_or(ToolBatchError::GenerationOverflow {
                execution_generation: self.execution_generation,
            })
    }

    fn bump_generation(&mut self) -> Result<u64, ToolBatchError> {
        let next = self.next_generation()?;
        self.execution_generation = next;
        Ok(next)
    }

    pub(super) fn record_history(&mut self, notification: &PostToolUseNotification) {
        if self.history.len() >= MAX_HISTORY_PER_COORDINATOR {
            self.history.pop_front();
        }
        self.history.push_back(notification.clone());
    }

    fn deliver(&mut self, notification: PostToolUseNotification) -> PostToolUseNotification {
        for sink in &self.sinks {
            sink.on_post_tool_use(notification.clone());
        }
        self.record_history(&notification);
        notification
    }

    /// Starts a new sequential tool batch and advances the monotonic `execution_generation` fence.
    /// Invalid batches fail without advancing `execution_generation`.
    pub fn start_batch(
        &mut self,
        batch_id: impl Into<String>,
        run_id: Option<RunId>,
        calls: Vec<ToolBatchCallSpec>,
    ) -> Result<u64, ToolBatchError> {
        if let Some(active) = &self.active
            && active.is_active()
        {
            return Err(ToolBatchError::BatchAlreadyActive {
                active_batch_id: active.batch_id.clone(),
                execution_generation: self.execution_generation,
            });
        }
        let next_gen = self.next_generation()?;
        let batch = SequentialToolBatch::new(batch_id.into(), run_id, next_gen, calls)?;
        self.execution_generation = next_gen;
        self.active = Some(batch);
        Ok(next_gen)
    }

    /// Marks the next pending call in sequential order as [`ToolCallState::InFlight`].
    pub fn begin_next_call(&mut self, expected_generation: u64) -> Result<String, ToolBatchError> {
        self.check_generation(ControlRequestKind::Step, expected_generation)?;
        let generation = self.execution_generation;
        let Some(batch) = self.active.as_mut() else {
            return Err(ToolBatchError::NoActiveBatch {
                request_kind: ControlRequestKind::Step,
                execution_generation: generation,
            });
        };
        if let Some(existing) = batch.in_flight() {
            return Err(ToolBatchError::UnexpectedCallTransition {
                tool_call_id: existing.tool_call_id.clone(),
                detail: "sequential batch already has an in-flight call".to_owned(),
                execution_generation: generation,
            });
        }
        let Some(next) = batch
            .entries
            .iter_mut()
            .find(|entry| matches!(entry.state, ToolCallState::Pending))
        else {
            return Err(ToolBatchError::BatchTerminated {
                batch_id: batch.batch_id.clone(),
                request_kind: ControlRequestKind::Step,
                execution_generation: generation,
            });
        };
        next.state = ToolCallState::InFlight;
        Ok(next.tool_call_id.clone())
    }

    /// Completes the in-flight call cleanly and emits its paired `PostToolUse` hook.
    pub fn complete_in_flight(
        &mut self,
        expected_generation: u64,
        tool_call_id: &str,
        reason: impl Into<String>,
    ) -> Result<PostToolUseNotification, ToolBatchError> {
        let note = self.settle_call_inner(
            expected_generation,
            tool_call_id,
            true,
            EffectDisposition::Completed,
            reason.into(),
        )?;
        Ok(self.deliver(note))
    }

    /// Marks an unstarted pending call as skipped before execution; never allowed for in-flight.
    pub fn skip_pending_call(
        &mut self,
        expected_generation: u64,
        tool_call_id: &str,
        reason: impl Into<String>,
    ) -> Result<PostToolUseNotification, ToolBatchError> {
        let note = self.settle_call_inner(
            expected_generation,
            tool_call_id,
            false,
            EffectDisposition::Skipped,
            reason.into(),
        )?;
        Ok(self.deliver(note))
    }

    pub(super) fn settle_call_inner(
        &mut self,
        expected_generation: u64,
        tool_call_id: &str,
        require_in_flight: bool,
        disposition: EffectDisposition,
        reason: String,
    ) -> Result<PostToolUseNotification, ToolBatchError> {
        self.check_generation(ControlRequestKind::Step, expected_generation)?;
        let generation = self.execution_generation;
        let Some(batch) = self.active.as_mut() else {
            return Err(ToolBatchError::NoActiveBatch {
                request_kind: ControlRequestKind::Step,
                execution_generation: generation,
            });
        };
        let Some(index) = batch
            .entries
            .iter()
            .position(|entry| entry.tool_call_id == tool_call_id)
        else {
            return Err(ToolBatchError::UnexpectedCallTransition {
                tool_call_id: tool_call_id.to_owned(),
                detail: "tool_call_id not found in active batch".to_owned(),
                execution_generation: generation,
            });
        };
        let state_ok = if require_in_flight {
            matches!(batch.entries[index].state, ToolCallState::InFlight)
        } else {
            matches!(batch.entries[index].state, ToolCallState::Pending)
        };
        if !state_ok {
            return Err(ToolBatchError::UnexpectedCallTransition {
                tool_call_id: tool_call_id.to_owned(),
                detail: if require_in_flight {
                    "tool call is not in-flight"
                } else {
                    "only pending unstarted calls may be marked skipped"
                }
                .to_owned(),
                execution_generation: generation,
            });
        }
        batch.entries[index].state = ToolCallState::Settled {
            disposition,
            reason: Some(reason.clone()),
        };
        let notification = batch
            .emit_once(index, generation, disposition, false, reason)
            .ok_or_else(|| ToolBatchError::UnexpectedCallTransition {
                tool_call_id: tool_call_id.to_owned(),
                detail: "PostToolUse already emitted for tool_call_id".to_owned(),
                execution_generation: generation,
            })?;
        if !batch.is_active() {
            batch.terminal_generation = Some(generation);
            self.last_terminated = self.active.take();
        }
        Ok(notification)
    }

    /// Validates an interrupt against `expected_generation` and interrupts the active batch.
    pub fn interrupt_batch(
        &mut self,
        expected_generation: u64,
        reason: impl Into<String>,
    ) -> Result<InterruptBatchOutcome, ToolBatchError> {
        self.check_generation(ControlRequestKind::Interrupt, expected_generation)?;
        let out = self.interrupt_active_no_sink(ControlRequestKind::Interrupt, reason.into())?;
        for note in &out.notifications {
            for sink in &self.sinks {
                sink.on_post_tool_use(note.clone());
            }
        }
        Ok(out)
    }

    /// Validates a steer request against the monotonic `execution_generation` fence.
    pub fn steer(
        &mut self,
        expected_generation: u64,
        interrupt_active: bool,
        reason: impl Into<String>,
    ) -> Result<SteerBatchOutcome, ToolBatchError> {
        let out = self.steer_no_sink(expected_generation, interrupt_active, reason.into())?;
        if let Some(ref interrupted) = out.interrupted_batch {
            for note in &interrupted.notifications {
                for sink in &self.sinks {
                    sink.on_post_tool_use(note.clone());
                }
            }
        }
        Ok(out)
    }

    pub(super) fn steer_no_sink(
        &mut self,
        expected_generation: u64,
        interrupt_active: bool,
        reason: String,
    ) -> Result<SteerBatchOutcome, ToolBatchError> {
        self.check_generation(ControlRequestKind::Steer, expected_generation)?;
        if self.active.is_some() {
            if !interrupt_active {
                return Err(ToolBatchError::SteerRejected {
                    reason: "Active sequential tool batch is in progress; steer requires interruption or waiting for batch completion.".to_owned(),
                    execution_generation: self.execution_generation,
                });
            }
            let outcome = self.interrupt_active_no_sink(ControlRequestKind::Steer, reason)?;
            return Ok(SteerBatchOutcome {
                previous_generation: outcome.previous_generation,
                execution_generation: outcome.execution_generation,
                interrupted_batch: Some(outcome),
            });
        }
        let previous_generation = self.execution_generation;
        let execution_generation = self.bump_generation()?;
        Ok(SteerBatchOutcome {
            previous_generation,
            execution_generation,
            interrupted_batch: None,
        })
    }

    /// Stamps a steer rejection with the current monotonic `execution_generation` fence.
    pub fn stamp_steer_rejection(
        &self,
        expected_generation: Option<u64>,
        reason: impl Into<String>,
    ) -> ToolBatchError {
        if let Some(expected) = expected_generation
            && let Err(err) = self.check_generation(ControlRequestKind::Steer, expected)
        {
            return err;
        }
        ToolBatchError::SteerRejected {
            reason: reason.into(),
            execution_generation: self.execution_generation,
        }
    }

    pub(super) fn interrupt_active_no_sink(
        &mut self,
        request_kind: ControlRequestKind,
        reason: String,
    ) -> Result<InterruptBatchOutcome, ToolBatchError> {
        let previous_generation = self.execution_generation;
        let Some(mut batch) = self.active.take() else {
            return Err(ToolBatchError::NoActiveBatch {
                request_kind,
                execution_generation: previous_generation,
            });
        };
        if !batch.is_active() {
            let batch_id = batch.batch_id.clone();
            self.last_terminated = Some(batch);
            return Err(ToolBatchError::BatchTerminated {
                batch_id,
                request_kind,
                execution_generation: previous_generation,
            });
        }
        let execution_generation = match self.bump_generation() {
            Ok(next_gen) => next_gen,
            Err(err) => {
                self.active = Some(batch);
                return Err(err);
            }
        };
        batch.interrupted = true;
        batch.terminal_generation = Some(execution_generation);

        let mut interrupted_in_flight_call_id = None;
        let mut interrupted_in_flight_disposition = None;
        let mut cancelled_trailing_call_ids = Vec::new();
        let mut notifications = Vec::new();

        for idx in 0..batch.entries.len() {
            match batch.entries[idx].state {
                ToolCallState::InFlight => {
                    // Interrupted in-flight calls MUST be Unknown, never Skipped or NotStarted.
                    batch.entries[idx].state = ToolCallState::Settled {
                        disposition: EffectDisposition::Unknown,
                        reason: Some(reason.clone()),
                    };
                    interrupted_in_flight_call_id = Some(batch.entries[idx].tool_call_id.clone());
                    interrupted_in_flight_disposition = Some(EffectDisposition::Unknown);
                    if let Some(note) = batch.emit_once(
                        idx,
                        execution_generation,
                        EffectDisposition::Unknown,
                        true,
                        reason.clone(),
                    ) {
                        notifications.push(note);
                    }
                }
                ToolCallState::Pending => {
                    batch.entries[idx].state = ToolCallState::Settled {
                        disposition: EffectDisposition::NotStarted,
                        reason: Some(reason.clone()),
                    };
                    cancelled_trailing_call_ids.push(batch.entries[idx].tool_call_id.clone());
                    if let Some(note) = batch.emit_once(
                        idx,
                        execution_generation,
                        EffectDisposition::NotStarted,
                        true,
                        reason.clone(),
                    ) {
                        notifications.push(note);
                    }
                }
                ToolCallState::Settled { .. } => {}
            }
        }

        let batch_id = batch.batch_id.clone();
        self.last_terminated = Some(batch);
        for note in &notifications {
            self.record_history(note);
        }

        Ok(InterruptBatchOutcome {
            batch_id,
            previous_generation,
            execution_generation,
            interrupted_in_flight_call_id,
            interrupted_in_flight_disposition,
            cancelled_trailing_call_ids,
            notifications,
        })
    }
}

#[cfg(test)]
#[path = "tool_batch_tests.rs"]
mod tests;
