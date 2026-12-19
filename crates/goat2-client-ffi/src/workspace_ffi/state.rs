//! Atomic lock-safe state and generation-guarded wake-signal helpers for [`super::WorkspaceHandle`].

use crate::workspace_ffi::error::{
    FfiWorkspaceChangeSignal, FfiWorkspaceError, WorkspaceChangeListener,
};
use goat2_client_core::workspace::WorkspaceCore;
use std::sync::{Arc, Mutex, MutexGuard};

pub(crate) struct PendingWake {
    pub(crate) listener: Arc<dyn WorkspaceChangeListener>,
    pub(crate) signal: FfiWorkspaceChangeSignal,
    pub(crate) generation: u64,
}

/// Unified handle state protected by a single mutex so listener attachment, wake-arming,
/// wake-generation, and core mutations transition atomically with zero lock-order races.
/// Foreign listeners are always invoked and dropped OUTSIDE this lock.
pub(crate) struct HandleState {
    pub(crate) core: WorkspaceCore,
    pub(crate) wake_armed: bool,
    pub(crate) wake_generation: u64,
    pub(crate) next_listener_id: u64,
    pub(crate) listener: Option<(u64, Arc<dyn WorkspaceChangeListener>)>,
}

impl HandleState {
    pub(crate) fn new() -> Self {
        Self {
            core: WorkspaceCore::new(),
            wake_armed: true,
            wake_generation: 0,
            next_listener_id: 0,
            listener: None,
        }
    }

    /// Atomically reserve a wake delivery when a listener is attached, `wake_armed` is true, and
    /// at least one visible change is queued. Leaves `wake_armed` untouched if no listener exists.
    pub(crate) fn take_wake(&mut self) -> Option<PendingWake> {
        let pending_changes = self.core.pending_changes();
        if pending_changes == 0 || !self.wake_armed {
            return None;
        }
        let (_, listener) = self.listener.as_ref()?;
        self.wake_armed = false;
        self.wake_generation = self.wake_generation.saturating_add(1);
        Some(PendingWake {
            listener: Arc::clone(listener),
            signal: FfiWorkspaceChangeSignal {
                revision: self.core.revision(),
                pending_changes,
            },
            generation: self.wake_generation,
        })
    }

    /// Re-arm the wake flag ONLY if `generation` still matches the active cycle, preventing a
    /// stale failing callback from clobbering a newer drain or subscriber cycle.
    pub(crate) fn rearm_if_generation(&mut self, generation: u64) {
        if self.wake_generation == generation {
            self.wake_armed = true;
        }
    }
}

/// Core state lock: after a panic under it, state may be partial, so refuse all subsequent calls.
pub(crate) fn lock_state(
    mutex: &Mutex<HandleState>,
) -> Result<MutexGuard<'_, HandleState>, FfiWorkspaceError> {
    mutex.lock().map_err(|_| FfiWorkspaceError::Poisoned)
}
