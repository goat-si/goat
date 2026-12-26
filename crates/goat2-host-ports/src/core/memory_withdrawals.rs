//! The memory withdrawals of this host's live sessions and their per-session bound. Moved unchanged from
//! goat2-host-core `core/memory_withdraw.rs`, which asks the sessions.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use goat2_contracts::ThreadId;

/// How long one session's withdrawal may take before the host stops that session.
pub const MEMORY_WITHDRAW_BOUND: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WithdrawalState {
    Pending,
    Failed,
}

/// The withdrawals of this host's sessions, one entry per thread (its live session's process
/// generation and state). Pending: the call is in flight. Failed: it answered an error or nothing
/// within the bound; the session was stopped, and the entry stays until that thread's next session
/// replaces it (an engine copy outside this process, like an external OpenCode 2 server's entry,
/// may still hold the memory until that session rewrites it) or the thread is deleted.
pub struct MemoryWithdrawals {
    entries: Mutex<HashMap<ThreadId, (u64, WithdrawalState)>>,
    bound_ms: AtomicU64,
}

impl Default for MemoryWithdrawals {
    fn default() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            bound_ms: AtomicU64::new(MEMORY_WITHDRAW_BOUND.as_millis() as u64),
        }
    }
}

impl MemoryWithdrawals {
    /// The bound of one session's withdrawal ([MEMORY_WITHDRAW_BOUND]).
    pub fn bound(&self) -> Duration {
        Duration::from_millis(self.bound_ms.load(Ordering::Relaxed))
    }

    /// A shorter bound for tests of the timeout.
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_bound(&self, bound: Duration) {
        self.bound_ms
            .store(bound.as_millis() as u64, Ordering::Relaxed);
    }

    /// How many sessions' withdrawals are pending and how many failed.
    pub fn counts(&self) -> crate::diagnostics::MemoryWithdrawalCounts {
        let entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        let pending = entries
            .values()
            .filter(|(_, state)| *state == WithdrawalState::Pending)
            .count();
        crate::diagnostics::MemoryWithdrawalCounts {
            pending,
            failed: entries.len() - pending,
        }
    }

    pub fn begin(&self, thread: &ThreadId, pgen: u64) {
        self.entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(thread.clone(), (pgen, WithdrawalState::Pending));
    }

    /// The withdrawal of `thread`'s session `pgen` ended. Ignored when a newer session of the
    /// thread replaced it meanwhile (that session owns the engine's copy now).
    pub fn ended(&self, thread: &ThreadId, pgen: u64, ok: bool) {
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        if entries.get(thread).is_some_and(|(p, _)| *p == pgen) {
            if ok {
                entries.remove(thread);
            } else {
                entries.insert(thread.clone(), (pgen, WithdrawalState::Failed));
            }
        }
    }

    /// `thread` started session `pgen`: an entry of an earlier session goes.
    pub fn session_started(&self, thread: &ThreadId, pgen: u64) {
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        if entries.get(thread).is_some_and(|(p, _)| *p != pgen) {
            entries.remove(thread);
        }
    }

    /// `thread` was deleted.
    pub fn forget(&self, thread: &ThreadId) {
        self.entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(thread);
    }
}
