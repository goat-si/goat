//! Shared panic-contained, lock-safe wake-signal + pull-drain guard for `M1-H1` domain handles.
//!
//! Lock ordering invariant:
//! - Never hold `state` lock while acquiring `listener` lock or calling a foreign listener.
//! - Foreign `Arc<dyn MvpChangeListener>` values are always cloned out and dropped unlocked.
//! - Any panic inside a store mutation marks the slot permanently poisoned so callers receive
//!   `MvpDomainError::Poisoned` instead of observing half-mutated state.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use goat2_client_core::contracts::{CoreContractError, DEFAULT_DRAIN_BATCH_BYTES};
use goat2_client_core::domains::DomainError;
use goat2_client_core::domains::diff_read::DiffReadError;
use goat2_client_core::domains::files::FilesDomainError;
use goat2_client_core::domains::prs::PullRequestDomainError;
use goat2_client_core::domains::terminal::TerminalDomainError;

/// Minimum allowed byte budget for a single domain pull-drain batch.
pub const MIN_MVP_DRAIN_BATCH_BYTES: u64 = 64;
/// Maximum allowed byte budget for a single domain pull-drain batch (`4 MiB`).
pub const MAX_MVP_DRAIN_BATCH_BYTES: u64 = 4 * 1024 * 1024;

const SAFE_LISTENER_FAILURE_REASON: &str = "domain change listener callback failed";

/// Identifies which MVP domain store emitted a wake signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum MvpDomainKind {
    DiffRead,
    Terminal,
    Prs,
    Files,
}

/// Coalesced wake-up signal emitted at most once per pull-drain cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct MvpWakeSignal {
    pub domain: MvpDomainKind,
    pub revision: u64,
    pub pending_changes: u64,
}

/// Error returned by a foreign [`MvpChangeListener`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum MvpListenerError {
    #[error("domain listener failed: {reason}")]
    Failed { reason: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for MvpListenerError {
    fn from(_error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed {
            reason: SAFE_LISTENER_FAILURE_REASON.into(),
        }
    }
}

/// Foreign listener invoked once per drain cycle when a domain store queues new changes.
#[uniffi::export(with_foreign)]
pub trait MvpChangeListener: Send + Sync {
    /// Changes are queued: schedule `drain_changes` until `has_more` is false.
    fn on_domain_changes_available(&self, signal: MvpWakeSignal) -> Result<(), MvpListenerError>;
}

/// Unified FFI error surface returned by all four `M1-H1` domain store handles.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum MvpDomainError {
    #[error("invalid input for `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error("{entity} `{id}` was not found")]
    NotFound { entity: String, id: String },
    #[error("payload exceeded budget ({bytes} bytes, max {max_bytes})")]
    PayloadTooLarge { bytes: u64, max_bytes: u64 },
    #[error("terminal dimensions {cols}x{rows} are invalid")]
    InvalidDimensions { cols: u16, rows: u16 },
    #[error("terminal session `{session_id}` is closed")]
    SessionClosed { session_id: String },
    #[error(
        "stale reconnect generation for terminal `{session_id}` (current {current}, got {got})"
    )]
    StaleGeneration {
        session_id: String,
        current: u64,
        got: u64,
    },
    #[error("head SHA mismatch for pull request `{pr_id}`")]
    StaleHeadSha { pr_id: String },
    #[error("path `{path}` is outside the workspace boundary")]
    PathOutsideWorkspace { path: String },
    #[error("invalid line range {start_line}..={end_line}")]
    InvalidRange { start_line: u32, end_line: u32 },
    #[error("malformed unified diff: {reason}")]
    MalformedDiff { reason: String },
    #[error("a change listener is already subscribed")]
    ListenerAlreadySubscribed,
    #[error("domain operation failed: {reason}")]
    OperationFailed { reason: String },
    #[error("domain store handle was poisoned after an internal panic; rebuild and resync")]
    Poisoned,
}

impl From<DomainError> for MvpDomainError {
    fn from(err: DomainError) -> Self {
        match err {
            DomainError::InvalidInput { field, reason, .. } => Self::InvalidInput { field, reason },
            DomainError::OperationFailed { reason, .. } => Self::OperationFailed { reason },
            DomainError::Contract(contract) => match contract {
                CoreContractError::InvalidInput { field, reason } => {
                    Self::InvalidInput { field, reason }
                }
                CoreContractError::NotFound { entity, id } => Self::NotFound { entity, id },
                other => Self::OperationFailed {
                    reason: other.to_string(),
                },
            },
        }
    }
}

impl From<DiffReadError> for MvpDomainError {
    fn from(err: DiffReadError) -> Self {
        match err {
            DiffReadError::FileNotFound { path } => Self::NotFound {
                entity: "diff_file".into(),
                id: path,
            },
            DiffReadError::DiffTooLarge { bytes, max_bytes } => {
                Self::PayloadTooLarge { bytes, max_bytes }
            }
            DiffReadError::MalformedDiff { reason } => Self::MalformedDiff { reason },
            DiffReadError::Domain(domain) => domain.into(),
        }
    }
}

impl From<TerminalDomainError> for MvpDomainError {
    fn from(err: TerminalDomainError) -> Self {
        match err {
            TerminalDomainError::InvalidDimensions { cols, rows } => {
                Self::InvalidDimensions { cols, rows }
            }
            TerminalDomainError::SessionClosed { session_id } => Self::SessionClosed { session_id },
            TerminalDomainError::SessionNotFound { session_id } => Self::NotFound {
                entity: "terminal_session".into(),
                id: session_id,
            },
            TerminalDomainError::StaleGeneration {
                session_id,
                current,
                got,
            } => Self::StaleGeneration {
                session_id,
                current,
                got,
            },
            TerminalDomainError::Domain(domain) => domain.into(),
        }
    }
}

impl From<PullRequestDomainError> for MvpDomainError {
    fn from(err: PullRequestDomainError) -> Self {
        match err {
            PullRequestDomainError::NotFound { pr_id } => Self::NotFound {
                entity: "pull_request".into(),
                id: pr_id,
            },
            PullRequestDomainError::StaleHeadSha { pr_id } => Self::StaleHeadSha { pr_id },
            PullRequestDomainError::Domain(domain) => domain.into(),
        }
    }
}

impl From<FilesDomainError> for MvpDomainError {
    fn from(err: FilesDomainError) -> Self {
        match err {
            FilesDomainError::PathOutsideWorkspace { path } => Self::PathOutsideWorkspace { path },
            FilesDomainError::FileTooLarge { path: _, bytes } => Self::PayloadTooLarge {
                bytes,
                max_bytes: goat2_client_core::domains::files::DEFAULT_MAX_FILE_PREVIEW_BYTES,
            },
            FilesDomainError::FileNotFound { path } => Self::NotFound {
                entity: "file_preview".into(),
                id: path,
            },
            FilesDomainError::InvalidRange {
                start_line,
                end_line,
            } => Self::InvalidRange {
                start_line,
                end_line,
            },
            FilesDomainError::Domain(domain) => domain.into(),
        }
    }
}

struct StoreSlot<S> {
    store: S,
    wake_armed: bool,
    poisoned: bool,
}

#[derive(Default)]
struct ListenerSlot {
    next_id: u64,
    active: Option<(u64, Arc<dyn MvpChangeListener>)>,
}

/// Trait implemented by each pure domain store so [`GuardedStore`] can read revision/pending counts.
pub(crate) trait WakeableStore {
    fn revision(&self) -> u64;
    fn pending_changes(&self) -> u64;
}

pub(crate) struct GuardedStore<S> {
    domain: MvpDomainKind,
    state: Mutex<StoreSlot<S>>,
    listener: Mutex<ListenerSlot>,
    listener_failures: AtomicU64,
}

impl<S: WakeableStore> GuardedStore<S> {
    pub(crate) fn new(domain: MvpDomainKind, store: S) -> Self {
        Self {
            domain,
            state: Mutex::new(StoreSlot {
                store,
                wake_armed: true,
                poisoned: false,
            }),
            listener: Mutex::new(ListenerSlot::default()),
            listener_failures: AtomicU64::new(0),
        }
    }

    pub(crate) fn read<R>(
        &self,
        op: impl FnOnce(&S) -> Result<R, MvpDomainError>,
    ) -> Result<R, MvpDomainError> {
        let mut slot = self.lock_state()?;
        match catch_unwind(AssertUnwindSafe(|| op(&slot.store))) {
            Ok(result) => result,
            Err(_) => {
                slot.poisoned = true;
                Err(MvpDomainError::Poisoned)
            }
        }
    }

    pub(crate) fn mutate<R>(
        &self,
        op: impl FnOnce(&mut S) -> Result<R, MvpDomainError>,
    ) -> Result<R, MvpDomainError> {
        let (result, wake) = {
            let mut slot = self.lock_state()?;
            let res = match catch_unwind(AssertUnwindSafe(|| op(&mut slot.store))) {
                Ok(r) => r,
                Err(_) => {
                    slot.poisoned = true;
                    return Err(MvpDomainError::Poisoned);
                }
            };
            let signal = self.take_wake(&mut slot);
            (res, signal)
        };

        if let Some(signal) = wake {
            self.deliver_wake(signal)?;
        }
        result
    }

    pub(crate) fn drain<B>(
        &self,
        byte_budget: u64,
        op: impl FnOnce(&mut S, u64) -> B,
    ) -> Result<B, MvpDomainError> {
        let budget = resolve_drain_budget(byte_budget);
        let mut slot = self.lock_state()?;
        match catch_unwind(AssertUnwindSafe(|| op(&mut slot.store, budget))) {
            Ok(batch) => {
                slot.wake_armed = true;
                Ok(batch)
            }
            Err(_) => {
                slot.poisoned = true;
                Err(MvpDomainError::Poisoned)
            }
        }
    }

    pub(crate) fn subscribe(
        &self,
        listener: Arc<dyn MvpChangeListener>,
    ) -> Result<u64, MvpDomainError> {
        // Verify store is healthy before registering.
        let id = {
            let mut lslot = lock_listener(&self.listener);
            if lslot.active.is_some() {
                return Err(MvpDomainError::ListenerAlreadySubscribed);
            }
            lslot.next_id = lslot.next_id.saturating_add(1);
            let id = lslot.next_id;
            lslot.active = Some((id, listener));
            id
        };

        let pending_signal = match self.lock_state() {
            Ok(mut slot) => {
                // A newly subscribed listener has never been woken for currently pending changes.
                slot.wake_armed = true;
                self.take_wake(&mut slot)
            }
            Err(err) => {
                // Roll back listener registration if store was already poisoned.
                let dropped = {
                    let mut lslot = lock_listener(&self.listener);
                    if lslot.active.as_ref().is_some_and(|(cur, _)| *cur == id) {
                        lslot.active.take()
                    } else {
                        None
                    }
                };
                drop(dropped);
                return Err(err);
            }
        };

        if let Some(signal) = pending_signal {
            self.deliver_wake(signal)?;
        }
        Ok(id)
    }

    pub(crate) fn unsubscribe(&self, listener_id: u64) -> bool {
        let removed = {
            let mut lslot = lock_listener(&self.listener);
            if lslot
                .active
                .as_ref()
                .is_some_and(|(cur, _)| *cur == listener_id)
            {
                lslot.active.take()
            } else {
                None
            }
        };
        let was_present = removed.is_some();
        // Drop foreign Arc strictly outside all locks.
        drop(removed);
        if was_present && let Ok(mut slot) = self.lock_state() {
            slot.wake_armed = true;
        }
        was_present
    }

    pub(crate) fn listener_failures(&self) -> u64 {
        self.listener_failures.load(Ordering::Relaxed)
    }

    fn lock_state(&self) -> Result<MutexGuard<'_, StoreSlot<S>>, MvpDomainError> {
        let guard = self.state.lock().map_err(|_| MvpDomainError::Poisoned)?;
        if guard.poisoned {
            return Err(MvpDomainError::Poisoned);
        }
        Ok(guard)
    }

    fn take_wake(&self, slot: &mut StoreSlot<S>) -> Option<MvpWakeSignal> {
        let pending = slot.store.pending_changes();
        if pending == 0 || !slot.wake_armed {
            return None;
        }
        slot.wake_armed = false;
        Some(MvpWakeSignal {
            domain: self.domain,
            revision: slot.store.revision(),
            pending_changes: pending,
        })
    }

    fn deliver_wake(&self, signal: MvpWakeSignal) -> Result<(), MvpDomainError> {
        let listener = {
            let lslot = lock_listener(&self.listener);
            lslot.active.as_ref().map(|(_, l)| Arc::clone(l))
        };

        let delivered = match listener {
            None => false,
            Some(cb) => {
                let res = catch_unwind(AssertUnwindSafe(|| cb.on_domain_changes_available(signal)));
                drop(cb);
                match res {
                    Ok(Ok(())) => true,
                    Ok(Err(_)) | Err(_) => {
                        self.listener_failures.fetch_add(1, Ordering::Relaxed);
                        false
                    }
                }
            }
        };

        if !delivered {
            let mut slot = self.lock_state()?;
            slot.wake_armed = true;
        }
        Ok(())
    }
}

fn lock_listener(mutex: &Mutex<ListenerSlot>) -> MutexGuard<'_, ListenerSlot> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn resolve_drain_budget(byte_budget: u64) -> u64 {
    if byte_budget == 0 {
        DEFAULT_DRAIN_BATCH_BYTES
    } else {
        byte_budget.clamp(MIN_MVP_DRAIN_BATCH_BYTES, MAX_MVP_DRAIN_BATCH_BYTES)
    }
}
