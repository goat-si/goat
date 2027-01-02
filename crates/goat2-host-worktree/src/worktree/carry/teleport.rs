//! Agent-initiated workspace teleport state machine: confirmation gate, queue guard,
//! active-turn/subagent grace shutdown, `--continue-with` handoff notes, durable ledger,
//! and fail-closed split-brain guard.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Maximum UTF-8 byte length of a `--continue-with` handoff note.
pub const MAX_CONTINUE_WITH_BYTES: usize = 16 * 1024;
/// Default grace window for draining an active turn and running subagents before packaging.
pub const DEFAULT_GRACE_SHUTDOWN_SECS: u64 = 60;
/// Minimum allowed grace shutdown window in seconds.
pub const MIN_GRACE_SHUTDOWN_SECS: u64 = 1;
/// Maximum allowed grace shutdown window in seconds.
pub const MAX_GRACE_SHUTDOWN_SECS: u64 = 300;

/// Process-wide serialization of in-flight teleports per `(ledger_dir, thread_id)`.
static ACTIVE_TELEPORTS: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

struct ActiveTeleportGuard(PathBuf);

impl ActiveTeleportGuard {
    fn try_acquire(key: PathBuf, thread_id: &str) -> Result<Self, TeleportError> {
        let mut active = ACTIVE_TELEPORTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if active.contains(&key) {
            return Err(TeleportError::new(
                TeleportRefusal::SplitBrainGuardActive,
                format!("A workspace teleport is already in progress for thread `{thread_id}`."),
            ));
        }
        active.insert(key.clone());
        Ok(Self(key))
    }
}

impl Drop for ActiveTeleportGuard {
    fn drop(&mut self) {
        ACTIVE_TELEPORTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0);
    }
}

/// Stable machine-readable refusal codes for workspace teleport operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeleportRefusal {
    /// Teleport requires explicit confirmation; unconfirmed requests fail closed.
    Unconfirmed,
    /// Unpaused or held messages are sitting in the source thread's input queue.
    QueuedMessagesPending,
    /// Active turn or running subagents did not settle within the grace shutdown window.
    GraceShutdownTimedOut,
    /// Source execution is blocked until an unknown destination outcome is explicitly reconciled.
    SplitBrainGuardActive,
    /// The `--continue-with` handoff note is empty, malformed, or exceeds size limits.
    InvalidContinueWith,
    /// One or more required teleport identifiers or bounds are invalid.
    InvalidRequest,
    /// Workspace packaging or transfer to the destination host failed before dispatch.
    TransferFailed,
    /// Destination host definitively refused the teleport before starting execution.
    DestinationRefused,
    /// Local durable ledger state could not be read or written safely.
    PersistenceFailed,
}

impl TeleportRefusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::Unconfirmed => "teleport_unconfirmed",
            Self::QueuedMessagesPending => "queued_messages_pending",
            Self::GraceShutdownTimedOut => "grace_shutdown_timed_out",
            Self::SplitBrainGuardActive => "split_brain_guard_active",
            Self::InvalidContinueWith => "invalid_continue_with",
            Self::InvalidRequest => "invalid_teleport_request",
            Self::TransferFailed => "teleport_transfer_failed",
            Self::DestinationRefused => "teleport_destination_refused",
            Self::PersistenceFailed => "teleport_persistence_failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}: {detail}", .refusal.code())]
pub struct TeleportError {
    pub refusal: TeleportRefusal,
    pub detail: String,
}

impl TeleportError {
    pub fn new(refusal: TeleportRefusal, detail: impl Into<String>) -> Self {
        Self {
            refusal,
            detail: detail.into(),
        }
    }
}

fn redact_detail(raw: &str) -> String {
    crate::worktree::redact::redact_log_text(raw)
}

/// Validated, secret-redacted `--continue-with` handoff note delivered to the destination host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ContinueWithNote(String);

impl ContinueWithNote {
    pub fn parse(raw: &str) -> Result<Self, TeleportError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(TeleportError::new(
                TeleportRefusal::InvalidContinueWith,
                "--continue-with note cannot be empty when provided.",
            ));
        }
        if trimmed.len() > MAX_CONTINUE_WITH_BYTES {
            return Err(TeleportError::new(
                TeleportRefusal::InvalidContinueWith,
                format!(
                    "--continue-with note is {} bytes; maximum allowed is {MAX_CONTINUE_WITH_BYTES} bytes.",
                    trimmed.len()
                ),
            ));
        }
        if trimmed
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err(TeleportError::new(
                TeleportRefusal::InvalidContinueWith,
                "--continue-with note must not contain non-whitespace control characters.",
            ));
        }
        Ok(Self(redact_detail(trimmed)))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Builds the destination continuation prompt combining workspace context, redacted
/// `--continue-with` handoff notes, and redacted conversation history.
pub fn build_continuation_prompt(
    source_node_id: &str,
    history: &str,
    continue_with: Option<&ContinueWithNote>,
) -> String {
    let redacted_history = redact_detail(history.trim());
    let mut prompt = format!(
        "This workspace thread was teleported here from host `{source_node_id}`. \
         The source host quiesced and archived the original thread before dispatch. \
         This workspace holds the carried repository commits and uncommitted edits."
    );
    if let Some(note) = continue_with {
        prompt.push_str("\n\nHandoff instructions (--continue-with):\n");
        prompt.push_str(note.as_str());
    }
    if !redacted_history.is_empty() {
        prompt.push_str("\n\nConversation history carried from source:\n\n");
        prompt.push_str(&redacted_history);
    }
    prompt
}

/// Snapshot of source thread execution and queue state before teleport.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceQueueSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_run_id: Option<String>,
    #[serde(default)]
    pub running_subagents: u32,
    /// Unpaused or pending messages sitting in the thread input queue.
    #[serde(default)]
    pub queued_messages: usize,
    /// Held messages waiting for release in the thread input queue.
    #[serde(default)]
    pub held_messages: usize,
    /// Whether the thread input queue is currently paused/held.
    #[serde(default)]
    pub queue_paused: bool,
}

impl SourceQueueSnapshot {
    /// Returns true if any queued or held messages sit waiting in the queue.
    pub fn has_blocking_queue(&self) -> bool {
        self.queued_messages > 0 || self.held_messages > 0
    }

    /// Returns true if an active turn or any running subagent requires grace shutdown.
    pub fn needs_grace_shutdown(&self) -> bool {
        self.active_run_id.is_some() || self.running_subagents > 0
    }

    /// Refuses teleport fail-closed whenever queued messages sit waiting in the source queue.
    pub fn validate_ready_for_teleport(&self) -> Result<(), TeleportError> {
        if self.queued_messages > 0 && !self.queue_paused {
            return Err(TeleportError::new(
                TeleportRefusal::QueuedMessagesPending,
                format!(
                    "Cannot teleport while {} unpaused queued message(s) sit waiting in the queue; drain or cancel them first.",
                    self.queued_messages
                ),
            ));
        }
        if self.queued_messages > 0 || self.held_messages > 0 {
            let total = self.queued_messages.saturating_add(self.held_messages);
            return Err(TeleportError::new(
                TeleportRefusal::QueuedMessagesPending,
                format!(
                    "Cannot teleport while {total} queued/held message(s) sit waiting in the queue; clear them first."
                ),
            ));
        }
        Ok(())
    }
}

/// Outcome of draining active turn and running subagents within the grace shutdown window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GraceShutdownOutcome {
    pub had_active_turn: bool,
    pub stopped_subagents: u32,
    pub quiesced: bool,
    pub elapsed_ms: u64,
}

/// Validated input for a workspace teleport attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TeleportRequest {
    pub teleport_id: String,
    pub thread_id: String,
    pub source_node_id: String,
    pub target_node_id: String,
    /// Explicit confirmation gate; `false` is always refused fail-closed.
    pub confirmed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continue_with: Option<ContinueWithNote>,
    #[serde(default = "default_grace_secs")]
    pub grace_shutdown_secs: u64,
}

fn default_grace_secs() -> u64 {
    DEFAULT_GRACE_SHUTDOWN_SECS
}

fn valid_id(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty() && trimmed.len() <= 256 && !trimmed.chars().any(char::is_control)
}

impl TeleportRequest {
    /// Fail-closed validation: enforces explicit confirmation before checking other fields.
    pub fn validate(&self) -> Result<(), TeleportError> {
        if !self.confirmed {
            return Err(TeleportError::new(
                TeleportRefusal::Unconfirmed,
                "Workspace teleport requires explicit confirmation (`confirm: true` / `--confirm`); refused fail-closed.",
            ));
        }
        if !valid_id(&self.teleport_id)
            || !valid_id(&self.thread_id)
            || !valid_id(&self.source_node_id)
            || !valid_id(&self.target_node_id)
        {
            return Err(TeleportError::new(
                TeleportRefusal::InvalidRequest,
                "teleportId, threadId, sourceNodeId, and targetNodeId must be non-empty printable identifiers.",
            ));
        }
        if self.source_node_id == self.target_node_id {
            return Err(TeleportError::new(
                TeleportRefusal::InvalidRequest,
                "sourceNodeId and targetNodeId must refer to different hosts.",
            ));
        }
        if !(MIN_GRACE_SHUTDOWN_SECS..=MAX_GRACE_SHUTDOWN_SECS).contains(&self.grace_shutdown_secs)
        {
            return Err(TeleportError::new(
                TeleportRefusal::InvalidRequest,
                format!(
                    "graceShutdownSecs must be between {MIN_GRACE_SHUTDOWN_SECS} and {MAX_GRACE_SHUTDOWN_SECS}."
                ),
            ));
        }
        Ok(())
    }
}

/// Lifecycle phase of a durable workspace teleport record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeleportPhase {
    Preflight,
    GraceShuttingDown,
    Transferring,
    SourceQuiesced,
    Dispatched,
    Completed,
    UnknownOutcomeReconciliationRequired,
    AbortedBeforeDispatch,
}

/// Explicit split-brain reconciliation state surfaced when destination dispatch ends `unknown`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReconciliationState {
    pub teleport_id: String,
    pub thread_id: String,
    pub source_node_id: String,
    pub target_node_id: String,
    pub dispatch_request_id: String,
    /// Source thread remains archived and fenced to prevent split-brain execution.
    pub source_archived: bool,
    /// Auto-resume or restart on the source host is strictly prohibited until reconciled.
    pub auto_resume_prohibited: bool,
    pub reason: String,
    pub steps: Vec<String>,
}

/// Operator/agent resolution of a teleport split-brain guard record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "resolution",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ReconciliationResolution {
    /// Destination host confirmed it created/started the continuation thread.
    ConfirmedAtDestination {
        destination_thread_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        destination_worktree: Option<String>,
    },
    /// Operator verified the destination host did NOT start any continuation thread and closed
    /// any open host offload move first.
    VerifiedAbsentAtDestination { operator_note: String },
    /// Operator deliberately re-opened an archived source thread after a completed teleport.
    OperatorReopenedSource { operator_note: String },
}

/// Durable teleport record stored atomically per source thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TeleportRecord {
    pub teleport_id: String,
    pub thread_id: String,
    pub source_node_id: String,
    pub target_node_id: String,
    pub dispatch_request_id: String,
    pub phase: TeleportPhase,
    pub source_archived: bool,
    pub auto_resume_prohibited: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continue_with: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_worktree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grace_shutdown: Option<GraceShutdownOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconciliation: Option<ReconciliationState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub updated_at_ms: u64,
}

impl TeleportRecord {
    /// Returns true if the split-brain guard prohibits source execution, auto-resume, or restart.
    pub fn blocks_source_execution(&self) -> bool {
        self.auto_resume_prohibited
            || matches!(
                self.phase,
                TeleportPhase::Dispatched
                    | TeleportPhase::UnknownOutcomeReconciliationRequired
                    | TeleportPhase::Completed
            )
    }

    pub fn requires_reconciliation(&self) -> bool {
        matches!(
            self.phase,
            TeleportPhase::Dispatched | TeleportPhase::UnknownOutcomeReconciliationRequired
        )
    }
}

/// Atomic on-disk ledger storing per-thread teleport state under `<data_dir>/teleport/`.
#[derive(Debug, Clone)]
pub struct TeleportLedger {
    dir: PathBuf,
}

impl TeleportLedger {
    pub fn open(data_dir: &Path) -> Self {
        Self {
            dir: data_dir.join("teleport"),
        }
    }

    fn path_for(&self, thread_id: &str) -> PathBuf {
        let hash: String = Sha256::digest(thread_id.as_bytes())
            .iter()
            .take(16)
            .map(|b| format!("{b:02x}"))
            .collect();
        self.dir.join(format!("{hash}.json"))
    }

    pub fn load(&self, thread_id: &str) -> Result<Option<TeleportRecord>, TeleportError> {
        let path = self.path_for(thread_id);
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| {
                TeleportError::new(
                    TeleportRefusal::PersistenceFailed,
                    format!("teleport ledger record is unreadable: {e}"),
                )
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(TeleportError::new(
                TeleportRefusal::PersistenceFailed,
                format!("cannot read teleport ledger record: {e}"),
            )),
        }
    }

    pub fn save(&self, record: &TeleportRecord) -> Result<(), TeleportError> {
        std::fs::create_dir_all(&self.dir).map_err(|e| {
            TeleportError::new(
                TeleportRefusal::PersistenceFailed,
                format!("cannot create teleport ledger directory: {e}"),
            )
        })?;
        let bytes = serde_json::to_vec_pretty(record).map_err(|e| {
            TeleportError::new(
                TeleportRefusal::PersistenceFailed,
                format!("cannot encode teleport ledger record: {e}"),
            )
        })?;
        goat2_host_kit::durable_fs::write_file_atomic_private(
            &self.path_for(&record.thread_id),
            &bytes,
        )
        .map_err(|e| {
            TeleportError::new(
                TeleportRefusal::PersistenceFailed,
                format!("cannot persist teleport ledger record: {e}"),
            )
        })
    }

    /// Fail-closed split-brain guard: refuses source execution or auto-resume when a prior
    /// teleport was dispatched with an unknown or completed destination outcome.
    pub fn guard_source_execution(&self, thread_id: &str) -> Result<(), TeleportError> {
        let Some(record) = self.load(thread_id)? else {
            return Ok(());
        };
        if record.blocks_source_execution() {
            let reason = match record.phase {
                TeleportPhase::UnknownOutcomeReconciliationRequired | TeleportPhase::Dispatched => {
                    format!(
                        "Split-brain guard active for thread `{thread_id}` (teleport `{}` to `{}`): \
                         destination outcome is unknown; auto-resume and restart on source host are prohibited \
                         until explicitly reconciled.",
                        record.teleport_id, record.target_node_id
                    )
                }
                TeleportPhase::Completed => format!(
                    "Thread `{thread_id}` was already teleported to `{}` (destination thread `{}`); \
                     source execution is archived and prohibited until explicitly reopened.",
                    record.target_node_id,
                    record.destination_thread_id.as_deref().unwrap_or("unknown")
                ),
                _ => format!(
                    "Source execution is blocked for thread `{thread_id}` by teleport `{}`.",
                    record.teleport_id
                ),
            };
            return Err(TeleportError::new(
                TeleportRefusal::SplitBrainGuardActive,
                reason,
            ));
        }
        Ok(())
    }

    /// Records an explicit reconciliation decision for an in-flight, unknown-outcome, or completed teleport.
    pub fn reconcile(
        &self,
        thread_id: &str,
        resolution: ReconciliationResolution,
        now_ms: u64,
    ) -> Result<TeleportRecord, TeleportError> {
        let mut record = self.load(thread_id)?.ok_or_else(|| {
            TeleportError::new(
                TeleportRefusal::InvalidRequest,
                format!("No teleport record exists for thread `{thread_id}`."),
            )
        })?;
        match resolution {
            ReconciliationResolution::ConfirmedAtDestination {
                destination_thread_id,
                destination_worktree,
            } => {
                if !record.requires_reconciliation() {
                    return Err(TeleportError::new(
                        TeleportRefusal::InvalidRequest,
                        format!(
                            "Teleport `{}` is in phase {:?} and does not require reconciliation.",
                            record.teleport_id, record.phase
                        ),
                    ));
                }
                if !valid_id(&destination_thread_id) {
                    return Err(TeleportError::new(
                        TeleportRefusal::InvalidRequest,
                        "destinationThreadId must be non-empty when confirming reconciliation.",
                    ));
                }
                record.phase = TeleportPhase::Completed;
                record.source_archived = true;
                record.auto_resume_prohibited = true;
                record.destination_thread_id = Some(destination_thread_id);
                record.destination_worktree = destination_worktree;
                record.reconciliation = None;
                record.last_error = None;
            }
            ReconciliationResolution::VerifiedAbsentAtDestination { operator_note } => {
                if !record.requires_reconciliation() {
                    return Err(TeleportError::new(
                        TeleportRefusal::InvalidRequest,
                        format!(
                            "Teleport `{}` is in phase {:?} and does not require reconciliation.",
                            record.teleport_id, record.phase
                        ),
                    ));
                }
                let note = operator_note.trim();
                if note.is_empty() {
                    return Err(TeleportError::new(
                        TeleportRefusal::InvalidRequest,
                        "operatorNote is required when marking destination verified absent.",
                    ));
                }
                record.phase = TeleportPhase::AbortedBeforeDispatch;
                record.source_archived = false;
                record.auto_resume_prohibited = false;
                record.reconciliation = None;
                record.last_error = Some(redact_detail(note));
            }
            ReconciliationResolution::OperatorReopenedSource { operator_note } => {
                if record.phase != TeleportPhase::Completed {
                    return Err(TeleportError::new(
                        TeleportRefusal::InvalidRequest,
                        format!(
                            "Teleport `{}` is in phase {:?}; OperatorReopenedSource applies only to Completed teleports.",
                            record.teleport_id, record.phase
                        ),
                    ));
                }
                let note = operator_note.trim();
                if note.is_empty() {
                    return Err(TeleportError::new(
                        TeleportRefusal::InvalidRequest,
                        "operatorNote is required when reopening a completed source thread.",
                    ));
                }
                record.phase = TeleportPhase::AbortedBeforeDispatch;
                record.source_archived = false;
                record.auto_resume_prohibited = false;
                record.reconciliation = None;
                record.last_error = Some(redact_detail(note));
            }
        }
        record.updated_at_ms = now_ms;
        self.save(&record)?;
        Ok(record)
    }
}

/// Outcome of dispatching the continuation start request to the destination host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchResult {
    /// Destination host confirmed creation of the continuation thread.
    Started {
        destination_thread_id: String,
        destination_worktree: Option<String>,
    },
    /// Destination host definitively rejected the request BEFORE starting any execution.
    RefusedBeforeStart { reason: String },
    /// Network drop, timeout, EOF, or ambiguous response after dispatch left the host.
    Unknown { reason: String },
}

/// Host-side execution seam driven by [`run_teleport`].
pub trait TeleportDriver: Send + Sync {
    fn inspect_queue<'a>(
        &'a self,
        thread_id: &'a str,
    ) -> BoxFuture<'a, Result<SourceQueueSnapshot, TeleportError>>;

    fn grace_shutdown<'a>(
        &'a self,
        thread_id: &'a str,
        grace_secs: u64,
    ) -> BoxFuture<'a, Result<GraceShutdownOutcome, TeleportError>>;

    fn transfer_workspace<'a>(
        &'a self,
        request: &'a TeleportRequest,
    ) -> BoxFuture<'a, Result<Option<String>, TeleportError>>;

    fn archive_source<'a>(&'a self, thread_id: &'a str)
    -> BoxFuture<'a, Result<(), TeleportError>>;

    fn unarchive_source<'a>(
        &'a self,
        thread_id: &'a str,
    ) -> BoxFuture<'a, Result<(), TeleportError>>;

    fn dispatch_destination<'a>(
        &'a self,
        request: &'a TeleportRequest,
        dispatch_request_id: &'a str,
        destination_worktree: Option<&'a str>,
    ) -> BoxFuture<'a, DispatchResult>;
}

/// Terminal return value of [`run_teleport`] when the request passed preflight and dispatched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum TeleportExecutionOutcome {
    Completed(TeleportRecord),
    ReconciliationRequired(TeleportRecord),
}

/// Executes the full confirmation-gated, queue-checked, split-brain-guarded workspace teleport.
pub async fn run_teleport(
    ledger: &TeleportLedger,
    driver: &dyn TeleportDriver,
    request: TeleportRequest,
    now_ms: u64,
) -> Result<TeleportExecutionOutcome, TeleportError> {
    // 0. Serialize concurrent teleports for the same (ledger, thread_id).
    let _active =
        ActiveTeleportGuard::try_acquire(ledger.path_for(&request.thread_id), &request.thread_id)?;

    // 1. Fail-closed split-brain guard BEFORE any state mutation.
    ledger.guard_source_execution(&request.thread_id)?;

    // 2. Fail-closed confirmation and request bounds check.
    request.validate()?;

    // 3. Queue guard BEFORE stopping any turn or subagent.
    let initial_queue = driver.inspect_queue(&request.thread_id).await?;
    initial_queue.validate_ready_for_teleport()?;

    let dispatch_request_id = format!("teleport-dispatch-{}", request.teleport_id);
    let mut record = TeleportRecord {
        teleport_id: request.teleport_id.clone(),
        thread_id: request.thread_id.clone(),
        source_node_id: request.source_node_id.clone(),
        target_node_id: request.target_node_id.clone(),
        dispatch_request_id: dispatch_request_id.clone(),
        phase: TeleportPhase::Preflight,
        source_archived: false,
        auto_resume_prohibited: false,
        continue_with: request
            .continue_with
            .as_ref()
            .map(|note| note.as_str().to_owned()),
        destination_thread_id: None,
        destination_worktree: None,
        grace_shutdown: None,
        reconciliation: None,
        last_error: None,
        updated_at_ms: now_ms,
    };
    ledger.save(&record)?;

    // 4. Gracefully drain active turn and running subagents if busy.
    if initial_queue.needs_grace_shutdown() {
        record.phase = TeleportPhase::GraceShuttingDown;
        ledger.save(&record)?;
        let shutdown = driver
            .grace_shutdown(&request.thread_id, request.grace_shutdown_secs)
            .await?;
        record.grace_shutdown = Some(shutdown.clone());
        if !shutdown.quiesced {
            record.phase = TeleportPhase::AbortedBeforeDispatch;
            let detail = format!(
                "Active turn or {} subagent(s) did not settle within {}s grace window.",
                initial_queue.running_subagents, request.grace_shutdown_secs
            );
            record.last_error = Some(redact_detail(&detail));
            ledger.save(&record)?;
            return Err(TeleportError::new(
                TeleportRefusal::GraceShutdownTimedOut,
                detail,
            ));
        }
        // Re-check queue after grace shutdown to prevent TOCTOU loss of newly queued input.
        let post_shutdown_queue = driver.inspect_queue(&request.thread_id).await?;
        if let Err(err) = post_shutdown_queue.validate_ready_for_teleport() {
            record.phase = TeleportPhase::AbortedBeforeDispatch;
            record.last_error = Some(redact_detail(&err.detail));
            ledger.save(&record)?;
            return Err(err);
        }
    }

    // 5. Package and transfer workspace state.
    record.phase = TeleportPhase::Transferring;
    ledger.save(&record)?;
    let destination_worktree = match driver.transfer_workspace(&request).await {
        Ok(worktree) => worktree,
        Err(err) => {
            record.phase = TeleportPhase::AbortedBeforeDispatch;
            record.last_error = Some(redact_detail(&err.detail));
            ledger.save(&record)?;
            return Err(err);
        }
    };
    record.destination_worktree = destination_worktree.clone();

    // 5b. Re-check queue right before archiving and dispatching so messages queued during transfer
    // are never silently abandoned.
    let pre_dispatch_queue = driver.inspect_queue(&request.thread_id).await?;
    if let Err(err) = pre_dispatch_queue.validate_ready_for_teleport() {
        record.phase = TeleportPhase::AbortedBeforeDispatch;
        record.last_error = Some(redact_detail(&err.detail));
        ledger.save(&record)?;
        return Err(err);
    }

    // 6. Quiesce and archive source thread BEFORE dispatching to destination.
    if let Err(err) = driver.archive_source(&request.thread_id).await {
        record.phase = TeleportPhase::AbortedBeforeDispatch;
        record.last_error = Some(redact_detail(&err.detail));
        ledger.save(&record)?;
        return Err(err);
    }
    record.phase = TeleportPhase::SourceQuiesced;
    record.source_archived = true;
    ledger.save(&record)?;

    // Arm the durable split-brain guard BEFORE sending the destination start RPC so even a crash
    // mid-flight leaves auto-resume prohibited.
    record.phase = TeleportPhase::Dispatched;
    record.auto_resume_prohibited = true;
    ledger.save(&record)?;

    // 7. Dispatch continuation with `--continue-with` notes to destination host.
    match driver
        .dispatch_destination(
            &request,
            &dispatch_request_id,
            destination_worktree.as_deref(),
        )
        .await
    {
        DispatchResult::Started {
            destination_thread_id,
            destination_worktree: confirmed_wt,
        } => {
            record.phase = TeleportPhase::Completed;
            record.destination_thread_id = Some(destination_thread_id);
            if confirmed_wt.is_some() {
                record.destination_worktree = confirmed_wt;
            }
            record.source_archived = true;
            record.auto_resume_prohibited = true;
            record.reconciliation = None;
            ledger.save(&record)?;
            Ok(TeleportExecutionOutcome::Completed(record))
        }
        DispatchResult::RefusedBeforeStart { reason } => {
            let unarchive_res = driver.unarchive_source(&request.thread_id).await;
            record.phase = TeleportPhase::AbortedBeforeDispatch;
            record.auto_resume_prohibited = false;
            record.source_archived = unarchive_res.is_err();
            let full_reason = match unarchive_res {
                Ok(()) => redact_detail(&reason),
                Err(unarchive_err) => redact_detail(&format!(
                    "{reason} (source thread remained archived: {})",
                    unarchive_err.detail
                )),
            };
            record.last_error = Some(full_reason.clone());
            ledger.save(&record)?;
            Err(TeleportError::new(
                TeleportRefusal::DestinationRefused,
                full_reason,
            ))
        }
        DispatchResult::Unknown { reason } => {
            // Fail-closed split-brain guard: NEVER unarchive, auto-resume, or restart source!
            let redacted_reason = redact_detail(&reason);
            let reconciliation = ReconciliationState {
                teleport_id: record.teleport_id.clone(),
                thread_id: record.thread_id.clone(),
                source_node_id: record.source_node_id.clone(),
                target_node_id: record.target_node_id.clone(),
                dispatch_request_id: dispatch_request_id.clone(),
                source_archived: true,
                auto_resume_prohibited: true,
                reason: redacted_reason.clone(),
                steps: vec![
                    format!(
                        "Inspect destination host `{}` for a continuation thread created by request `{dispatch_request_id}`.",
                        record.target_node_id
                    ),
                    "Do NOT unarchive or restart execution on the source host until destination state is confirmed."
                        .to_owned(),
                    "Reconcile explicitly as ConfirmedAtDestination (keep source archived) or VerifiedAbsentAtDestination (after closing any open host move and verifying nothing started on target)."
                        .to_owned(),
                ],
            };
            record.phase = TeleportPhase::UnknownOutcomeReconciliationRequired;
            record.source_archived = true;
            record.auto_resume_prohibited = true;
            record.reconciliation = Some(reconciliation);
            record.last_error = Some(redacted_reason);
            ledger.save(&record)?;
            Ok(TeleportExecutionOutcome::ReconciliationRequired(record))
        }
    }
}

#[cfg(test)]
#[path = "teleport_tests.rs"]
mod tests;
