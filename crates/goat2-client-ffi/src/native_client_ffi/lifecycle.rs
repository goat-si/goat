//! Coordinated dual-SQLite `0xdead10cc` suspension lifecycle & memory-trim orchestration (`M1-INT`).
//!
//! Coordinates BOTH `ConversationCache` (`conversations.sqlite`) and `CacheShellHandle`
//! (`shell-store.sqlite`) together with `SupervisorHandle`, `WorkspaceHandle`, `ThreadSessionHandle`,
//! `ClientCoreEngine`, and active `StreamingMarkdownSession` under a strict non-nested lock order.

use std::sync::atomic::Ordering;

use crate::cache::{CacheLifecycleOutcome, CacheQuiesceReport};
use crate::supervisor_ffi::FfiSupervisorLifecyclePhase;
use crate::thread_session_ffi::FfiClientSurface;

use super::pipeline::MegazordInner;
use super::types::{
    FfiNativeClientError, FfiNativeLifecycleReport, FfiNativeQuiesceReport, FfiNativeTrimReport,
};

impl MegazordInner {
    pub(crate) fn will_resign_active_internal(
        &self,
        now_ms: u64,
    ) -> Result<FfiNativeLifecycleReport, FfiNativeClientError> {
        // Disable speculative/optional background pipeline SQLite writes immediately.
        self.cache_writes_enabled.store(false, Ordering::SeqCst);

        let _ = self
            .supervisor
            .set_lifecycle_phase(FfiSupervisorLifecyclePhase::Resigning, now_ms);

        let conv = self.conversation_cache.will_resign_active();
        let shell = self.shell_cache.will_resign_active();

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
        // Gate off ALL pipeline SQLite persistence BEFORE closing either connection pool so a
        // concurrent socket ingress frame can never lazily reopen a WAL connection during drain.
        self.cache_writes_enabled.store(false, Ordering::SeqCst);

        // Flush any dirty in-memory shell cards ONLY if not already closed/backgrounded? No: once
        // entering background, prioritize closing every file descriptor cleanly for 0xdead10cc.
        let _ = self.supervisor.on_background_quiesce(now_ms);
        let _ = self.workspace.set_foreground(false);
        let _ = self
            .thread_session
            .set_active_surface(FfiClientSurface::Background);
        self.set_runtime_foreground(false)?;

        let conversations = if deadline_ms == 0 {
            let _ = self.conversation_cache.did_enter_background();
            self.conversation_cache.background_time_expiring()
        } else {
            self.conversation_cache.did_enter_background()
        };

        let shell_gen = self.shell_cache.generation();
        let shell_store = self.shell_cache.quiesce_and_close(shell_gen, deadline_ms);

        Ok(build_quiesce_report(conversations, shell_store))
    }

    pub(crate) fn background_time_expiring_internal(
        &self,
        now_ms: u64,
    ) -> Result<FfiNativeQuiesceReport, FfiNativeClientError> {
        self.cache_writes_enabled.store(false, Ordering::SeqCst);
        let _ = self.supervisor.on_background_quiesce(now_ms);
        self.set_runtime_foreground(false)?;

        let conversations = self.conversation_cache.background_time_expiring();
        let shell_store = self.shell_cache.background_time_expiring();

        Ok(build_quiesce_report(conversations, shell_store))
    }

    pub(crate) fn resume_writes_internal(
        &self,
        now_ms: u64,
    ) -> Result<FfiNativeLifecycleReport, FfiNativeClientError> {
        let mut conv = self.conversation_cache.will_enter_foreground();
        if conv.outcome == CacheLifecycleOutcome::NoChange {
            conv = self.conversation_cache.did_become_active();
        }
        let mut shell = self.shell_cache.will_enter_foreground();
        if shell.outcome == CacheLifecycleOutcome::NoChange {
            shell = self.shell_cache.did_become_active();
        }

        // Re-enable pipeline persistence only after both pools have advanced their generation.
        self.cache_writes_enabled.store(true, Ordering::SeqCst);

        let _ = self
            .supervisor
            .set_lifecycle_phase(FfiSupervisorLifecyclePhase::Active, now_ms);
        let _ = self.workspace.set_foreground(true);
        self.set_runtime_foreground(true)?;
        if let Ok(surface) = self.current_surface_ffi() {
            let _ = self.thread_session.set_active_surface(surface);
        }

        // Flush any dirty shell cards accumulated while backgrounded now that both pools resumed.
        let _ = self.flush_dirty_shell_cards_internal();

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
        self.cache_writes_enabled.store(false, Ordering::SeqCst);
        self.pen.shutdown();
        let _ = self.supervisor.on_background_quiesce(now_ms);
        self.set_runtime_foreground(false)?;

        let conversations = self.conversation_cache.shutdown();
        let shell_store = self.shell_cache.shutdown();
        Ok(build_quiesce_report(conversations, shell_store))
    }
}

fn build_quiesce_report(
    conversations: CacheQuiesceReport,
    shell_store: CacheQuiesceReport,
) -> FfiNativeQuiesceReport {
    let total_open_connections_after = conversations
        .open_connections_after
        .saturating_add(shell_store.open_connections_after);
    let total_active_transactions_after = conversations
        .active_transactions_after
        .saturating_add(shell_store.active_transactions_after);
    let safe_to_suspend = total_open_connections_after == 0
        && total_active_transactions_after == 0
        && conversations.close_failures == 0
        && shell_store.close_failures == 0;

    FfiNativeQuiesceReport {
        conversations,
        shell_store,
        total_open_connections_after,
        total_active_transactions_after,
        safe_to_suspend,
    }
}
