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
    pub fn withdraw_live_memory(&self, thread: Option<&ThreadId>) {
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

    /// Persists the durable `begin_reset` fence under the memory send pause (blocking concurrent
    /// session admissions), then synchronously withdraws/stops every active or starting actor
    /// owned by `bot_id`. Returns `(reset_epoch, sessions_invalidated)`. `lift_on_failure`: a
    /// withdrawal failure lifts the new fence (no memory changed yet), unless an earlier unfinished
    /// reset's fence was already up.
    pub(crate) async fn begin_bot_memory_reset_fence(
        &self,
        bot_id: &goat2_contracts::BotId,
        lift_on_failure: bool,
    ) -> Result<(u64, u32), std::io::Error> {
        let Some(send_pause) = self.inner.secrets.memory().send_fence_pause().await else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "timed out acquiring memory send fence before bot memory reset",
            ));
        };

        let mut target_threads: std::collections::HashSet<ThreadId> =
            std::collections::HashSet::new();
        if let Some(bot) = self.bot(bot_id) {
            target_threads.insert(bot.session_thread_id);
            for tab in bot.chat_tabs {
                target_threads.insert(tab.thread_id);
            }
        }
        let mut refs_to_fence: Vec<String> = Vec::new();
        let mut fenced_threads: std::collections::HashSet<ThreadId> =
            std::collections::HashSet::new();
        for card in self.store().cards() {
            let owned = card.bot_id.as_ref() == Some(bot_id)
                || target_threads.contains(&card.id)
                || super::actor::resolve_owning_bot(self, &card)
                    .is_some_and(|bot| bot.bot_id == *bot_id);
            if owned {
                target_threads.insert(card.id.clone());
                if let Some(engine_ref) = card.engine_ref {
                    refs_to_fence.push(engine_ref.id);
                    fenced_threads.insert(card.id.clone());
                }
                if self
                    .store()
                    .fold(&card.id)
                    .and_then(|f| f.branch_state)
                    .is_some()
                {
                    let branch_refs = goat2_host_ports::core::branch::collect_branch_engine_refs(
                        self.store().as_ref(),
                        &card.id,
                    )
                    .map_err(|msg| {
                        std::io::Error::other(format!(
                            "cannot collect branch refs for bot memory reset: {msg}"
                        ))
                    })?;
                    refs_to_fence.extend(branch_refs);
                }
            }
        }

        // The reset can wait on the bot, Hub writer and memory send fence. Check the
        // caller again at the last reversible point, before crash recovery owns the wipe.
        if !goat2_host_mesh::caller_authority::still_allowed() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "Bot memory reset access ended",
            ));
        }
        // Persist durable `in_progress = true`, bumped `reset_epoch`, and all pre-wipe refs
        // BEFORE releasing the send pause or deleting any memory file.
        let reset_epoch = goat2_host_ports::core::bot_reset_fence::begin_reset(
            &self.options().data_dir,
            bot_id.as_str(),
            refs_to_fence,
        )?;
        // A withdrawal failure below happens before any memory changes: lift this reset's fence
        // with the error, so the refused reset does not leave the bot fenced.
        let abort = |err: std::io::Error| -> std::io::Error {
            if !lift_on_failure {
                return err;
            }
            match goat2_host_ports::core::bot_reset_fence::abort_reset(
                &self.options().data_dir,
                bot_id.as_str(),
                reset_epoch,
            ) {
                Ok(()) => err,
                Err(abort_err) => std::io::Error::other(format!(
                    "{err}; lifting the reset fence failed: {abort_err}"
                )),
            }
        };
        let active_actors: Vec<(ThreadId, tokio::sync::mpsc::UnboundedSender<Msg>)> = {
            let actors = self.inner.actors.lock().expect("actors");
            target_threads
                .iter()
                .filter_map(|tid| actors.get(tid).cloned().map(|tx| (tid.clone(), tx)))
                .collect()
        };
        drop(send_pause);

        // Synchronously withdraw/stop every live or starting actor belonging to this bot and
        // propagate any withdrawal/stop failure.
        for (tid, tx) in active_actors {
            let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
            if tx
                .send(Msg::ForceWithdrawMemory { reply: reply_tx })
                .is_err()
            {
                continue;
            }
            match reply_rx.await {
                Ok(Ok(true)) => {
                    fenced_threads.insert(tid);
                }
                Ok(Ok(false)) => {}
                Ok(Err(reason)) => {
                    return Err(abort(std::io::Error::other(reason)));
                }
                Err(_) => {
                    // The actor ended before it answered. Without a registered session there is
                    // nothing left to withdraw; a session still registered fails the reset.
                    let session_gone = self
                        .inner
                        .sessions
                        .lock()
                        .is_ok_and(|sessions| !sessions.contains_key(&tid));
                    if !session_gone {
                        return Err(abort(std::io::Error::other(format!(
                            "bot thread {tid} actor terminated before confirming memory reset withdrawal"
                        ))));
                    }
                }
            }
        }
        Ok((
            reset_epoch,
            u32::try_from(fenced_threads.len()).unwrap_or(u32::MAX),
        ))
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
