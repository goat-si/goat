//! Internal lock-safe state and wake-signal delivery helpers for [`super::WorkspaceHandle`].

use crate::workspace_ffi::error::{
    FfiWorkspaceChangeSignal, FfiWorkspaceError, WorkspaceChangeListener,
};
use goat2_client_core::workspace::WorkspaceCore;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

pub(crate) struct HandleState {
    pub(crate) core: WorkspaceCore,
    pub(crate) wake_armed: bool,
}

impl HandleState {
    pub(crate) fn new() -> Self {
        Self {
            core: WorkspaceCore::new(),
            wake_armed: true,
        }
    }

    pub(crate) fn take_wake(&mut self) -> Option<FfiWorkspaceChangeSignal> {
        let pending_changes = self.core.pending_changes();
        if pending_changes == 0 || !self.wake_armed {
            return None;
        }
        self.wake_armed = false;
        Some(FfiWorkspaceChangeSignal {
            revision: self.core.revision(),
            pending_changes,
        })
    }
}

#[derive(Default)]
pub(crate) struct ListenerSlot {
    pub(crate) next_id: u64,
    pub(crate) active: Option<(u64, Arc<dyn WorkspaceChangeListener>)>,
}

/// Core state lock: after a panic under it, state may be partial, so refuse all subsequent calls.
pub(crate) fn lock_state(
    mutex: &Mutex<HandleState>,
) -> Result<MutexGuard<'_, HandleState>, FfiWorkspaceError> {
    mutex.lock().map_err(|_| FfiWorkspaceError::Poisoned)
}

/// Listener slot lock guards only an option + monotonic id counter; safe to recover if poisoned.
pub(crate) fn lock_listener(mutex: &Mutex<ListenerSlot>) -> MutexGuard<'_, ListenerSlot> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
