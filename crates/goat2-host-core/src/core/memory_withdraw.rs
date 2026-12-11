//! P0-01.8 (GOAT 1 #3973): withdrawing GOAT memory a live engine session keeps outside the host's
//! gated writes (OpenCode 2's server-side `goat` instructions entry, instructions a driver holds for
//! its next prompt). After a memory-off or memory-ceiling change has committed (the policy moved,
//! outside the memory send fence), every thread actor whose live session now carries withdrawn
//! memory calls [crate::engine::EngineSession::withdraw_memory] once, with the session's
//! instructions built without memory, bounded per session ([MemoryWithdrawals::bound]). Each actor
//! runs its own call on a task, so one slow engine never delays another, and the change itself
//! answers as soon as the policy is stored. On an error or no answer within the bound the actor
//! stops that session; the session is still restarted before its next turn either way. A
//! host-wide count of sessions whose withdrawal is pending or failed is on the diagnostics
//! snapshot ([crate::diagnostics::MemoryWithdrawalCounts]).

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use goat2_contracts::ThreadId;

use super::Host;
use super::actor::Msg;

/// How long one session's withdrawal may take before the host stops that session.
pub(crate) const MEMORY_WITHDRAW_BOUND: Duration = Duration::from_secs(10);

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
    pub(crate) fn bound(&self) -> Duration {
        Duration::from_millis(self.bound_ms.load(Ordering::Relaxed))
    }

    /// A shorter bound for tests of the timeout.
    #[cfg(test)]
    pub(crate) fn set_bound(&self, bound: Duration) {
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

    pub(crate) fn begin(&self, thread: &ThreadId, pgen: u64) {
        self.entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(thread.clone(), (pgen, WithdrawalState::Pending));
    }

    /// The withdrawal of `thread`'s session `pgen` ended. Ignored when a newer session of the
    /// thread replaced it meanwhile (that session owns the engine's copy now).
    pub(crate) fn ended(&self, thread: &ThreadId, pgen: u64, ok: bool) {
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
    pub(crate) fn session_started(&self, thread: &ThreadId, pgen: u64) {
        let mut entries = self.entries.lock().unwrap_or_else(|p| p.into_inner());
        if entries.get(thread).is_some_and(|(p, _)| *p != pgen) {
            entries.remove(thread);
        }
    }

    /// `thread` was deleted.
    pub(crate) fn forget(&self, thread: &ThreadId) {
        self.entries
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(thread);
    }
}

impl Host {
    /// P0-01.8: a memory-off (`thread` None) or a memory-ceiling change of `thread` has committed:
    /// asks the actor of each thread with a live session to withdraw that session's memory if its
    /// policy no longer holds. Sends messages only: it never waits for an engine, so a caller may
    /// still hold the memory send fence. A session that starts after this checks on its own.
    pub(crate) fn withdraw_live_memory(&self, thread: Option<&ThreadId>) {
        let threads: Vec<ThreadId> = match thread {
            Some(thread) => vec![thread.clone()],
            None => self
                .inner
                .sessions
                .lock()
                .expect("sessions")
                .keys()
                .cloned()
                .collect(),
        };
        for thread in threads {
            self.send_if_live(&thread, Msg::WithdrawMemory);
        }
    }

    /// P0-01.8: sets `thread`'s memory ceiling ([crate::memory::MemoryService::set_thread_ceiling],
    /// under the memory send fence) and, once it is stored, withdraws the memory of that thread's
    /// live session if the change revoked it. Production code sets ceilings only through this
    /// (`ceiling_changes_withdraw_live_memory` pins it).
    pub async fn set_thread_ceiling(
        &self,
        thread: ThreadId,
        ceiling: goat2_contracts::MemoryAccessCeiling,
    ) -> Result<(), crate::memory::service::PolicyChangeRefused> {
        self.inner
            .secrets
            .memory()
            .set_thread_ceiling(thread.clone(), ceiling)
            .await?;
        self.withdraw_live_memory(Some(&thread));
        Ok(())
    }

    /// P0-01.8: how many live sessions' memory withdrawals are pending or failed.
    pub fn memory_withdrawals(&self) -> crate::diagnostics::MemoryWithdrawalCounts {
        self.inner.secrets.memory_withdrawals().counts()
    }
}
