//! Shared panic-contained, lock-safe wake-signal pull-drain machinery (`64 KiB` batching)
//! for all five `M1-H2` parity domain store handles.
//!
//! Locking contract:
//! - Two locks per handle (`state`, `listener`), never held at the same time.
//! - Foreign callbacks (`ParityChangeListener::on_parity_changes`) ALWAYS run with zero locks held,
//!   isolated inside `catch_unwind`, so a callback may safely re-enter `drain_changes` without deadlocking.
//! - A poisoned `state` lock fails closed with [`FfiParityStoreError::Poisoned`].

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use goat2_client_core::contracts::{DEFAULT_DRAIN_BATCH_BYTES, RpcRequestSpec};
use goat2_client_core::domains::git_write::GitWriteDomainError;
use goat2_client_core::domains::live_view::LiveViewDomainError;
use goat2_client_core::domains::media_studio::MediaStudioDomainError;
use goat2_client_core::domains::memory::MemoryDomainError;
use goat2_client_core::domains::notes::NotesDomainError;

/// Minimum allowed byte budget per pull-drain call.
pub const MIN_PARITY_DRAIN_BYTES: u64 = 64;
/// Maximum allowed byte budget per pull-drain call (`1 MiB`).
pub const MAX_PARITY_DRAIN_BYTES: u64 = 1024 * 1024;
const SAFE_LISTENER_FAILURE_REASON: &str = "parity change listener callback failed";

/// Default pull-drain batch byte budget (`64 KiB`) exposed to Swift and Kotlin.
#[uniffi::export]
pub fn default_parity_drain_batch_bytes() -> u64 {
    DEFAULT_DRAIN_BATCH_BYTES
}

/// Identifies which parity domain store emitted a wake signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FfiParityDomain {
    GitWrite,
    Notes,
    Memory,
    MediaStudio,
    LiveView,
}

/// Lock-free wake signal informing Swift/Kotlin that queued domain changes are ready to drain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiParityChangeSignal {
    pub domain: FfiParityDomain,
    pub revision: u64,
    pub pending_changes: u64,
}

/// Error returned by a foreign [`ParityChangeListener`] callback.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiParityListenerError {
    #[error("parity listener failed: {reason}")]
    Failed { reason: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for FfiParityListenerError {
    fn from(_error: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed {
            reason: SAFE_LISTENER_FAILURE_REASON.to_owned(),
        }
    }
}

/// Synchronous foreign wake callback implemented by Swift/Kotlin (and Rust tests).
#[uniffi::export(with_foreign)]
pub trait ParityChangeListener: Send + Sync {
    /// Queued changes are available: schedule `drain_changes(default_parity_drain_batch_bytes())`
    /// serially until `!has_more`. Runs with zero Rust locks held.
    fn on_parity_changes(
        &self,
        signal: FfiParityChangeSignal,
    ) -> Result<(), FfiParityListenerError>;
}

/// Typed host JSON-RPC request descriptor returned by parity domain store builders.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiParityRpcRequest {
    pub environment_id: String,
    pub method: String,
    pub params_json: String,
    pub timeout_ms: Option<u64>,
}

impl From<RpcRequestSpec> for FfiParityRpcRequest {
    fn from(spec: RpcRequestSpec) -> Self {
        Self {
            environment_id: spec.environment_id,
            method: spec.method,
            params_json: spec.params_json,
            timeout_ms: spec.timeout_ms,
        }
    }
}

/// Unified typed error surface for `M1-H2` parity domain UniFFI handles.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiParityStoreError {
    #[error("invalid input: {reason}")]
    InvalidInput { reason: String },
    #[error("entity not found: {reason}")]
    NotFound { reason: String },
    #[error("state conflict: {reason}")]
    Conflict { reason: String },
    #[error("confirmation required: {reason}")]
    ConfirmationRequired { reason: String },
    #[error("privacy curtain active: {reason}")]
    PrivacyCurtainActive { reason: String },
    #[error("permission or lease denied: {reason}")]
    PermissionDenied { reason: String },
    #[error("capacity exceeded: {reason}")]
    CapacityExceeded { reason: String },
    #[error("a parity change listener is already subscribed")]
    ListenerAlreadySubscribed,
    #[error("store handle poisoned by internal panic; rebuild handle and resync")]
    Poisoned,
    #[error("internal domain error: {reason}")]
    Internal { reason: String },
}

impl From<GitWriteDomainError> for FfiParityStoreError {
    fn from(err: GitWriteDomainError) -> Self {
        match err {
            GitWriteDomainError::MergeConflict => Self::Conflict {
                reason: err.to_string(),
            },
            GitWriteDomainError::ConfirmationRequired { .. }
            | GitWriteDomainError::InvalidConfirmationToken
            | GitWriteDomainError::ConfirmationExpired => Self::ConfirmationRequired {
                reason: err.to_string(),
            },
            GitWriteDomainError::BranchAlreadyExists { .. } => Self::Conflict {
                reason: err.to_string(),
            },
            GitWriteDomainError::EmptyCommitMessage
            | GitWriteDomainError::CommitMessageTooLong { .. }
            | GitWriteDomainError::NoStagedFiles
            | GitWriteDomainError::EmptySelection { .. }
            | GitWriteDomainError::InvalidBranchName { .. }
            | GitWriteDomainError::InvalidPath { .. }
            | GitWriteDomainError::WorktreePathInvalid { .. } => Self::InvalidInput {
                reason: err.to_string(),
            },
            GitWriteDomainError::Domain(_) => Self::Internal {
                reason: err.to_string(),
            },
        }
    }
}

impl From<NotesDomainError> for FfiParityStoreError {
    fn from(err: NotesDomainError) -> Self {
        match err {
            NotesDomainError::RevisionConflict { .. }
            | NotesDomainError::ConflictNotActive { .. } => Self::Conflict {
                reason: err.to_string(),
            },
            NotesDomainError::NotFound { .. } => Self::NotFound {
                reason: err.to_string(),
            },
            NotesDomainError::ContentTooLarge { .. } => Self::CapacityExceeded {
                reason: err.to_string(),
            },
            NotesDomainError::EmptyTitle
            | NotesDomainError::TitleTooLong { .. }
            | NotesDomainError::InvalidTag { .. } => Self::InvalidInput {
                reason: err.to_string(),
            },
            NotesDomainError::Domain(_) => Self::Internal {
                reason: err.to_string(),
            },
        }
    }
}

impl From<MemoryDomainError> for FfiParityStoreError {
    fn from(err: MemoryDomainError) -> Self {
        match err {
            MemoryDomainError::NotFound { .. } | MemoryDomainError::MutationNotFound { .. } => {
                Self::NotFound {
                    reason: err.to_string(),
                }
            }
            MemoryDomainError::RevisionMismatch { .. } => Self::Conflict {
                reason: err.to_string(),
            },
            MemoryDomainError::MutationQueueFull { .. }
            | MemoryDomainError::ContentTooLarge { .. } => Self::CapacityExceeded {
                reason: err.to_string(),
            },
            MemoryDomainError::ReadOnlyEntry { .. } => Self::PermissionDenied {
                reason: err.to_string(),
            },
            MemoryDomainError::EmptyContent | MemoryDomainError::InvalidBotId => {
                Self::InvalidInput {
                    reason: err.to_string(),
                }
            }
            MemoryDomainError::Domain(_) => Self::Internal {
                reason: err.to_string(),
            },
        }
    }
}

impl From<MediaStudioDomainError> for FfiParityStoreError {
    fn from(err: MediaStudioDomainError) -> Self {
        match err {
            MediaStudioDomainError::JobNotFound { .. }
            | MediaStudioDomainError::AssetNotFound { .. } => Self::NotFound {
                reason: err.to_string(),
            },
            MediaStudioDomainError::InvalidTransition { .. } => Self::Conflict {
                reason: err.to_string(),
            },
            MediaStudioDomainError::CacheBudgetExceeded { .. } => Self::CapacityExceeded {
                reason: err.to_string(),
            },
            MediaStudioDomainError::InvalidProgress { .. }
            | MediaStudioDomainError::InvalidPrompt { .. }
            | MediaStudioDomainError::InvalidAspectRatio { .. }
            | MediaStudioDomainError::InvalidCachePath { .. }
            | MediaStudioDomainError::InvalidExportDestination { .. } => Self::InvalidInput {
                reason: err.to_string(),
            },
            MediaStudioDomainError::Domain(_) => Self::Internal {
                reason: err.to_string(),
            },
        }
    }
}

impl From<LiveViewDomainError> for FfiParityStoreError {
    fn from(err: LiveViewDomainError) -> Self {
        match err {
            LiveViewDomainError::SessionNotFound { .. } => Self::NotFound {
                reason: err.to_string(),
            },
            LiveViewDomainError::SessionInactive { .. } => Self::Conflict {
                reason: err.to_string(),
            },
            LiveViewDomainError::PrivacyCurtainActive { .. } => Self::PrivacyCurtainActive {
                reason: err.to_string(),
            },
            LiveViewDomainError::ControlLeaseRequired { .. }
            | LiveViewDomainError::LeaseExpired { .. }
            | LiveViewDomainError::AccessModeDenied { .. } => Self::PermissionDenied {
                reason: err.to_string(),
            },
            LiveViewDomainError::InvalidInputAction { .. }
            | LiveViewDomainError::InvalidFrameMetadata { .. } => Self::InvalidInput {
                reason: err.to_string(),
            },
            LiveViewDomainError::Domain(_) => Self::Internal {
                reason: err.to_string(),
            },
        }
    }
}

/// Clamp a caller-supplied drain byte budget (`0` -> `DEFAULT_DRAIN_BATCH_BYTES` = `64 KiB`).
pub(crate) fn clamp_drain_budget(byte_budget: u64) -> u64 {
    if byte_budget == 0 {
        DEFAULT_DRAIN_BATCH_BYTES
    } else {
        byte_budget.clamp(MIN_PARITY_DRAIN_BYTES, MAX_PARITY_DRAIN_BYTES)
    }
}

struct LockedStore<S> {
    store: S,
    wake_armed: bool,
}

#[derive(Default)]
struct ListenerSlot {
    next_id: u64,
    active: Option<(u64, Arc<dyn ParityChangeListener>)>,
}

/// Generic lock-safe, panic-contained store wrapper with single-drainer wake signaling.
pub(crate) struct ParityStoreCell<S> {
    domain: FfiParityDomain,
    state: Mutex<LockedStore<S>>,
    listener: Mutex<ListenerSlot>,
    listener_failures: AtomicU64,
}

impl<S> ParityStoreCell<S> {
    pub(crate) fn new(domain: FfiParityDomain, store: S) -> Self {
        Self {
            domain,
            state: Mutex::new(LockedStore {
                store,
                wake_armed: true,
            }),
            listener: Mutex::new(ListenerSlot::default()),
            listener_failures: AtomicU64::new(0),
        }
    }

    fn lock_state(&self) -> Result<MutexGuard<'_, LockedStore<S>>, FfiParityStoreError> {
        self.state.lock().map_err(|_| FfiParityStoreError::Poisoned)
    }

    fn lock_listener(&self) -> MutexGuard<'_, ListenerSlot> {
        self.listener.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn read<R>(&self, f: impl FnOnce(&S) -> R) -> Result<R, FfiParityStoreError> {
        let guard = self.lock_state()?;
        Ok(f(&guard.store))
    }

    pub(crate) fn mutate<R>(
        &self,
        f: impl FnOnce(&mut S) -> R,
        snapshot_meta: impl FnOnce(&S) -> (u64, u64),
    ) -> Result<R, FfiParityStoreError> {
        let (out, wake_signal) = {
            let mut guard = self.lock_state()?;
            let out = f(&mut guard.store);
            let (revision, pending_changes) = snapshot_meta(&guard.store);
            let signal = if pending_changes > 0 && guard.wake_armed {
                guard.wake_armed = false;
                Some(FfiParityChangeSignal {
                    domain: self.domain,
                    revision,
                    pending_changes,
                })
            } else {
                None
            };
            (out, signal)
        };
        if let Some(signal) = wake_signal {
            self.deliver_wake(signal)?;
        }
        Ok(out)
    }

    pub(crate) fn drain<B>(
        &self,
        byte_budget: u64,
        f: impl FnOnce(&mut S, u64) -> B,
    ) -> Result<B, FfiParityStoreError> {
        let budget = clamp_drain_budget(byte_budget);
        let mut guard = self.lock_state()?;
        let batch = f(&mut guard.store, budget);
        guard.wake_armed = true;
        Ok(batch)
    }

    pub(crate) fn subscribe(
        &self,
        listener: Arc<dyn ParityChangeListener>,
        snapshot_meta: impl FnOnce(&S) -> (u64, u64),
    ) -> Result<u64, FfiParityStoreError> {
        let id = {
            let mut slot = self.lock_listener();
            if slot.active.is_some() {
                return Err(FfiParityStoreError::ListenerAlreadySubscribed);
            }
            slot.next_id = slot.next_id.saturating_add(1);
            let id = slot.next_id;
            slot.active = Some((id, listener));
            id
        };

        let initial_signal = {
            let mut guard = self.lock_state()?;
            let (revision, pending_changes) = snapshot_meta(&guard.store);
            if pending_changes > 0 && guard.wake_armed {
                guard.wake_armed = false;
                Some(FfiParityChangeSignal {
                    domain: self.domain,
                    revision,
                    pending_changes,
                })
            } else {
                None
            }
        };
        if let Some(signal) = initial_signal {
            self.deliver_wake(signal)?;
        }
        Ok(id)
    }

    pub(crate) fn unsubscribe(&self, id: u64) -> Result<bool, FfiParityStoreError> {
        let removed = {
            let mut slot = self.lock_listener();
            if slot.active.as_ref().is_some_and(|(cur, _)| *cur == id) {
                slot.active = None;
                true
            } else {
                false
            }
        };
        if removed {
            self.lock_state()?.wake_armed = true;
        }
        Ok(removed)
    }

    pub(crate) fn listener_failures(&self) -> u64 {
        self.listener_failures.load(Ordering::Relaxed)
    }

    fn deliver_wake(&self, signal: FfiParityChangeSignal) -> Result<(), FfiParityStoreError> {
        let listener = self
            .lock_listener()
            .active
            .as_ref()
            .map(|(_, l)| Arc::clone(l));
        let delivered = listener.is_some_and(|l| {
            let ok = matches!(
                catch_unwind(AssertUnwindSafe(|| l.on_parity_changes(signal))),
                Ok(Ok(()))
            );
            if !ok {
                self.listener_failures.fetch_add(1, Ordering::Relaxed);
            }
            ok
        });
        if !delivered {
            self.lock_state()?.wake_armed = true;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn poison_for_test(&self) {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _guard = self.state.lock();
            panic!("intentional test poison");
        }));
    }
}
