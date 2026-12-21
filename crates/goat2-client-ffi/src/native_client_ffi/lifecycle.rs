//! Coordinated dual-SQLite `0xdead10cc` suspension lifecycle & memory-trim orchestration (`M1-INT`).
//!
//! Coordinates BOTH `ConversationCache` (`conversations.sqlite`) and `CacheShellHandle`
//! (`shell-store.sqlite`) together with `SupervisorHandle`, `WorkspaceHandle`, `ThreadSessionHandle`,
//! `ClientCoreEngine`, `PenTransportManager`, and active `StreamingMarkdownSession`.
//!
//! Lock & epoch discipline (P0-2 + C-Gate):
//! - `MegazordInner.lifecycle` ONLY serializes lightweight, non-blocking dual-pool driver/generation
//!   transitions and monotonic `lifecycle_epoch` updates (both SQLite pools are marked backgrounded
//!   or resumed together under one microsecond lock so concurrent `resume_writes` can NEVER split
//!   the two pools!).
//! - NEVER hold `MegazordInner.lifecycle` across blocking SQLite drains, `PenTransportManager::shutdown()`,
//!   or any call that can invoke foreign UniFFI listeners (`SupervisorChangeListener`, `PenSocketListener`,
//!   `NativeClientWakeListener`).
//! - Dual-pool quiesce signals BOTH pools concurrently at `t=0`, bounds total wait so `BGTask`
//!   expiration never stalls behind an external `sqlite3_busy_timeout`, fences every post-drain stage
//!   by `lifecycle_epoch`, and returns `safe_to_suspend = false` whenever unfinished or superseded!

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use goat2_client_cache::ClientCache;
use goat2_client_cache::legacy_import::SiblingShellStore;

use crate::cache::{CachePhase, CacheQuiesceOutcome, CacheQuiesceReport};
use crate::cache_shell_ffi::CacheShellHandle;
use crate::supervisor_ffi::FfiSupervisorLifecyclePhase;
use crate::thread_session_ffi::FfiClientSurface;

use super::pen_bridge::{is_stale_quiesce_command, pump_quiesce_close_commands_internal};
use super::pipeline::MegazordInner;
use super::types::{
    FfiNativeClientError, FfiNativeLifecycleReport, FfiNativeQuiesceReport, FfiNativeTrimReport,
};

/// Bounded grace overhead added onto `deadline_ms` when joining concurrent dual-pool quiesce
/// threads so `background_time_expiring` (`deadline_ms = 0`) returns promptly even when an
/// external process holds a long `sqlite3_busy_timeout`.
const QUIESCE_WAIT_OVERHEAD_MS: u64 = 50;

type ConvQuiescePrep = (Option<Arc<ClientCache>>, u64, bool);
type ShellQuiescePrep = (Option<Arc<SiblingShellStore>>, u64, bool);

impl MegazordInner {
    fn is_epoch_current(&self, epoch: u64) -> bool {
        self.lifecycle_epoch.load(Ordering::SeqCst) == epoch
    }

    /// Serialize non-blocking post-drain `failback_paused` / `foreground` flag flips under the
    /// microsecond `self.lifecycle` transition mutex, atomically verifying `lifecycle_epoch`
    /// (and optionally `!shutdown_started`) so a stale quiesce or resume can NEVER clobber a newer
    /// lifecycle transition via TOCTOU.
    ///
    /// Callers MUST ONLY run lightweight, non-blocking operations inside `f` (never SQLite drains,
    /// `pen.shutdown()`, or any call that can invoke foreign UniFFI listeners).
    pub(crate) fn apply_if_epoch_current<F>(
        &self,
        epoch: u64,
        reject_shutdown: bool,
        f: F,
    ) -> Result<bool, FfiNativeClientError>
    where
        F: FnOnce() -> Result<(), FfiNativeClientError>,
    {
        let _life = self
            .lifecycle
            .lock()
            .map_err(|_| FfiNativeClientError::Poisoned)?;
        if !self.is_epoch_current(epoch)
            || (reject_shutdown && self.shutdown_started.load(Ordering::SeqCst))
        {
            return Ok(false);
        }
        f()?;
        Ok(true)
    }

    pub(crate) fn will_resign_active_internal(
        &self,
        now_ms: u64,
    ) -> Result<FfiNativeLifecycleReport, FfiNativeClientError> {
        let (epoch, conv_prep, shell_prep) = {
            let _life = self
                .lifecycle
                .lock()
                .map_err(|_| FfiNativeClientError::Poisoned)?;
            if self.shutdown_started.load(Ordering::SeqCst) {
                return Ok(FfiNativeLifecycleReport {
                    lifecycle_generation: self
                        .conversation_cache
                        .generation()
                        .max(self.shell_cache.generation()),
                    conversations_phase: CachePhase::Closed,
                    shell_store_phase: CachePhase::Closed,
                });
            }
            let epoch = self.lifecycle_epoch.fetch_add(1, Ordering::SeqCst) + 1;
            self.cache_writes_enabled.store(false, Ordering::SeqCst);
            let conv_prep = self.conversation_cache.begin_resign();
            let shell_prep = self.shell_cache.begin_resign();
            (epoch, conv_prep, shell_prep)
        };
        self.shell_cache
            .shell_write_queue()
            .notify_lifecycle_changed();

        // Call into `goat2-client-cache` and Supervisor completely outside `self.lifecycle` so a
        // blocked SQLite open/reopen or re-entrant listener can NEVER stall `background_time_expiring`.
        let conv = self.conversation_cache.finish_resign(conv_prep);
        let shell = self.shell_cache.finish_resign(shell_prep);

        if self.is_epoch_current(epoch) && !self.shutdown_started.load(Ordering::SeqCst) {
            let _ = self
                .supervisor
                .set_lifecycle_phase(FfiSupervisorLifecyclePhase::Resigning, now_ms);
        }

        Ok(FfiNativeLifecycleReport {
            lifecycle_generation: conv.generation.max(shell.generation),
            conversations_phase: conv.phase,
            shell_store_phase: shell.phase,
        })
    }

    pub(crate) fn quiesce_and_close_internal(
        &self,
        deadline_ms: u64,
        now_ms: u64,
    ) -> Result<FfiNativeQuiesceReport, FfiNativeClientError> {
        let start = Instant::now();
        let wait_deadline =
            start + Duration::from_millis(deadline_ms.saturating_add(QUIESCE_WAIT_OVERHEAD_MS));
        // Snapshot the current lifecycle epoch BEFORE flushing `shell_write_queue` so a concurrent
        // `resume_writes` / `shutdown` / `background_time_expiring` can wake the flush immediately
        // and supersede this quiesce without epoch inversion. Cap pre-quiesce flush to `deadline_ms / 2`
        // so dual-pool SQLite drains and WAL checkpoints always retain at least half the budget.
        let (pre_epoch, should_flush) = {
            let _life = self
                .lifecycle
                .lock()
                .map_err(|_| FfiNativeClientError::Poisoned)?;
            let pre = self.lifecycle_epoch.load(Ordering::SeqCst);
            let flush = deadline_ms > 0
                && !self.shutdown_started.load(Ordering::SeqCst)
                && self.cache_writes_enabled.load(Ordering::Acquire);
            (pre, flush)
        };
        if should_flush {
            let flush_budget_ms = (deadline_ms / 2).max(1);
            let flush_deadline = start + Duration::from_millis(flush_budget_ms);
            let _ = self
                .shell_cache
                .shell_write_queue()
                .wait_drained_until_while(flush_deadline, || {
                    self.is_epoch_current(pre_epoch) && !self.shutdown_started.load(Ordering::SeqCst)
                });
        }
        let remaining_deadline_ms = (start + Duration::from_millis(deadline_ms))
            .saturating_duration_since(Instant::now())
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX);
        let prep_or_superseded = {
            let _life = self
                .lifecycle
                .lock()
                .map_err(|_| FfiNativeClientError::Poisoned)?;
            if should_flush
                && (!self.is_epoch_current(pre_epoch)
                    || self.shutdown_started.load(Ordering::SeqCst))
            {
                None
            } else {
                let epoch = self.lifecycle_epoch.fetch_add(1, Ordering::SeqCst) + 1;
                self.cache_writes_enabled.store(false, Ordering::SeqCst);
                let conv_prep = self.conversation_cache.begin_background_quiesce();
                let shell_prep = self.shell_cache.begin_background_quiesce();
                Some((epoch, conv_prep, shell_prep))
            }
        };
        let Some((epoch, conv_prep, shell_prep)) = prep_or_superseded else {
            // Superseded by a newer lifecycle transition (e.g. `resume_writes` or `shutdown`)
            // while draining `shell_write_queue`: do NOT bump epoch or clobber active state.
            let conv_gen = self.conversation_cache.generation();
            let shell_gen = self.shell_cache.generation();
            let conv_report = CacheQuiesceReport {
                outcome: CacheQuiesceOutcome::Stale,
                generation: conv_gen,
                phase: self.conversation_cache.phase(),
                drained_writes: 0,
                cancelled_writes: 0,
                interrupted_reads: 0,
                deadline_expired: false,
                checkpoint: None,
                resumed_during_drain: true,
                open_connections_after: self.conversation_cache.open_connection_count(),
                active_transactions_after: self.conversation_cache.active_transaction_count(),
                close_failures: 0,
                elapsed_micros: start.elapsed().as_micros().try_into().unwrap_or(u64::MAX),
            };
            let shell_report = CacheQuiesceReport {
                outcome: CacheQuiesceOutcome::Stale,
                generation: shell_gen,
                phase: self.shell_cache.phase(),
                drained_writes: 0,
                cancelled_writes: 0,
                interrupted_reads: 0,
                deadline_expired: false,
                checkpoint: None,
                resumed_during_drain: true,
                open_connections_after: self.shell_cache.open_connection_count(),
                active_transactions_after: self.shell_cache.active_transaction_count(),
                close_failures: 0,
                elapsed_micros: start.elapsed().as_micros().try_into().unwrap_or(u64::MAX),
            };
            return Ok(self.build_quiesce_report(
                Some(pre_epoch),
                conv_report,
                false,
                shell_report,
                false,
            ));
        };
        self.shell_cache
            .shell_write_queue()
            .notify_lifecycle_changed();
        self.run_dual_quiesce(
            epoch,
            conv_prep,
            shell_prep,
            remaining_deadline_ms,
            wait_deadline,
            now_ms,
        )
    }

    pub(crate) fn background_time_expiring_internal(
        &self,
        now_ms: u64,
    ) -> Result<FfiNativeQuiesceReport, FfiNativeClientError> {
        // Atomically mark BOTH pools backgrounded under the microsecond `self.lifecycle` lock
        // (never held across drains or callbacks), then run immediate deadline-0 dual quiesce.
        let wait_deadline = Instant::now() + Duration::from_millis(QUIESCE_WAIT_OVERHEAD_MS);
        let (epoch, conv_prep, shell_prep) = {
            let _life = self
                .lifecycle
                .lock()
                .map_err(|_| FfiNativeClientError::Poisoned)?;
            let epoch = self.lifecycle_epoch.fetch_add(1, Ordering::SeqCst) + 1;
            self.cache_writes_enabled.store(false, Ordering::SeqCst);
            let conv_prep = self.conversation_cache.begin_background_quiesce();
            let shell_prep = self.shell_cache.begin_background_quiesce();
            (epoch, conv_prep, shell_prep)
        };
        self.shell_cache
            .shell_write_queue()
            .notify_lifecycle_changed();
        self.run_dual_quiesce(epoch, conv_prep, shell_prep, 0, wait_deadline, now_ms)
    }

    fn run_dual_quiesce(
        &self,
        epoch: u64,
        conv_prep: ConvQuiescePrep,
        shell_prep: ShellQuiescePrep,
        deadline_ms: u64,
        wait_deadline: Instant,
        now_ms: u64,
    ) -> Result<FfiNativeQuiesceReport, FfiNativeClientError> {

        // Pause Pen failback timers/probes while this quiesce epoch is active (serialized under
        // `self.lifecycle` so a racing `resume_writes` can never be clobbered via TOCTOU).
        self.apply_if_epoch_current(epoch, false, || {
            self.pen.set_failback_paused(true);
            Ok(())
        })?;

        // Non-blockingly discard queued optional offloaded writes FIRST (0ms wait), then signal
        // BOTH SQLite pools concurrently at `t=0` so any in-flight DB worker write is interrupted
        // immediately before waiting within the shared `wait_deadline`.
        self.db_worker.clear_queued();

        let (conversations, conv_timed_out, shell_store, shell_timed_out) =
            self.drain_both_pools_bounded(conv_prep, shell_prep, deadline_ms, wait_deadline);
        self.db_worker.wait_idle_until(wait_deadline);

        // Fence every subsequent side effect by `lifecycle_epoch` so a concurrent/re-entrant
        // `resume_writes` can NEVER be clobbered back into Background or lose its commands.
        if self.is_epoch_current(epoch) {
            let _ = self
                .supervisor
                .set_lifecycle_phase(FfiSupervisorLifecyclePhase::Background, now_ms);
        }
        if self.is_epoch_current(epoch) {
            let _ = self.supervisor.on_background_quiesce(now_ms);
        }
        if self.is_epoch_current(epoch) {
            let _ = pump_quiesce_close_commands_internal(self, epoch, now_ms);
        }
        if self.is_epoch_current(epoch) {
            let _ = self.workspace.set_foreground(false);
        }
        if self.is_epoch_current(epoch) {
            let _ = self
                .thread_session
                .set_active_surface(FfiClientSurface::Background);
        }
        self.apply_if_epoch_current(epoch, false, || {
            self.pen.set_failback_paused(true);
            self.set_runtime_foreground(false)
        })?;

        Ok(self.build_quiesce_report(
            Some(epoch),
            conversations,
            conv_timed_out,
            shell_store,
            shell_timed_out,
        ))
    }

    fn drain_both_pools_bounded(
        &self,
        conv_prep: ConvQuiescePrep,
        shell_prep: ShellQuiescePrep,
        deadline_ms: u64,
        wait_deadline: Instant,
    ) -> (CacheQuiesceReport, bool, CacheQuiesceReport, bool) {
        enum PoolDrainWait {
            NotOpen,
            Running(mpsc::Receiver<CacheQuiesceReport>),
            SpawnFailed,
        }

        let (conv_cache, conv_gen, conv_nothing_open) = conv_prep;
        let (shell_store_arc, shell_gen, shell_closed) = shell_prep;

        // Fast path: if neither pool has an open handle, finish inline with zero threads spawned.
        if conv_cache.is_none() && shell_store_arc.is_none() {
            let c = self.conversation_cache.finish_background_quiesce(
                None,
                conv_gen,
                conv_nothing_open,
                deadline_ms,
            );
            let s = self.shell_cache.finish_background_quiesce(
                None,
                shell_gen,
                shell_closed,
                deadline_ms,
            );
            return (c, false, s, false);
        }

        let conv_cache_ref = conv_cache.clone();
        let shell_store_ref = shell_store_arc.clone();

        let conv_wait = match conv_cache {
            Some(cache) => {
                let (tx, rx) = mpsc::channel();
                let cache_handle = Arc::clone(&self.conversation_cache);
                match std::thread::Builder::new()
                    .name("goat-quiesce-conv".into())
                    .spawn(move || {
                        let rep = cache_handle.finish_background_quiesce(
                            Some(cache),
                            conv_gen,
                            conv_nothing_open,
                            deadline_ms,
                        );
                        let _ = tx.send(rep);
                    }) {
                    Ok(_) => PoolDrainWait::Running(rx),
                    Err(_) => PoolDrainWait::SpawnFailed,
                }
            }
            None => PoolDrainWait::NotOpen,
        };

        let shell_wait = match shell_store_arc {
            Some(store) => {
                let (tx, rx) = mpsc::channel();
                let shell_handle = Arc::clone(&self.shell_cache);
                match std::thread::Builder::new()
                    .name("goat-quiesce-shell".into())
                    .spawn(move || {
                        let rep = shell_handle.finish_background_quiesce(
                            Some(store),
                            shell_gen,
                            shell_closed,
                            deadline_ms,
                        );
                        let _ = tx.send(rep);
                    }) {
                    Ok(_) => PoolDrainWait::Running(rx),
                    Err(_) => PoolDrainWait::SpawnFailed,
                }
            }
            None => PoolDrainWait::NotOpen,
        };

        let (conversations, conv_timed_out) = match conv_wait {
            PoolDrainWait::Running(rx) => {
                let rem = wait_deadline.saturating_duration_since(Instant::now());
                match rx.recv_timeout(rem) {
                    Ok(rep) => (rep, false),
                    Err(_) => (
                        self.conversation_cache
                            .unfinished_quiesce_report_for(conv_cache_ref.as_ref(), conv_gen),
                        true,
                    ),
                }
            }
            PoolDrainWait::SpawnFailed => (
                self.conversation_cache
                    .unfinished_quiesce_report_for(conv_cache_ref.as_ref(), conv_gen),
                true,
            ),
            PoolDrainWait::NotOpen => (
                self.conversation_cache.finish_background_quiesce(
                    None,
                    conv_gen,
                    conv_nothing_open,
                    deadline_ms,
                ),
                false,
            ),
        };

        let (shell_store, shell_timed_out) = match shell_wait {
            PoolDrainWait::Running(rx) => {
                let rem = wait_deadline.saturating_duration_since(Instant::now());
                match rx.recv_timeout(rem) {
                    Ok(rep) => (rep, false),
                    Err(_) => (
                        CacheShellHandle::unfinished_quiesce_report_for(
                            shell_store_ref.as_ref(),
                            shell_gen,
                        ),
                        true,
                    ),
                }
            }
            PoolDrainWait::SpawnFailed => (
                CacheShellHandle::unfinished_quiesce_report_for(
                    shell_store_ref.as_ref(),
                    shell_gen,
                ),
                true,
            ),
            PoolDrainWait::NotOpen => (
                self.shell_cache.finish_background_quiesce(
                    None,
                    shell_gen,
                    shell_closed,
                    deadline_ms,
                ),
                false,
            ),
        };

        (conversations, conv_timed_out, shell_store, shell_timed_out)
    }

    pub(crate) fn resume_writes_internal(
        &self,
        now_ms: u64,
    ) -> Result<FfiNativeLifecycleReport, FfiNativeClientError> {
        let (epoch, conv_prep, shell_prep) = {
            let _life = self
                .lifecycle
                .lock()
                .map_err(|_| FfiNativeClientError::Poisoned)?;
            // Once terminal shutdown has started, reject resume so supervisor/failback/subscriptions
            // can never resurrect to Active while both SQLite pools are Closed.
            if self.shutdown_started.load(Ordering::SeqCst) {
                return Ok(FfiNativeLifecycleReport {
                    lifecycle_generation: self
                        .conversation_cache
                        .generation()
                        .max(self.shell_cache.generation()),
                    conversations_phase: CachePhase::Closed,
                    shell_store_phase: CachePhase::Closed,
                });
            }
            let epoch = self.lifecycle_epoch.fetch_add(1, Ordering::SeqCst) + 1;
            let conv_prep = self.conversation_cache.begin_resume_any();
            let shell_prep = self.shell_cache.begin_resume_any();

            // Re-enable pipeline persistence only after both pools have advanced their generation.
            self.cache_writes_enabled.store(true, Ordering::SeqCst);
            (epoch, conv_prep, shell_prep)
        };
        self.shell_cache
            .shell_write_queue()
            .notify_lifecycle_changed();

        // Call into `goat2-client-cache`, Pen failback, Supervisor, Workspace, and flush dirty
        // shell cards completely outside `self.lifecycle` for blocking/callback steps, while
        // serializing `failback_paused` and `runtime.foreground` flips under `self.lifecycle`
        // checked against `lifecycle_epoch` and `!shutdown_started`.
        let conv = self.conversation_cache.finish_resume(conv_prep);
        let shell = self.shell_cache.finish_resume(shell_prep);
        let still_valid =
            || self.is_epoch_current(epoch) && !self.shutdown_started.load(Ordering::SeqCst);
        self.apply_if_epoch_current(epoch, true, || {
            self.pen.set_failback_paused(false);
            let mut guard = self.lock_runtime()?;
            guard
                .deferred_supervisor_commands
                .retain(|cmd| !is_stale_quiesce_command(cmd));
            guard.runtime.set_foreground(true);
            Ok(())
        })?;
        if still_valid() {
            let _ = self
                .supervisor
                .set_lifecycle_phase(FfiSupervisorLifecyclePhase::Active, now_ms);
        }
        if still_valid() {
            let _ = self.workspace.set_foreground(true);
        }
        self.apply_if_epoch_current(epoch, true, || {
            self.pen.set_failback_paused(false);
            self.set_runtime_foreground(true)
        })?;
        if still_valid()
            && let Ok(surface) = self.current_surface_ffi()
        {
            let _ = self.thread_session.set_active_surface(surface);
        }
        if still_valid() {
            // Offload any dirty shell cards accumulated while backgrounded via `db_worker` so
            // foreground resume never stalls the OS lifecycle thread behind `shell_write_queue`.
            let has_dirty = self
                .lock_runtime()
                .map(|g| !g.dirty_shell_cards.is_empty())
                .unwrap_or(false);
            if has_dirty {
                self.db_worker.enqueue_flush_dirty_cards(&self.self_weak);
            }
        }

        Ok(FfiNativeLifecycleReport {
            lifecycle_generation: conv.generation.max(shell.generation),
            conversations_phase: conv.phase,
            shell_store_phase: shell.phase,
        })
    }

    pub(crate) fn trim_memory_internal(
        &self,
        keep_active_surface: bool,
    ) -> Result<FfiNativeTrimReport, FfiNativeClientError> {
        let engine_report =
            self.engine
                .trim_memory()
                .map_err(|e| FfiNativeClientError::SubsystemFailed {
                    subsystem: "engine".into(),
                    reason: e.to_string(),
                })?;

        let session_eviction = self
            .thread_session
            .evict_sessions_on_memory_warning(keep_active_surface)
            .map_err(|e| FfiNativeClientError::SubsystemFailed {
                subsystem: "thread_session".into(),
                reason: e.to_string(),
            })?;

        let evicted_markdown_sessions = self.trim_active_markdown(keep_active_surface)?;
        self.shrink_runtime()?;

        let conv_trim = self.conversation_cache.trim_memory();
        let shell_closed_readers = self.shell_cache.trim_memory().unwrap_or(0);

        Ok(FfiNativeTrimReport {
            engine_scopes: engine_report.scopes,
            evicted_sessions: session_eviction.evicted_thread_ids.len() as u32,
            evicted_markdown_sessions,
            conversations_trimmed: conv_trim.ran,
            shell_store_closed_readers: shell_closed_readers,
        })
    }

    pub(crate) fn shutdown_internal(
        &self,
        now_ms: u64,
    ) -> Result<FfiNativeQuiesceReport, FfiNativeClientError> {
        {
            let _life = self
                .lifecycle
                .lock()
                .map_err(|_| FfiNativeClientError::Poisoned)?;
            self.shutdown_started.store(true, Ordering::SeqCst);
            self.lifecycle_epoch.fetch_add(1, Ordering::SeqCst);
            self.cache_writes_enabled.store(false, Ordering::SeqCst);
            self.pen.set_failback_paused(true);
            self.set_runtime_foreground(false)?;
        }
        self.shell_cache
            .shell_write_queue()
            .notify_lifecycle_changed();
        // Release `self.lifecycle` BEFORE Pen shutdown, Supervisor transitions, and SQLite close so
        // re-entrant foreign wake/socket/supervisor callbacks can NEVER deadlock!
        self.pen.shutdown();
        self.db_worker.shutdown();
        let _ = self
            .supervisor
            .set_lifecycle_phase(FfiSupervisorLifecyclePhase::Background, now_ms);
        let _ = self.supervisor.on_background_quiesce(now_ms);
        let _ = self.workspace.set_foreground(false);
        let _ = self
            .thread_session
            .set_active_surface(FfiClientSurface::Background);

        let conversations = self.conversation_cache.shutdown();
        let shell_store = self.shell_cache.shutdown();
        if self.conversation_cache.open_connection_count() == 0
            && self.conversation_cache.active_transaction_count() == 0
            && self.shell_cache.open_connection_count() == 0
            && self.shell_cache.active_transaction_count() == 0
        {
            self.shutdown_complete.store(true, Ordering::SeqCst);
        }
        Ok(self.build_quiesce_report(None, conversations, false, shell_store, false))
    }

    fn build_quiesce_report(
        &self,
        expected_epoch: Option<u64>,
        mut conversations: CacheQuiesceReport,
        conv_timed_out: bool,
        mut shell_store: CacheQuiesceReport,
        shell_timed_out: bool,
    ) -> FfiNativeQuiesceReport {
        // NEVER acquire any facade or core engine mutex on a timed-out/spawn-failed pool.
        let (live_conv_open, live_conv_tx, live_conv_phase) = if conv_timed_out {
            (
                conversations.open_connections_after,
                conversations.active_transactions_after,
                CachePhase::Draining,
            )
        } else {
            (
                self.conversation_cache.open_connection_count(),
                self.conversation_cache.active_transaction_count(),
                self.conversation_cache.phase(),
            )
        };
        let (live_shell_open, live_shell_tx, live_shell_phase) = if shell_timed_out {
            (
                shell_store.open_connections_after,
                shell_store.active_transactions_after,
                CachePhase::Draining,
            )
        } else {
            (
                self.shell_cache.open_connection_count(),
                self.shell_cache.active_transaction_count(),
                self.shell_cache.phase(),
            )
        };

        let epoch_still_current = expected_epoch.is_none_or(|e| self.is_epoch_current(e));
        if !epoch_still_current {
            conversations.phase = live_conv_phase;
            shell_store.phase = live_shell_phase;
        }

        let total_open_connections_after = conversations
            .open_connections_after
            .max(live_conv_open)
            .saturating_add(shell_store.open_connections_after.max(live_shell_open));
        let total_active_transactions_after = conversations
            .active_transactions_after
            .max(live_conv_tx)
            .saturating_add(shell_store.active_transactions_after.max(live_shell_tx));

        let conv_quiescent = !conv_timed_out
            && matches!(
                conversations.phase,
                CachePhase::Quiescent | CachePhase::Closed
            )
            && matches!(live_conv_phase, CachePhase::Quiescent | CachePhase::Closed)
            && !conversations.resumed_during_drain
            && conversations.outcome != CacheQuiesceOutcome::Stale
            && conversations.close_failures == 0;
        let shell_quiescent = !shell_timed_out
            && matches!(
                shell_store.phase,
                CachePhase::Quiescent | CachePhase::Closed
            )
            && matches!(live_shell_phase, CachePhase::Quiescent | CachePhase::Closed)
            && !shell_store.resumed_during_drain
            && shell_store.outcome != CacheQuiesceOutcome::Stale
            && shell_store.close_failures == 0;

        // If `shutdown()` started while an initial open was still in flight (`shutdown_complete`
        // remained false), promote `shutdown_complete = true` once a subsequent drain/expiration
        // observes both pools cleanly `Closed` with zero open connections and zero active txs.
        if self.shutdown_started.load(Ordering::SeqCst)
            && !self.shutdown_complete.load(Ordering::SeqCst)
            && !conv_timed_out
            && !shell_timed_out
            && total_open_connections_after == 0
            && total_active_transactions_after == 0
            && conv_quiescent
            && shell_quiescent
            && live_conv_phase == CachePhase::Closed
            && live_shell_phase == CachePhase::Closed
        {
            self.shutdown_complete.store(true, Ordering::SeqCst);
        }
        let shutdown_in_progress = self.shutdown_started.load(Ordering::SeqCst)
            && !self.shutdown_complete.load(Ordering::SeqCst);

        let safe_to_suspend = epoch_still_current
            && !shutdown_in_progress
            && !conv_timed_out
            && !shell_timed_out
            && total_open_connections_after == 0
            && total_active_transactions_after == 0
            && conv_quiescent
            && shell_quiescent;

        FfiNativeQuiesceReport {
            conversations,
            shell_store,
            total_open_connections_after,
            total_active_transactions_after,
            safe_to_suspend,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_client_ffi::pen_bridge::pump_supervisor_commands_internal;
    use crate::native_client_ffi::types::default_native_client_config;
    use crate::supervisor_ffi::{
        FfiSupervisorChangeSignal, FfiSupervisorCommand, FfiSupervisorConnectionKind,
        FfiSupervisorDrainState, FfiSupervisorEvictionReason, FfiSupervisorHostInput,
        FfiSupervisorHostRole, FfiSupervisorListenerError, FfiSupervisorPeerReachability,
        FfiSupervisorRoutePreference, SupervisorChangeListener,
    };
    use std::sync::atomic::AtomicBool;

    #[test]
    fn r_p1_10_reentrant_resume_during_quiesce_purges_stale_background_commands_and_keeps_foreground()
     {
        struct ResumeOnSupervisorChange {
            inner: Arc<MegazordInner>,
            fired: AtomicBool,
        }
        impl SupervisorChangeListener for ResumeOnSupervisorChange {
            fn on_changes_available(
                &self,
                _signal: FfiSupervisorChangeSignal,
            ) -> Result<(), FfiSupervisorListenerError> {
                if !self.fired.swap(true, Ordering::SeqCst) {
                    let _ = self.inner.resume_writes_internal(2_500);
                }
                Ok(())
            }
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let conv_path = dir.path().join("lifecycle_r10.sqlite");
        let inner = MegazordInner::new(default_native_client_config(
            conv_path.to_string_lossy().into_owned(),
        ))
        .expect("inner");

        let _ = inner
            .supervisor
            .upsert_host(FfiSupervisorHostInput {
                environment_id: "env-life".into(),
                display_name: "Host".into(),
                role: FfiSupervisorHostRole::Linked,
                connection_kind: FfiSupervisorConnectionKind::Pen,
                is_hub: false,
                enabled: true,
                reachability: FfiSupervisorPeerReachability::Reachable,
                server_version: Some("0.2.0".into()),
                drain_state: FfiSupervisorDrainState::Active,
                route_preference: FfiSupervisorRoutePreference::Auto,
                direct_addresses: vec![],
                last_seen_ms: Some(1_000),
            })
            .expect("upsert");
        let _ = inner
            .supervisor
            .request_connect("env-life".into(), vec![], 1_000)
            .expect("dial");
        let _ = inner.supervisor.take_commands().expect("clear dial");
        let _ = inner.supervisor.drain_events(0).expect("drain events");

        let listener = Arc::new(ResumeOnSupervisorChange {
            inner: Arc::clone(&inner),
            fired: AtomicBool::new(false),
        });
        let _sub = inner
            .supervisor
            .subscribe(Arc::clone(&listener) as Arc<dyn SupervisorChangeListener>)
            .expect("subscribe");

        let report = inner
            .quiesce_and_close_internal(20, 2_000)
            .expect("quiesce");
        assert!(listener.fired.load(Ordering::SeqCst));
        assert!(!report.safe_to_suspend);
        assert!(
            !inner.pen.is_failback_paused(),
            "failback_paused must stay false after winning resume_writes"
        );
        assert!(
            inner
                .lock_runtime()
                .expect("runtime")
                .runtime
                .is_foreground(),
            "runtime foreground must stay true after winning resume_writes"
        );

        let pumped = pump_supervisor_commands_internal(&inner, 2_600).expect("pump");
        assert!(
            !pumped.iter().any(|c| matches!(
                c,
                FfiSupervisorCommand::CloseSocket {
                    reason: FfiSupervisorEvictionReason::Background,
                    ..
                }
            )),
            "pumped commands must contain ZERO stale Background CloseSocket: {pumped:?}"
        );
        assert!(
            !pumped
                .iter()
                .any(|c| matches!(c, FfiSupervisorCommand::FreezeSubscriptions { .. })),
            "pumped commands must contain ZERO stale FreezeSubscriptions: {pumped:?}"
        );
    }

    #[test]
    fn r_p1_10_concurrent_quiesce_and_resume_preserve_winning_epoch_failback_and_foreground() {
        use std::sync::Barrier;

        let dir = tempfile::tempdir().expect("tempdir");
        let conv_path = dir.path().join("lifecycle_race_barrier.sqlite");
        let inner = MegazordInner::new(default_native_client_config(
            conv_path.to_string_lossy().into_owned(),
        ))
        .expect("inner");

        // 1. Deterministic stale-epoch rejection under `apply_if_epoch_current`.
        let _ = inner.resume_writes_internal(100).expect("resume");
        let current_epoch = inner.lifecycle_epoch.load(Ordering::SeqCst);
        assert!(current_epoch >= 1);
        let applied = inner
            .apply_if_epoch_current(current_epoch - 1, false, || {
                inner.pen.set_failback_paused(true);
                inner.set_runtime_foreground(false)
            })
            .expect("stale apply");
        assert!(!applied, "stale epoch must never flip failback/foreground");
        assert!(!inner.pen.is_failback_paused());
        assert!(
            inner
                .lock_runtime()
                .expect("runtime")
                .runtime
                .is_foreground()
        );

        // 2. Concurrent quiesce vs resume racing across 40 synchronized rounds: whichever epoch
        // won (`cache_writes_enabled`) MUST match `pen.is_failback_paused()` and `is_foreground()`.
        for iter in 0..40u64 {
            let barrier = Arc::new(Barrier::new(2));
            let b1 = Arc::clone(&barrier);
            let i1 = Arc::clone(&inner);
            let t_quiesce = std::thread::spawn(move || {
                b1.wait();
                let _ = i1.quiesce_and_close_internal(0, 1_000 + iter * 10);
            });
            let b2 = Arc::clone(&barrier);
            let i2 = Arc::clone(&inner);
            let t_resume = std::thread::spawn(move || {
                b2.wait();
                let _ = i2.resume_writes_internal(1_005 + iter * 10);
            });
            t_quiesce.join().expect("join quiesce");
            t_resume.join().expect("join resume");

            let resumed_won = inner.cache_writes_enabled.load(Ordering::SeqCst);
            let failback_paused = inner.pen.is_failback_paused();
            let is_fg = inner
                .lock_runtime()
                .expect("runtime")
                .runtime
                .is_foreground();
            assert_eq!(
                failback_paused, !resumed_won,
                "iter {iter}: failback_paused ({failback_paused}) diverged from winning epoch (resumed={resumed_won})"
            );
            assert_eq!(
                is_fg, resumed_won,
                "iter {iter}: runtime.is_foreground ({is_fg}) diverged from winning epoch (resumed={resumed_won})"
            );
        }
    }

    #[test]
    fn r_p1_10_resume_preserves_deferred_hidden_tab_freeze_while_purging_app_background_freeze() {
        use crate::supervisor_ffi::FfiSupervisorFreezeReason;

        let dir = tempfile::tempdir().expect("tempdir");
        let conv_path = dir.path().join("lifecycle_hidden_tab.sqlite");
        let inner = MegazordInner::new(default_native_client_config(
            conv_path.to_string_lossy().into_owned(),
        ))
        .expect("inner");

        // Hide tab (emits FreezeSubscriptions { HiddenTab }), then quiesce (moves HiddenTab into
        // deferred_supervisor_commands) and resume_writes.
        inner.supervisor.set_tab_visible(false).expect("hide tab");
        let _ = inner
            .quiesce_and_close_internal(20, 1_000)
            .expect("quiesce");
        // Also inject a stale AppBackground freeze alongside HiddenTab to prove selective purge.
        {
            let mut guard = inner.lock_runtime().expect("runtime");
            guard.push_deferred_supervisor_command(FfiSupervisorCommand::FreezeSubscriptions {
                reason: FfiSupervisorFreezeReason::AppBackground,
            });
        }

        let _ = inner.resume_writes_internal(2_000).expect("resume");
        let pumped = pump_supervisor_commands_internal(&inner, 2_100).expect("pump");
        assert!(
            pumped.iter().any(|c| matches!(
                c,
                FfiSupervisorCommand::FreezeSubscriptions {
                    reason: FfiSupervisorFreezeReason::HiddenTab
                }
            )),
            "HiddenTab FreezeSubscriptions must survive resume_writes: {pumped:?}"
        );
        assert!(
            !pumped.iter().any(|c| matches!(
                c,
                FfiSupervisorCommand::FreezeSubscriptions {
                    reason: FfiSupervisorFreezeReason::AppBackground
                        | FfiSupervisorFreezeReason::AppResigning
                }
            )),
            "AppBackground/AppResigning FreezeSubscriptions must be purged on resume_writes: {pumped:?}"
        );
    }

    #[test]
    fn r1_resume_during_pre_quiesce_shell_flush_wakes_immediately_without_epoch_inversion() {
        use std::sync::{Condvar, Mutex};

        let dir = tempfile::tempdir().expect("tempdir");
        let conv_path = dir.path().join("lifecycle_flush_race.sqlite");
        let inner = MegazordInner::new(default_native_client_config(
            conv_path.to_string_lossy().into_owned(),
        ))
        .expect("inner");

        // Block `goat-shell-writer` inside a gate job so `quiesce_and_close_internal(500)` enters
        // `wait_drained_until_while`.
        let gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
        let g_worker = Arc::clone(&gate);
        inner.shell_cache.shell_write_queue().enqueue(move || {
            let (m, cv) = &*g_worker;
            let mut st = m.lock().expect("gate lock");
            st.0 = true;
            cv.notify_all();
            while !st.1 {
                let (next, _) = cv.wait_timeout(st, Duration::from_secs(5)).expect("wait");
                st = next;
            }
        });
        {
            let (m, cv) = &*gate;
            let mut st = m.lock().expect("gate lock");
            while !st.0 {
                st = cv.wait(st).expect("wait started");
            }
        }

        // Start `quiesce_and_close_internal(500)` on a worker thread, then fire `resume_writes`
        // while it is waiting on `wait_drained_until_while`.
        let i_q = Arc::clone(&inner);
        let q_handle = std::thread::spawn(move || {
            let t0 = Instant::now();
            let rep = i_q
                .quiesce_and_close_internal(500, 1_000)
                .expect("quiesce");
            (rep, t0.elapsed())
        });

        // Give quiesce a brief moment to enter `wait_drained_until_while`, then resume!
        // discipline-allow: test-fixed-sleep overlap so resume_writes interrupts quiesce during wait_drained_until_while
        std::thread::sleep(Duration::from_millis(20));
        let _ = inner.resume_writes_internal(1_050).expect("resume");

        let (q_rep, elapsed) = q_handle.join().expect("join quiesce");

        // Release gate job so `goat-shell-writer` exits cleanly.
        {
            let (m, cv) = &*gate;
            let mut st = m.lock().expect("gate lock");
            st.1 = true;
            cv.notify_all();
        }

        assert!(
            elapsed < Duration::from_millis(200),
            "resume_writes must wake quiesce's pre-flush wait immediately without stalling 250ms+: {elapsed:?}"
        );
        assert!(
            !q_rep.safe_to_suspend,
            "superseded quiesce must return safe_to_suspend=false: {q_rep:?}"
        );
        assert!(
            inner.cache_writes_enabled.load(Ordering::SeqCst),
            "winning resume_writes must keep cache_writes_enabled=true"
        );
        assert!(
            !inner.pen.is_failback_paused(),
            "winning resume_writes must keep failback_paused=false"
        );
        assert!(
            inner
                .lock_runtime()
                .expect("runtime")
                .runtime
                .is_foreground(),
            "winning resume_writes must keep runtime foreground=true"
        );
    }
}
