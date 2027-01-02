//! Core workspace teleport state model: confirmation gate, queue readiness validation,
//! `--continue-with` handoff notes, per-thread in-flight serialization, atomic durable ledger,
//! and fail-closed split-brain guard.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

use goat2_contracts::{MachineRef, ThreadId, ThreadOffloadPhase};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Maximum UTF-8 byte length of a `--continue-with` handoff note.
pub const MAX_CONTINUE_WITH_BYTES: usize = 16 * 1024;
/// Default grace/poll window per phase in seconds.
pub const DEFAULT_GRACE_SHUTDOWN_SECS: u64 = 60;
/// Minimum allowed grace window in seconds.
pub const MIN_GRACE_SHUTDOWN_SECS: u64 = 1;
/// Maximum allowed grace window in seconds.
pub const MAX_GRACE_SHUTDOWN_SECS: u64 = 300;

/// Process-wide serialization of in-flight teleports per lock path, paired with an OS file lock
/// so separate CLI processes also serialize cleanly without leaving stale locks on crash.
static ACTIVE_TELEPORTS: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Mutex::default);

/// RAII cross-process lock preventing concurrent teleport operations for the same thread.
#[derive(Debug)]
pub struct ActiveTeleportGuard {
    key: PathBuf,
    _file: File,
}

impl Drop for ActiveTeleportGuard {
    fn drop(&mut self) {
        ACTIVE_TELEPORTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.key);
    }
}

/// Read-only snapshot of the host's persisted offload move at
/// `<data_dir>/offload/<sha256_16(thread_id)>/move.json`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostOffloadMoveSnapshot {
    #[serde(default)]
    pub requests: Vec<String>,
    pub target: MachineRef,
    pub phase: ThreadOffloadPhase,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub new_thread_id: Option<ThreadId>,
}

impl HostOffloadMoveSnapshot {
    pub fn is_open(&self) -> bool {
        !matches!(
            self.phase,
            ThreadOffloadPhase::Moved | ThreadOffloadPhase::Failed | ThreadOffloadPhase::Abandoned
        )
    }

    pub fn matches_request(&self, request_id: &str) -> bool {
        self.requests.iter().any(|known| known == request_id)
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
    /// Source execution is blocked until an unknown destination outcome is explicitly reconciled.
    SplitBrainGuardActive,
    /// The `--continue-with` handoff note is empty, malformed, or exceeds size limits.
    InvalidContinueWith,
    /// One or more required teleport identifiers or bounds are invalid.
    InvalidRequest,
    /// Local durable ledger state could not be read or written safely.
    PersistenceFailed,
}

impl TeleportRefusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::Unconfirmed => "teleport_unconfirmed",
            Self::QueuedMessagesPending => "queued_messages_pending",
            Self::SplitBrainGuardActive => "split_brain_guard_active",
            Self::InvalidContinueWith => "invalid_continue_with",
            Self::InvalidRequest => "invalid_teleport_request",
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

/// Snapshot of source thread queue state checked fail-closed before teleport.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceQueueSnapshot {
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
    /// Refuses teleport fail-closed whenever queued or held messages sit waiting in queue.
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

fn valid_id(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty() && trimmed.len() <= 256 && !trimmed.chars().any(char::is_control)
}

/// Lifecycle phase of a durable workspace teleport record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeleportPhase {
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

/// Operator resolution of a teleport split-brain guard record.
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
    #[serde(default)]
    pub continue_with_delivered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_worktree: Option<String>,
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

    pub fn has_pending_continue_with(&self) -> bool {
        self.continue_with.is_some() && !self.continue_with_delivered
    }
}

fn thread_hash(thread_id: &str) -> String {
    Sha256::digest(thread_id.as_bytes())
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Atomic on-disk ledger storing per-thread teleport state under `<data_dir>/teleport/`.
#[derive(Debug, Clone)]
pub struct TeleportLedger {
    data_dir: PathBuf,
    dir: PathBuf,
}

impl TeleportLedger {
    pub fn open(data_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            dir: data_dir.join("teleport"),
        }
    }

    fn path_for(&self, thread_id: &str) -> PathBuf {
        self.dir.join(format!("{}.json", thread_hash(thread_id)))
    }

    fn lock_path_for(&self, thread_id: &str) -> PathBuf {
        self.dir.join(format!("{}.lock", thread_hash(thread_id)))
    }

    /// Location of the host's persisted offload record (`move.json`) for `thread_id`.
    pub fn host_offload_move_path(&self, thread_id: &str) -> PathBuf {
        self.data_dir
            .join("offload")
            .join(thread_hash(thread_id))
            .join("move.json")
    }

    /// Reads the host's persisted offload record read-only without starting or mutating any move.
    pub fn read_host_offload_move(
        &self,
        thread_id: &str,
    ) -> Result<Option<HostOffloadMoveSnapshot>, TeleportError> {
        let path = self.host_offload_move_path(thread_id);
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| {
                TeleportError::new(
                    TeleportRefusal::PersistenceFailed,
                    format!("host offload move record is unreadable: {e}"),
                )
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(TeleportError::new(
                TeleportRefusal::PersistenceFailed,
                format!("cannot read host offload move record: {e}"),
            )),
        }
    }

    /// Acquires an exclusive cross-process lock for `thread_id`, preventing concurrent teleport
    /// or reconciliation runs across threads and separate CLI processes.
    pub fn try_lock_in_flight(
        &self,
        thread_id: &str,
    ) -> Result<ActiveTeleportGuard, TeleportError> {
        std::fs::create_dir_all(&self.dir).map_err(|e| {
            TeleportError::new(
                TeleportRefusal::PersistenceFailed,
                format!("cannot create teleport ledger directory: {e}"),
            )
        })?;
        let key = self.lock_path_for(thread_id);
        let mut active = ACTIVE_TELEPORTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if active.contains(&key) {
            return Err(TeleportError::new(
                TeleportRefusal::SplitBrainGuardActive,
                format!("A workspace teleport is already in progress for thread `{thread_id}`."),
            ));
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&key)
            .map_err(|e| {
                TeleportError::new(
                    TeleportRefusal::PersistenceFailed,
                    format!("cannot open teleport lock file: {e}"),
                )
            })?;
        match file.try_lock() {
            Ok(()) => {
                active.insert(key.clone());
                Ok(ActiveTeleportGuard { key, _file: file })
            }
            Err(std::fs::TryLockError::WouldBlock) => Err(TeleportError::new(
                TeleportRefusal::SplitBrainGuardActive,
                format!("A workspace teleport is already in progress for thread `{thread_id}`."),
            )),
            Err(std::fs::TryLockError::Error(e)) => Err(TeleportError::new(
                TeleportRefusal::PersistenceFailed,
                format!("cannot lock teleport lock file: {e}"),
            )),
        }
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

    /// Persists `record` only if the existing on-disk record (if any) still matches `record.teleport_id`.
    pub fn save_if_teleport_id_matches(
        &self,
        record: &TeleportRecord,
    ) -> Result<(), TeleportError> {
        if let Some(existing) = self.load(&record.thread_id)?
            && existing.teleport_id != record.teleport_id
        {
            return Err(TeleportError::new(
                TeleportRefusal::SplitBrainGuardActive,
                format!(
                    "Refusing to overwrite teleport `{}` with stale update for `{}`.",
                    existing.teleport_id, record.teleport_id
                ),
            ));
        }
        self.save(record)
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
                TeleportPhase::AbortedBeforeDispatch => format!(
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
                // Reopening the local ledger unblocks execution without claiming the host unarchived it.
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
                // Reopening the local ledger unblocks execution without claiming the host unarchived it.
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

#[cfg(test)]
#[path = "teleport_tests.rs"]
mod tests;
