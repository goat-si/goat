//! The lock over a session's state, and the answers the host reads without waiting for it.
use super::*;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::AtomicBool;
use tokio::sync::MutexGuard;

/// What [EngineSession::is_exited], [EngineSession::has_pending_background_work] and
/// [EngineSession::take_dropped_work_notice] answer. Those are synchronous and the state lock can be held
/// for seconds, so [StateGuard] writes them before it lets go of the lock.
#[derive(Clone, Default)]
pub(super) struct SessionFlags {
    pub(super) exited: Arc<AtomicBool>,
    pub(super) background_busy: Arc<AtomicBool>,
    /// [Shared::waits]. They keep their last value when the engine ends.
    pub(super) background: Arc<AtomicU64>,
    pub(super) children: Arc<AtomicU64>,
    /// Until when the wake of work that just ended can still come ([lifecycle::WAKE_GRACE]).
    pub(super) wake_due: Arc<std::sync::Mutex<Option<tokio::time::Instant>>>,
}
impl SessionFlags {
    /// The work that is known. None from the start of a stop: the state hears of the end only when
    /// the pump reads it, which can be after the stop returned.
    pub(super) fn holds_work(&self) -> bool {
        !self.exited.load(Ordering::SeqCst) && self.background_busy.load(Ordering::SeqCst)
    }
    /// [Self::holds_work], or the wake of work that just ended.
    pub(super) fn needs_process(&self) -> bool {
        let due = *self.wake_due.lock().unwrap_or_else(|e| e.into_inner());
        self.holds_work()
            || (!self.exited.load(Ordering::SeqCst)
                && due.is_some_and(|due| tokio::time::Instant::now() < due))
    }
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
        let (background, children) = self.0.waits();
        let flags = &self.0.flags;
        let waited = flags.background.swap(background, Ordering::SeqCst)
            | flags.children.swap(children, Ordering::SeqCst);
        if self.0.wake.is_some() {
            *flags.wake_due.lock().unwrap_or_else(|e| e.into_inner()) = None;
        } else if waited > 0 && background == 0 && children == 0 {
            let due = tokio::time::Instant::now() + lifecycle::WAKE_GRACE;
            *flags.wake_due.lock().unwrap_or_else(|e| e.into_inner()) = Some(due);
        }
    }
}

impl Shared {
    /// Work that would die with this process: activity GOAT did not start or has not taken over, a
    /// compaction, a prompt or a dialog without its answer, what runs past its turn, and what the
    /// engine says it still waits for.
    fn background_work(&self) -> bool {
        !self.exited
            && (self.unowned
                || self.wake.is_some()
                || self.compacting
                || !self.pending_prompts.is_empty()
                || !self.requests.is_empty()
                || self.background_items > 0
                || self.owed.holds
                || self.translator.has_async_runs())
    }
}

#[cfg(test)]
#[path = "state_lock_tests.rs"]
mod tests;
