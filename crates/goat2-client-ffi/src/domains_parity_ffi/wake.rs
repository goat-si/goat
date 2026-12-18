//! Shared panic-contained, lock-safe wake-signal pull-drain machinery (`64 KiB` batching)
//! for all five `M1-H2` parity domain store handles.
//!
//! Locking contract:
//! - Two locks per handle (`state`, `listener`), never held at the same time.
//! - Foreign callbacks (`ParityChangeListener::on_parity_changes`) AND foreign `Arc` drops ALWAYS
//!   run with zero Rust locks held, isolated inside `catch_unwind`, so callbacks or destructors
//!   may safely re-enter `drain_changes` / `unsubscribe` without deadlocking.
//! - Wake delivery coordinates `listener_gen`, `pending_changes`, and `wake_armed` via a
//!   lock-free compare-and-recheck loop so concurrent `subscribe` never loses a pending wake.
//! - A poisoned `state` or `listener` lock fails closed with [`FfiParityStoreError::Poisoned`].

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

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
///
/// Custom [`fmt::Debug`] redacts `params_json` to its byte length so sensitive parameters
/// (e.g. live-view keystrokes, typed text, note/memory contents) never leak into logs.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiParityRpcRequest {
    pub environment_id: String,
    pub method: String,
    pub params_json: String,
    pub timeout_ms: Option<u64>,
}

impl fmt::Debug for FfiParityRpcRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FfiParityRpcRequest")
            .field("environment_id", &self.environment_id)
            .field("method", &self.method)
            .field(
                "params_json",
                &format!("<{} bytes>", self.params_json.len()),
            )
            .field("timeout_ms", &self.timeout_ms)
            .finish()
    }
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
            GitWriteDomainError::MergeConflict
            | GitWriteDomainError::BranchAlreadyExists { .. } => Self::Conflict {
                reason: err.to_string(),
            },
            GitWriteDomainError::ConfirmationRequired { .. }
            | GitWriteDomainError::InvalidConfirmationToken
            | GitWriteDomainError::ConfirmationExpired => Self::ConfirmationRequired {
                reason: err.to_string(),
            },
            GitWriteDomainError::EmptyCommitMessage
            | GitWriteDomainError::CommitMessageTooLong { .. }
            | GitWriteDomainError::NoStagedFiles
            | GitWriteDomainError::EmptySelection { .. }
            | GitWriteDomainError::InvalidBranchName { .. }
            | GitWriteDomainError::InvalidPath { .. }
            | GitWriteDomainError::WorktreePathInvalid { .. }
            | GitWriteDomainError::EnvironmentMismatch { .. } => Self::InvalidInput {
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
            | NotesDomainError::InvalidTag { .. }
            | NotesDomainError::EnvironmentMismatch { .. }
            | NotesDomainError::InvalidNoteId { .. } => Self::InvalidInput {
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
            MemoryDomainError::RevisionMismatch { .. }
            | MemoryDomainError::InvalidMutationTransition { .. } => Self::Conflict {
                reason: err.to_string(),
            },
            MemoryDomainError::MutationQueueFull { .. }
            | MemoryDomainError::ContentTooLarge { .. } => Self::CapacityExceeded {
                reason: err.to_string(),
            },
            MemoryDomainError::ReadOnlyEntry { .. } => Self::PermissionDenied {
                reason: err.to_string(),
            },
            MemoryDomainError::EmptyContent
            | MemoryDomainError::InvalidBotId
            | MemoryDomainError::EnvironmentMismatch { .. }
            | MemoryDomainError::InvalidEntryId { .. } => Self::InvalidInput {
                reason: err.to_string(),
            },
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
            | MediaStudioDomainError::InvalidExportDestination { .. }
            | MediaStudioDomainError::EnvironmentMismatch { .. } => Self::InvalidInput {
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
    generation: u64,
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

    fn lock_listener(&self) -> Result<MutexGuard<'_, ListenerSlot>, FfiParityStoreError> {
        self.listener
            .lock()
            .map_err(|_| FfiParityStoreError::Poisoned)
    }

    pub(crate) fn read<R>(&self, f: impl FnOnce(&S) -> R) -> Result<R, FfiParityStoreError> {
        let guard = self.lock_state()?;
        Ok(f(&guard.store))
    }

    pub(crate) fn mutate<R>(
        &self,
        f: impl FnOnce(&mut S) -> R,
        snapshot_meta: fn(&S) -> (u64, u64),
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
            self.deliver_wake(signal, snapshot_meta)?;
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
        snapshot_meta: fn(&S) -> (u64, u64),
    ) -> Result<u64, FfiParityStoreError> {
        // Verify state lock health before installing a listener so a poisoned handle never leaks a slot.
        drop(self.lock_state()?);
        let id = {
            let mut slot = self.lock_listener()?;
            if slot.active.is_some() {
                drop(slot);
                drop(listener);
                return Err(FfiParityStoreError::ListenerAlreadySubscribed);
            }
            slot.next_id = slot.next_id.saturating_add(1);
            slot.generation = slot.generation.saturating_add(1);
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
            self.deliver_wake(signal, snapshot_meta)?;
        }
        Ok(id)
    }

    pub(crate) fn unsubscribe(
        &self,
        id: u64,
        snapshot_meta: fn(&S) -> (u64, u64),
    ) -> Result<bool, FfiParityStoreError> {
        // 1. Extract foreign listener Arc out of the mutex BEFORE dropping it so foreign `Drop` /
        //    `uniffi_free` runs with zero locks held and can never deadlock on re-entry.
        let (removed_listener, gen_at_remove) = {
            let mut slot = self.lock_listener()?;
            let generation = slot.generation;
            let removed = if slot.active.as_ref().is_some_and(|(cur, _)| *cur == id) {
                slot.active.take().map(|(_, listener)| listener)
            } else {
                None
            };
            (removed, generation)
        };
        let removed = removed_listener.is_some();
        if removed {
            // 2. Re-arm wake BEFORE running the foreign destructor so any replacement subscriber
            //    registered inside `Drop` immediately observes `wake_armed == true`.
            self.lock_state()?.wake_armed = true;
        }
        // 3. Drop the removed foreign listener outside every lock.
        drop(removed_listener);

        if removed {
            // 4. Close the narrow window where a replacement subscriber registered between step 1
            //    and step 2 (before `wake_armed` was re-armed): if a replacement is now active and
            //    changes are pending, claim the armed wake and deliver it.
            let replacement_installed = {
                let slot = self.lock_listener()?;
                slot.generation != gen_at_remove && slot.active.is_some()
            };
            if replacement_installed {
                let pending_signal = {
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
                if let Some(signal) = pending_signal {
                    self.deliver_wake(signal, snapshot_meta)?;
                }
            }
        }
        Ok(removed)
    }

    pub(crate) fn listener_failures(&self) -> u64 {
        self.listener_failures.load(Ordering::Relaxed)
    }

    fn deliver_wake(
        &self,
        mut signal: FfiParityChangeSignal,
        snapshot_meta: fn(&S) -> (u64, u64),
    ) -> Result<(), FfiParityStoreError> {
        loop {
            let (gen_seen, listener) = {
                let slot = self.lock_listener()?;
                (
                    slot.generation,
                    slot.active.as_ref().map(|(_, l)| Arc::clone(l)),
                )
            };

            if let Some(l) = listener {
                let ok = matches!(
                    catch_unwind(AssertUnwindSafe(|| l.on_parity_changes(signal))),
                    Ok(Ok(()))
                );
                // Explicitly drop foreign listener Arc with zero locks held.
                drop(l);
                if !ok {
                    self.listener_failures.fetch_add(1, Ordering::Relaxed);
                    self.lock_state()?.wake_armed = true;
                }
                return Ok(());
            }

            // No listener observed: re-arm wake under state lock, then recheck listener generation
            // to close the subscribe/mutate lost-wake race window.
            let pending_after_rearm = {
                let mut guard = self.lock_state()?;
                guard.wake_armed = true;
                snapshot_meta(&guard.store).1
            };
            if pending_after_rearm == 0 {
                return Ok(());
            }
            let raced_subscriber = {
                let slot = self.lock_listener()?;
                slot.generation != gen_seen && slot.active.is_some()
            };
            if !raced_subscriber {
                return Ok(());
            }
            // A subscriber raced in while wake was disarmed: claim the armed wake and deliver once.
            let next_signal = {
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
            match next_signal {
                Some(next) => signal = next,
                None => return Ok(()),
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn poison_for_test(&self) {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _guard = self.state.lock();
            panic!("intentional test poison");
        }));
    }
}
