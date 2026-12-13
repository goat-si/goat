//! Half-open command handle tracking and durable-journal reconciliation across reconnect/restart.
//!
//! [PendingCommandRegistry] tracks unanswered command handles by `command_id` and
//! `connection_epoch`. On socket drop, reconnect, host restart, timeout, or thread cancellation,
//! it reconciles matching pending handles against a durable [ExecutionJournal]:
//!
//! - Commands proven completed in the journal recover their recorded result.
//! - Commands proven failed after execution settle as [CommandSettlement::FailedAfterExecution]
//!   (non-retryable).
//! - Undispatched commands explicitly proven not dispatched by the journal settle as
//!   [ToolInterruptState::NotExecuted] (safe for automatic retry).
//! - Orphaned dispatched commands, missing journal entries, and unreadable journals fail closed
//!   to [ToolInterruptState::UnknownExecutionState] (forbidding automatic retry).

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;

use goat2_contracts::{RunId, ThreadId};
use goat2_secret_redaction::redact_diagnostic;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::oneshot;

use crate::tool_assembler::{InterruptReason, ToolInterruptState};

/// Default maximum simultaneous unanswered commands held in memory.
pub const DEFAULT_MAX_PENDING_COMMANDS: usize = 4096;
/// Default number of most recently settled command ids remembered to reject replays.
pub const DEFAULT_MAX_SETTLED_TOMBSTONES: usize = 16_384;
/// Longest accepted `command_id` or `tool_name`, in bytes.
pub const MAX_COMMAND_ID_BYTES: usize = 1024;

/// Durable execution journal outcome for a single command id.
#[derive(Clone, PartialEq)]
pub enum JournalOutcome {
    /// Durable journal holds a committed completion payload for this command.
    Completed(Value),
    /// Durable journal records that execution ran and terminated with an error.
    FailedAfterExecution { reason: String },
    /// Healthy journal explicitly proves this command was never dispatched.
    ProvenNotDispatched,
    /// Journal records dispatch with no terminal outcome yet.
    DispatchedPending,
    /// No record exists in the journal (not proof of non-execution).
    NotFound,
    /// Journal could not be read or verified; callers must fail closed.
    Unavailable { reason: String },
}

impl fmt::Debug for JournalOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Completed(_) => f.write_str("Completed(<redacted>)"),
            Self::FailedAfterExecution { reason } => f
                .debug_struct("FailedAfterExecution")
                .field("reason", &redact_diagnostic(reason))
                .finish(),
            Self::ProvenNotDispatched => f.write_str("ProvenNotDispatched"),
            Self::DispatchedPending => f.write_str("DispatchedPending"),
            Self::NotFound => f.write_str("NotFound"),
            Self::Unavailable { reason } => f
                .debug_struct("Unavailable")
                .field("reason", &redact_diagnostic(reason))
                .finish(),
        }
    }
}

/// Read-only durable execution journal consulted when reconciling half-open command handles.
pub trait ExecutionJournal {
    fn lookup(&self, command_id: &str) -> JournalOutcome;
}

/// Simple in-memory [ExecutionJournal] implementation for tests and adapters.
#[derive(Default)]
pub struct InMemoryExecutionJournal {
    outcomes: HashMap<String, JournalOutcome>,
}

impl InMemoryExecutionJournal {
    pub fn insert(&mut self, command_id: impl Into<String>, outcome: JournalOutcome) {
        self.outcomes.insert(command_id.into(), outcome);
    }
}

impl ExecutionJournal for InMemoryExecutionJournal {
    fn lookup(&self, command_id: &str) -> JournalOutcome {
        self.outcomes
            .get(command_id)
            .cloned()
            .unwrap_or(JournalOutcome::NotFound)
    }
}

/// Serializable metadata describing a tracked pending command handle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingCommandRecord {
    pub command_id: String,
    pub thread_id: Option<ThreadId>,
    pub run_id: Option<RunId>,
    pub tool_name: Option<String>,
    pub connection_epoch: u64,
    pub dispatched: bool,
    pub registered_at_ms: i64,
    pub dispatched_at_ms: Option<i64>,
}

/// Serializable restart snapshot of [PendingCommandRegistry].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingCommandSnapshot {
    pub highest_dropped_epoch: Option<u64>,
    pub entries: Vec<PendingCommandRecord>,
}

/// Final settlement delivered to the waiter of a pending command handle.
#[derive(Clone, PartialEq)]
pub enum CommandSettlement {
    /// Completed normally over the active transport matching `connection_epoch`.
    Completed { command_id: String, result: Value },
    /// Recovered a committed completion result from the durable execution journal.
    RecoveredFromJournal { command_id: String, result: Value },
    /// Journal confirmed execution ran and failed; auto-retry is forbidden.
    FailedAfterExecution { command_id: String, reason: String },
    /// Unanswered command settled via 2-way interruption triage.
    Interrupted {
        command_id: String,
        state: ToolInterruptState,
        reason: InterruptReason,
    },
}

impl CommandSettlement {
    /// Whether the host may resend this command on its own: proven not executed, and not
    /// stopped by the user.
    pub const fn can_auto_retry(&self) -> bool {
        match self {
            Self::Interrupted { state, reason, .. } => {
                state.is_proven_not_executed() && !matches!(reason, InterruptReason::UserCancel)
            }
            _ => false,
        }
    }
}

impl fmt::Debug for CommandSettlement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Completed { command_id, .. } => f
                .debug_struct("Completed")
                .field("command_id", command_id)
                .field("result", &"<redacted>")
                .finish(),
            Self::RecoveredFromJournal { command_id, .. } => f
                .debug_struct("RecoveredFromJournal")
                .field("command_id", command_id)
                .field("result", &"<redacted>")
                .finish(),
            Self::FailedAfterExecution { command_id, reason } => f
                .debug_struct("FailedAfterExecution")
                .field("command_id", command_id)
                .field("reason", reason)
                .finish(),
            Self::Interrupted {
                command_id,
                state,
                reason,
            } => f
                .debug_struct("Interrupted")
                .field("command_id", command_id)
                .field("state", state)
                .field("reason", reason)
                .finish(),
        }
    }
}

/// A command whose committed result was recovered from the durable journal.
#[derive(Clone, PartialEq)]
pub struct RecoveredCommand {
    pub command_id: String,
    pub thread_id: Option<ThreadId>,
    pub run_id: Option<RunId>,
    pub result: Value,
}

impl fmt::Debug for RecoveredCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RecoveredCommand")
            .field("command_id", &self.command_id)
            .field("thread_id", &self.thread_id)
            .field("run_id", &self.run_id)
            .field("result", &"<redacted>")
            .finish()
    }
}

/// A command whose post-execution failure was recorded in the durable journal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailedCommand {
    pub command_id: String,
    pub thread_id: Option<ThreadId>,
    pub run_id: Option<RunId>,
    pub reason: String,
}

/// A command settled through 2-way interruption triage during reconciliation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriagedCommand {
    pub command_id: String,
    pub thread_id: Option<ThreadId>,
    pub run_id: Option<RunId>,
    pub state: ToolInterruptState,
    pub reason: InterruptReason,
    pub reconciled_at_ms: i64,
}

/// Deterministic reconciliation summary for a reconnect, restart, cancel, or timeout pass.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ReconciliationReport {
    pub recovered_completed: Vec<RecoveredCommand>,
    pub failed_after_execution: Vec<FailedCommand>,
    pub not_executed: Vec<TriagedCommand>,
    pub unknown_execution_state: Vec<TriagedCommand>,
}

/// Capacity configuration for [PendingCommandRegistry].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingCommandRegistryConfig {
    /// Maximum unanswered commands held at once; `register` fails closed beyond it.
    pub max_pending: usize,
    /// Replay window: the most recently settled command ids rejected on re-registration.
    /// The oldest id is forgotten first, so a long-lived registry never stops accepting work.
    /// Values below 1 are treated as 1.
    pub max_settled_tombstones: usize,
}

impl Default for PendingCommandRegistryConfig {
    fn default() -> Self {
        Self {
            max_pending: DEFAULT_MAX_PENDING_COMMANDS,
            max_settled_tombstones: DEFAULT_MAX_SETTLED_TOMBSTONES,
        }
    }
}

/// Errors returned by [PendingCommandRegistry].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PendingCommandError {
    #[error("invalid command_id: must be non-empty, at most 1024 bytes, without NUL bytes")]
    InvalidCommandId,
    #[error("invalid tool_name: must be non-empty, at most 1024 bytes, without NUL bytes")]
    InvalidToolName,
    #[error("invalid timestamp: {0}")]
    InvalidTimestamp(&'static str),
    #[error("inconsistent dispatch metadata on command `{command_id}`")]
    InconsistentDispatchState { command_id: String },
    #[error("duplicate command_id `{command_id}`")]
    DuplicateCommandId { command_id: String },
    #[error("unknown command_id `{command_id}`")]
    UnknownCommand { command_id: String },
    #[error("command `{command_id}` is already settled")]
    AlreadySettled { command_id: String },
    #[error("command `{command_id}` was already marked dispatched")]
    AlreadyDispatched { command_id: String },
    #[error("command `{command_id}` has not been marked dispatched")]
    NotDispatched { command_id: String },
    #[error(
        "stale connection epoch {actual} (highest dropped epoch: {dropped:?}, expected: {expected:?})"
    )]
    StaleConnectionEpoch {
        actual: u64,
        dropped: Option<u64>,
        expected: Option<u64>,
    },
    #[error("pending command capacity ({limit}) exceeded")]
    PendingLimitExceeded { limit: usize },
}

struct PendingSlot {
    record: PendingCommandRecord,
    waiter: Option<oneshot::Sender<CommandSettlement>>,
}

/// Registry of unanswered command handles fenced by connection epoch and reconciled against
/// a durable [ExecutionJournal] on reconnect, restart, cancel, or timeout.
pub struct PendingCommandRegistry {
    config: PendingCommandRegistryConfig,
    pending: HashMap<String, PendingSlot>,
    settled_tombstones: HashSet<String>,
    settled_order: VecDeque<String>,
    highest_dropped_epoch: Option<u64>,
}

impl Default for PendingCommandRegistry {
    fn default() -> Self {
        Self::new(PendingCommandRegistryConfig::default())
    }
}

impl fmt::Debug for PendingCommandRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingCommandRegistry")
            .field("pending", &self.pending.len())
            .field("settled_tombstones", &self.settled_tombstones.len())
            .field("highest_dropped_epoch", &self.highest_dropped_epoch)
            .finish()
    }
}

impl PendingCommandRegistry {
    pub fn new(config: PendingCommandRegistryConfig) -> Self {
        Self {
            config,
            pending: HashMap::new(),
            settled_tombstones: HashSet::new(),
            settled_order: VecDeque::new(),
            highest_dropped_epoch: None,
        }
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    pub fn highest_dropped_epoch(&self) -> Option<u64> {
        self.highest_dropped_epoch
    }

    /// Registers a pending command handle and returns a oneshot receiver for its settlement.
    pub fn register(
        &mut self,
        record: PendingCommandRecord,
    ) -> Result<oneshot::Receiver<CommandSettlement>, PendingCommandError> {
        validate_record(&record)?;
        self.ensure_epoch_not_dropped(record.connection_epoch)?;
        if self.pending.contains_key(&record.command_id)
            || self.settled_tombstones.contains(&record.command_id)
        {
            return Err(PendingCommandError::DuplicateCommandId {
                command_id: record.command_id,
            });
        }
        if self.pending.len() >= self.config.max_pending {
            return Err(PendingCommandError::PendingLimitExceeded {
                limit: self.config.max_pending,
            });
        }

        let (tx, rx) = oneshot::channel();
        self.pending.insert(
            record.command_id.clone(),
            PendingSlot {
                record,
                waiter: Some(tx),
            },
        );
        Ok(rx)
    }

    /// Transitions a registered command to `dispatched = true` on its active connection epoch.
    ///
    /// Call this, and write the journal's dispatch intent, before the command is sent; if it
    /// fails, do not send. `NotExecuted` is only sound when nothing is sent unmarked.
    pub fn mark_dispatched(
        &mut self,
        command_id: &str,
        connection_epoch: u64,
        dispatched_at_ms: i64,
    ) -> Result<(), PendingCommandError> {
        if dispatched_at_ms < 0 {
            return Err(PendingCommandError::InvalidTimestamp(
                "dispatched_at_ms must be non-negative",
            ));
        }
        self.ensure_epoch_not_dropped(connection_epoch)?;
        if self.settled_tombstones.contains(command_id) {
            return Err(PendingCommandError::AlreadySettled {
                command_id: command_id.to_owned(),
            });
        }
        let Some(slot) = self.pending.get_mut(command_id) else {
            return Err(PendingCommandError::UnknownCommand {
                command_id: command_id.to_owned(),
            });
        };
        if slot.record.connection_epoch != connection_epoch {
            return Err(PendingCommandError::StaleConnectionEpoch {
                actual: connection_epoch,
                dropped: self.highest_dropped_epoch,
                expected: Some(slot.record.connection_epoch),
            });
        }
        if slot.record.dispatched {
            return Err(PendingCommandError::AlreadyDispatched {
                command_id: command_id.to_owned(),
            });
        }
        slot.record.dispatched = true;
        slot.record.dispatched_at_ms = Some(dispatched_at_ms);
        Ok(())
    }

    /// Completes a dispatched command from a live transport frame matching its connection epoch.
    pub fn complete_from_transport(
        &mut self,
        command_id: &str,
        connection_epoch: u64,
        result: Value,
    ) -> Result<(), PendingCommandError> {
        self.ensure_epoch_not_dropped(connection_epoch)?;
        if self.settled_tombstones.contains(command_id) {
            return Err(PendingCommandError::AlreadySettled {
                command_id: command_id.to_owned(),
            });
        }
        let Some(slot) = self.pending.get(command_id) else {
            return Err(PendingCommandError::UnknownCommand {
                command_id: command_id.to_owned(),
            });
        };
        if slot.record.connection_epoch != connection_epoch {
            return Err(PendingCommandError::StaleConnectionEpoch {
                actual: connection_epoch,
                dropped: self.highest_dropped_epoch,
                expected: Some(slot.record.connection_epoch),
            });
        }
        if !slot.record.dispatched {
            return Err(PendingCommandError::NotDispatched {
                command_id: command_id.to_owned(),
            });
        }

        if let Some(mut slot) = self.pending.remove(command_id) {
            self.remember_settled(command_id.to_owned());
            if let Some(waiter) = slot.waiter.take() {
                let _ = waiter.send(CommandSettlement::Completed {
                    command_id: command_id.to_owned(),
                    result,
                });
            }
        }
        Ok(())
    }

    /// Reconciles pending commands for dropped connection epoch(s) against the durable journal.
    ///
    /// When `dropped_epoch` is `Some(epoch)`, every pending entry with `connection_epoch <= epoch`
    /// is reconciled and `highest_dropped_epoch` advances monotonically to fence late frames.
    /// When `None`, every pending entry is reconciled.
    pub fn reconcile_on_reconnect(
        &mut self,
        dropped_epoch: Option<u64>,
        journal: &dyn ExecutionJournal,
        reconciled_at_ms: i64,
    ) -> ReconciliationReport {
        if let Some(epoch) = dropped_epoch {
            self.advance_dropped_epoch(epoch);
        }
        let keys = self.matching_keys(|record| {
            dropped_epoch.is_none_or(|dropped| record.connection_epoch <= dropped)
        });
        if dropped_epoch.is_none()
            && let Some(max_epoch) = keys
                .iter()
                .filter_map(|k| self.pending.get(k).map(|s| s.record.connection_epoch))
                .max()
        {
            self.advance_dropped_epoch(max_epoch);
        }
        self.reconcile_keys(
            keys,
            InterruptReason::TransportDrop,
            journal,
            reconciled_at_ms,
        )
    }

    /// Reconciles every restored pending command after a host restart against the durable journal.
    pub fn reconcile_on_restart(
        &mut self,
        journal: &dyn ExecutionJournal,
        reconciled_at_ms: i64,
    ) -> ReconciliationReport {
        let keys = self.matching_keys(|_| true);
        if let Some(max_epoch) = keys
            .iter()
            .filter_map(|k| self.pending.get(k).map(|s| s.record.connection_epoch))
            .max()
        {
            self.advance_dropped_epoch(max_epoch);
        }
        self.reconcile_keys(
            keys,
            InterruptReason::ProcessCrash,
            journal,
            reconciled_at_ms,
        )
    }

    /// Reconciles all pending commands belonging to `thread_id` on user stop/clear.
    pub fn cancel_for_thread(
        &mut self,
        thread_id: &ThreadId,
        journal: &dyn ExecutionJournal,
        cancelled_at_ms: i64,
    ) -> ReconciliationReport {
        let keys = self.matching_keys(|record| record.thread_id.as_ref() == Some(thread_id));
        self.reconcile_keys(keys, InterruptReason::UserCancel, journal, cancelled_at_ms)
    }

    /// Reconciles pending commands registered strictly before `cutoff_ms` (half-open timeout).
    pub fn reconcile_stale_before(
        &mut self,
        cutoff_ms: i64,
        journal: &dyn ExecutionJournal,
        reconciled_at_ms: i64,
    ) -> ReconciliationReport {
        let keys = self.matching_keys(|record| record.registered_at_ms < cutoff_ms);
        self.reconcile_keys(keys, InterruptReason::Timeout, journal, reconciled_at_ms)
    }

    /// Produces a deterministic serializable snapshot for restart persistence.
    ///
    /// The snapshot holds pending commands and the dropped-epoch fence, not the replay window.
    /// Persist it after every reconcile and before acting on the report, so a command settled
    /// as `NotExecuted` and retried is not reconciled again after a crash.
    pub fn snapshot(&self) -> PendingCommandSnapshot {
        let mut entries: Vec<PendingCommandRecord> = self
            .pending
            .values()
            .map(|slot| slot.record.clone())
            .collect();
        entries.sort_by(|a, b| {
            a.registered_at_ms
                .cmp(&b.registered_at_ms)
                .then_with(|| a.command_id.cmp(&b.command_id))
        });
        PendingCommandSnapshot {
            highest_dropped_epoch: self.highest_dropped_epoch,
            entries,
        }
    }

    /// Atomically validates and restores a persisted snapshot (no partial mutation on error).
    pub fn restore_snapshot(
        &mut self,
        snapshot: PendingCommandSnapshot,
    ) -> Result<(), PendingCommandError> {
        let next_pending = self
            .pending
            .len()
            .checked_add(snapshot.entries.len())
            .ok_or(PendingCommandError::PendingLimitExceeded {
                limit: self.config.max_pending,
            })?;
        if next_pending > self.config.max_pending {
            return Err(PendingCommandError::PendingLimitExceeded {
                limit: self.config.max_pending,
            });
        }

        let merged_dropped = match (self.highest_dropped_epoch, snapshot.highest_dropped_epoch) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
        // The restored fence must not cut off commands already live in this registry.
        if let Some(dropped) = merged_dropped
            && let Some(live) = self
                .pending
                .values()
                .map(|slot| slot.record.connection_epoch)
                .filter(|epoch| *epoch <= dropped)
                .min()
        {
            return Err(PendingCommandError::StaleConnectionEpoch {
                actual: live,
                dropped: merged_dropped,
                expected: None,
            });
        }

        let mut incoming_ids = HashSet::with_capacity(snapshot.entries.len());
        for record in &snapshot.entries {
            validate_record(record)?;
            if merged_dropped.is_some_and(|dropped| record.connection_epoch <= dropped) {
                return Err(PendingCommandError::StaleConnectionEpoch {
                    actual: record.connection_epoch,
                    dropped: merged_dropped,
                    expected: None,
                });
            }
            if self.pending.contains_key(&record.command_id)
                || self.settled_tombstones.contains(&record.command_id)
                || !incoming_ids.insert(record.command_id.as_str())
            {
                return Err(PendingCommandError::DuplicateCommandId {
                    command_id: record.command_id.clone(),
                });
            }
        }

        // All checks passed; commit atomically.
        self.highest_dropped_epoch = merged_dropped;
        for record in snapshot.entries {
            self.pending.insert(
                record.command_id.clone(),
                PendingSlot {
                    record,
                    waiter: None,
                },
            );
        }
        Ok(())
    }

    fn ensure_epoch_not_dropped(&self, epoch: u64) -> Result<(), PendingCommandError> {
        if let Some(dropped) = self.highest_dropped_epoch
            && epoch <= dropped
        {
            return Err(PendingCommandError::StaleConnectionEpoch {
                actual: epoch,
                dropped: Some(dropped),
                expected: None,
            });
        }
        Ok(())
    }

    fn advance_dropped_epoch(&mut self, epoch: u64) {
        self.highest_dropped_epoch = Some(
            self.highest_dropped_epoch
                .map_or(epoch, |current| current.max(epoch)),
        );
    }

    /// Records a settled id in the bounded replay window, forgetting the oldest beyond the cap.
    fn remember_settled(&mut self, command_id: String) {
        if !self.settled_tombstones.insert(command_id.clone()) {
            return;
        }
        self.settled_order.push_back(command_id);
        while self.settled_order.len() > self.config.max_settled_tombstones.max(1) {
            if let Some(oldest) = self.settled_order.pop_front() {
                self.settled_tombstones.remove(&oldest);
            }
        }
    }

    fn matching_keys(&self, predicate: impl Fn(&PendingCommandRecord) -> bool) -> Vec<String> {
        let mut matched: Vec<(i64, String)> = self
            .pending
            .iter()
            .filter(|(_, slot)| predicate(&slot.record))
            .map(|(id, slot)| (slot.record.registered_at_ms, id.clone()))
            .collect();
        matched.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        matched.into_iter().map(|(_, id)| id).collect()
    }

    fn reconcile_keys(
        &mut self,
        keys: Vec<String>,
        reason: InterruptReason,
        journal: &dyn ExecutionJournal,
        reconciled_at_ms: i64,
    ) -> ReconciliationReport {
        let mut report = ReconciliationReport::default();

        for command_id in keys {
            let Some(mut slot) = self.pending.remove(&command_id) else {
                continue;
            };
            self.remember_settled(command_id.clone());

            match journal.lookup(&command_id) {
                JournalOutcome::Completed(result) => {
                    if let Some(waiter) = slot.waiter.take() {
                        let _ = waiter.send(CommandSettlement::RecoveredFromJournal {
                            command_id: command_id.clone(),
                            result: result.clone(),
                        });
                    }
                    report.recovered_completed.push(RecoveredCommand {
                        command_id,
                        thread_id: slot.record.thread_id,
                        run_id: slot.record.run_id,
                        result,
                    });
                }
                JournalOutcome::FailedAfterExecution {
                    reason: failure_reason,
                } => {
                    // Journal reasons can carry tool error text; redact before it is reported.
                    let failure_reason = redact_diagnostic(&failure_reason);
                    if let Some(waiter) = slot.waiter.take() {
                        let _ = waiter.send(CommandSettlement::FailedAfterExecution {
                            command_id: command_id.clone(),
                            reason: failure_reason.clone(),
                        });
                    }
                    report.failed_after_execution.push(FailedCommand {
                        command_id,
                        thread_id: slot.record.thread_id,
                        run_id: slot.record.run_id,
                        reason: failure_reason,
                    });
                }
                JournalOutcome::ProvenNotDispatched if !slot.record.dispatched => {
                    let state = ToolInterruptState::NotExecuted;
                    if let Some(waiter) = slot.waiter.take() {
                        let _ = waiter.send(CommandSettlement::Interrupted {
                            command_id: command_id.clone(),
                            state,
                            reason,
                        });
                    }
                    report.not_executed.push(TriagedCommand {
                        command_id,
                        thread_id: slot.record.thread_id,
                        run_id: slot.record.run_id,
                        state,
                        reason,
                        reconciled_at_ms,
                    });
                }
                JournalOutcome::ProvenNotDispatched
                | JournalOutcome::DispatchedPending
                | JournalOutcome::NotFound
                | JournalOutcome::Unavailable { .. } => {
                    // Fail closed: dispatched entries or unverifiable journal states forbid auto-retry.
                    let state = ToolInterruptState::UnknownExecutionState;
                    if let Some(waiter) = slot.waiter.take() {
                        let _ = waiter.send(CommandSettlement::Interrupted {
                            command_id: command_id.clone(),
                            state,
                            reason,
                        });
                    }
                    report.unknown_execution_state.push(TriagedCommand {
                        command_id,
                        thread_id: slot.record.thread_id,
                        run_id: slot.record.run_id,
                        state,
                        reason,
                        reconciled_at_ms,
                    });
                }
            }
        }

        report
    }
}

fn validate_record(record: &PendingCommandRecord) -> Result<(), PendingCommandError> {
    if !valid_identifier(&record.command_id) {
        return Err(PendingCommandError::InvalidCommandId);
    }
    if let Some(tool_name) = &record.tool_name
        && !valid_identifier(tool_name)
    {
        return Err(PendingCommandError::InvalidToolName);
    }
    if record.registered_at_ms < 0 {
        return Err(PendingCommandError::InvalidTimestamp(
            "registered_at_ms must be non-negative",
        ));
    }
    if let Some(dispatched_at) = record.dispatched_at_ms
        && dispatched_at < 0
    {
        return Err(PendingCommandError::InvalidTimestamp(
            "dispatched_at_ms must be non-negative",
        ));
    }
    if record.dispatched != record.dispatched_at_ms.is_some() {
        return Err(PendingCommandError::InconsistentDispatchState {
            command_id: record.command_id.clone(),
        });
    }
    Ok(())
}

fn valid_identifier(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= MAX_COMMAND_ID_BYTES && !value.contains('\0')
}
