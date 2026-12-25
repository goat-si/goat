//! The window the agent currently holds in front, for the desktop shell's stage.
//!
//! [Inner::foreground_window_leases] decides what input may do. This mark only says which one of those
//! windows the shell may put beside GOAT, and is read without the engine lock. A failed or cancelled
//! bring_to_front, the end of the run and any inactive snapshot drop it, so an old window never returns.

use std::sync::{Arc, Mutex, MutexGuard};

use goat2_contracts::{RunId, ThreadId};
use serde::Serialize;
use tokio::sync::watch;

/// The app window an agent brought to the front and still holds there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForegroundWindow {
    pub pid: u32,
    pub window_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ForegroundMark {
    pub(super) thread: ThreadId,
    pub(super) run: RunId,
    pub(super) window: ForegroundWindow,
}

/// One shared slot (the newest window wins) and the value its subscribers see.
#[derive(Debug, Clone)]
pub(super) struct ForegroundSlot {
    mark: Arc<Mutex<Option<ForegroundMark>>>,
    shown: watch::Sender<Option<ForegroundWindow>>,
}

impl Default for ForegroundSlot {
    fn default() -> Self {
        Self {
            mark: Arc::default(),
            shown: watch::channel(None).0,
        }
    }
}

impl ForegroundSlot {
    fn lock(&self) -> MutexGuard<'_, Option<ForegroundMark>> {
        self.mark.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn get(&self) -> Option<ForegroundMark> {
        self.lock().clone()
    }

    pub(super) fn set(&self, mark: ForegroundMark) {
        *self.lock() = Some(mark);
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<Option<ForegroundWindow>> {
        self.shown.subscribe()
    }

    /// Tells subscribers which window is held while its thread is active, only when that changed. An
    /// inactive engine ends the hold for good. Read and told under one lock, so a slow caller never tells
    /// a window that another one has dropped meanwhile.
    pub(super) fn publish(&self, active: bool, thread_active: impl Fn(&ThreadId) -> bool) {
        let mut slot = self.lock();
        if !active {
            *slot = None;
        }
        let window = slot
            .as_ref()
            .filter(|mark| thread_active(&mark.thread))
            .map(|mark| mark.window);
        self.shown.send_if_modified(|cur| {
            let changed = *cur != window;
            *cur = window;
            changed
        });
    }

    /// Drops the mark when it matches. True when it did.
    pub(super) fn clear_if(&self, matches: impl FnOnce(&ForegroundMark) -> bool) -> bool {
        let mut slot = self.lock();
        let drop = slot.as_ref().is_some_and(matches);
        if drop {
            *slot = None;
        }
        drop
    }

    pub(super) fn clear_thread(&self, thread: &ThreadId) -> bool {
        self.clear_if(|mark| &mark.thread == thread)
    }

    pub(super) fn clear_run(&self, run: &str) -> bool {
        self.clear_if(|mark| mark.run.as_str() == run)
    }

    pub(super) fn clear_window(&self, thread: &ThreadId, window_id: u64) -> bool {
        self.clear_if(|mark| &mark.thread == thread && mark.window.window_id == window_id)
    }
}

/// Ends the run's hold unless its bring_to_front confirms: an early return or a cancelled call has
/// already lost the lease the mark stands for.
pub(super) struct RaiseGuard {
    slot: Option<ForegroundSlot>,
    thread: ThreadId,
    run: RunId,
}

impl RaiseGuard {
    pub(super) fn new(slot: ForegroundSlot, thread: &ThreadId, run: &RunId) -> Self {
        Self {
            slot: Some(slot),
            thread: thread.clone(),
            run: run.clone(),
        }
    }

    pub(super) fn confirm(mut self, window: ForegroundWindow) {
        if let Some(slot) = self.slot.take() {
            slot.set(ForegroundMark {
                thread: self.thread.clone(),
                run: self.run.clone(),
                window,
            });
        }
    }
}

impl Drop for RaiseGuard {
    fn drop(&mut self) {
        if let Some(slot) = self.slot.take() {
            slot.clear_if(|mark| mark.thread == self.thread && mark.run == self.run);
        }
    }
}
