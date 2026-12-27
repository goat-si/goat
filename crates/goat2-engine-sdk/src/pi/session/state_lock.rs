//! The lock over a session's state, and the two answers the host reads without waiting for it.
use super::*;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::AtomicBool;
use tokio::sync::MutexGuard;

/// What [EngineSession::is_exited] and [EngineSession::has_pending_background_work] answer. Those
/// are synchronous and the state lock can be held for seconds, so [StateGuard] writes them before
/// it lets go of the lock.
#[derive(Clone, Default)]
pub(super) struct SessionFlags {
    pub(super) exited: Arc<AtomicBool>,
    pub(super) background_busy: Arc<AtomicBool>,
}

pub(super) struct StateLock(Mutex<Shared>);

impl StateLock {
    pub(super) fn new(state: Shared) -> Self {
        Self(Mutex::new(state))
    }
    pub(super) async fn lock(&self) -> StateGuard<'_> {
        StateGuard(self.0.lock().await)
    }
    pub(super) fn try_lock(&self) -> Result<StateGuard<'_>, tokio::sync::TryLockError> {
        self.0.try_lock().map(StateGuard)
    }
}

pub(super) struct StateGuard<'a>(MutexGuard<'a, Shared>);

impl Deref for StateGuard<'_> {
    type Target = Shared;
    fn deref(&self) -> &Shared {
        &self.0
    }
}
impl DerefMut for StateGuard<'_> {
    fn deref_mut(&mut self) -> &mut Shared {
        &mut self.0
    }
}
impl Drop for StateGuard<'_> {
    fn drop(&mut self) {
        let busy = self.0.background_work();
        self.0.flags.background_busy.store(busy, Ordering::SeqCst);
    }
}

impl Shared {
    /// Work that would die with this process: activity GOAT did not start or has not taken over, a
    /// compaction, a prompt or a dialog without its answer, and what runs past its turn.
    fn background_work(&self) -> bool {
        !self.exited
            && (self.unowned
                || self.wake.is_some()
                || self.compacting
                || !self.pending_prompts.is_empty()
                || !self.requests.is_empty()
                || self.background_items
                || self.translator.has_async_runs())
    }
}

#[cfg(test)]
#[path = "state_lock_tests.rs"]
mod tests;
