//! UniFFI megazord facade for `M1-D` (`WorkspaceHandle` & workspace/thread-session views).
//!
//! Disjoint lane ownership: `M1-D` owns `crates/goat2-client-ffi/src/workspace_ffi/**`.
//! Registered via `pub mod workspace_ffi;` in `lib.rs` (no root glob re-exports).
//!
//! Locking & panic-containment contract:
//! - One unified `state` lock holds `WorkspaceCore`, the active listener slot, `wake_armed`, and
//!   a monotonic `wake_generation` so subscribe/unsubscribe/drain/wake transitions are atomic with
//!   zero lost wakes and zero stale re-arms across concurrent drain cycles.
//! - Foreign `WorkspaceChangeListener::on_changes_available` and foreign listener `Drop` always
//!   execute with zero locks held, wrapped in `catch_unwind(AssertUnwindSafe(...))`.
//! - Listener errors or panics increment `listener_failures` and re-arm only if `wake_generation`
//!   still matches the failed wake cycle.
//! - A poisoned `state` lock refuses all subsequent calls with `FfiWorkspaceError::Poisoned`.
//! - All exported calls are synchronous (`bindgen.rs` forbids `async` / `suspend fun`).

pub mod convert_session;
pub mod convert_workspace;
pub mod error;
pub mod records;
mod state;

#[cfg(test)]
mod tests;

pub use error::{
    FfiWorkspaceChangeSignal, FfiWorkspaceError, FfiWorkspaceListenerError, WorkspaceChangeListener,
};
pub use goat2_client_core::workspace::WorkspaceError;
pub use records::{
    FfiApprovalResponseCapability, FfiAskOption, FfiAskQuestion, FfiConversationItem,
    FfiConversationItemKind, FfiFocusState, FfiOwnershipFilter, FfiPendingApprovalCard,
    FfiPendingAskCard, FfiProjectGroupView, FfiProjectGroupingMode, FfiProjectKey,
    FfiProjectRecord, FfiStreamApplyOutcome, FfiStreamApplyStatus, FfiStreamingDelta,
    FfiThreadListFilter, FfiThreadListSnapshot, FfiThreadSessionKey, FfiThreadSessionSnapshot,
    FfiThreadSortMode, FfiThreadStatus, FfiThreadSummary, FfiTurnLifecycleStatus,
    FfiWorkspaceChange, FfiWorkspaceChangeBatch, FfiWorkspaceHandleStats, FfiWorkspaceTab,
};

use goat2_client_core::CHANGE_OVERHEAD_BYTES;
use goat2_client_core::contracts::DEFAULT_DRAIN_BATCH_BYTES;
use goat2_client_core::workspace::WorkspaceCore;
use state::{HandleState, PendingWake, lock_state};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Default pull-drain byte budget (`64 KiB`), shared with `M1-0` contracts.
pub const WORKSPACE_DEFAULT_DRAIN_BATCH_BYTES: u64 = DEFAULT_DRAIN_BATCH_BYTES;
/// Maximum byte budget accepted by a single `drain_changes` call (`8 MiB`).
pub const WORKSPACE_MAX_DRAIN_BATCH_BYTES: u64 = 8 * 1024 * 1024;
/// Maximum records accepted in a single `reset_workspace` batch.
pub const WORKSPACE_MAX_RESET_ITEMS: usize = 65_536;

/// Alias matching the `M1-0` scaffold doc name (`WorkspaceStoreHandle`).
pub type WorkspaceStoreHandle = WorkspaceHandle;

/// Lock-safe, panic-contained UniFFI handle for workspace projections & thread detail sessions.
#[derive(uniffi::Object)]
pub struct WorkspaceHandle {
    state: Mutex<HandleState>,
    listener_failures: AtomicU64,
}

impl std::fmt::Debug for WorkspaceHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkspaceHandle").finish_non_exhaustive()
    }
}

impl WorkspaceHandle {
    fn read<R>(&self, f: impl FnOnce(&WorkspaceCore) -> R) -> Result<R, FfiWorkspaceError> {
        let guard = lock_state(&self.state)?;
        Ok(f(&guard.core))
    }

    fn mutate<R>(
        &self,
        f: impl FnOnce(&mut WorkspaceCore) -> Result<R, FfiWorkspaceError>,
    ) -> Result<R, FfiWorkspaceError> {
        let (out, wake) = {
            let mut guard = lock_state(&self.state)?;
            let out = f(&mut guard.core)?;
            let wake = guard.take_wake();
            (out, wake)
        };
        if let Some(pending) = wake {
            self.deliver_wake(pending)?;
        }
        Ok(out)
    }

    fn drop_listener_safely(&self, listener: Arc<dyn WorkspaceChangeListener>) {
        if catch_unwind(AssertUnwindSafe(move || drop(listener))).is_err() {
            self.listener_failures.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn deliver_wake(&self, pending: PendingWake) -> Result<(), FfiWorkspaceError> {
        let PendingWake {
            listener,
            signal,
            generation,
        } = pending;
        let delivered = matches!(
            catch_unwind(AssertUnwindSafe(|| listener.on_changes_available(signal))),
            Ok(Ok(()))
        );
        // Drop foreign listener Arc outside every lock with panic containment.
        self.drop_listener_safely(listener);
        if !delivered {
            self.listener_failures.fetch_add(1, Ordering::Relaxed);
            lock_state(&self.state)?.rearm_if_generation(generation);
        }
        Ok(())
    }

    /// As the `publish_lifecycle` of the supervisor: `is_current` is checked under the lock that publishes.
    pub(crate) fn set_foreground_if(
        &self,
        foreground: bool,
        is_current: impl FnOnce() -> bool,
    ) -> Result<(), FfiWorkspaceError> {
        self.mutate(|core| {
            if is_current() {
                core.set_foreground(foreground);
            }
            Ok(())
        })
    }

    /// Crate-internal streaming activity upsert that preserves existing user/host metadata
    /// (`project_id`, `pinned`, `folder_key`, `archived`, `machine_id`, `created_at_ms`, etc.)
    /// when updating a thread already tracked in `WorkspaceCore`.
    pub(crate) fn upsert_thread_preserving_metadata(
        &self,
        incoming: FfiThreadSummary,
        explicit_title: bool,
    ) -> Result<bool, FfiWorkspaceError> {
        let incoming_core: goat2_client_core::workspace::ThreadSummary = incoming.into();
        self.mutate(|core| {
            let key = incoming_core.key();
            let merged = if let Some(existing) = core.get_thread(&key) {
                let mut updated = existing.clone();
                if explicit_title && !incoming_core.title.is_empty() {
                    updated.title = incoming_core.title;
                }
                updated.status = incoming_core.status;
                updated.unread = incoming_core.unread;
                updated.has_pending_approvals = incoming_core.has_pending_approvals;
                updated.pending_approval_count = incoming_core.pending_approval_count;
                updated.updated_at_ms = updated.updated_at_ms.max(incoming_core.updated_at_ms);
                updated.last_prompt_at_ms =
                    match (updated.last_prompt_at_ms, incoming_core.last_prompt_at_ms) {
                        (Some(a), Some(b)) => Some(a.max(b)),
                        (a, b) => a.or(b),
                    };
                updated
            } else {
                incoming_core
            };
            core.upsert_thread(merged).map_err(Into::into)
        })
    }
}

#[uniffi::export]
impl WorkspaceHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(HandleState::new()),
            listener_failures: AtomicU64::new(0),
        })
    }

    pub fn subscribe(
        &self,
        listener: Arc<dyn WorkspaceChangeListener>,
    ) -> Result<u64, FfiWorkspaceError> {
        let result = {
            let mut guard = lock_state(&self.state)?;
            if guard.listener.is_some() {
                Err(listener)
            } else {
                guard.next_listener_id = guard.next_listener_id.saturating_add(1);
                let id = guard.next_listener_id;
                guard.listener = Some((id, listener));
                guard.wake_armed = true;
                guard.wake_generation = guard.wake_generation.saturating_add(1);
                let wake = guard.take_wake();
                Ok((id, wake))
            }
        };
        match result {
            Err(rejected_listener) => {
                self.drop_listener_safely(rejected_listener);
                Err(FfiWorkspaceError::ChangeListenerTaken)
            }
            Ok((id, wake)) => {
                if let Some(pending) = wake {
                    self.deliver_wake(pending)?;
                }
                Ok(id)
            }
        }
    }

    pub fn unsubscribe(&self, subscription_id: u64) -> Result<bool, FfiWorkspaceError> {
        let dropped = {
            let mut guard = lock_state(&self.state)?;
            if guard
                .listener
                .as_ref()
                .is_some_and(|(id, _)| *id == subscription_id)
            {
                let old = guard.listener.take().map(|(_, cb)| cb);
                guard.wake_armed = true;
                guard.wake_generation = guard.wake_generation.saturating_add(1);
                old
            } else {
                None
            }
        };
        let removed = dropped.is_some();
        if let Some(listener) = dropped {
            self.drop_listener_safely(listener);
        }
        Ok(removed)
    }

    pub fn drain_changes(
        &self,
        byte_budget: u64,
    ) -> Result<FfiWorkspaceChangeBatch, FfiWorkspaceError> {
        let budget = if byte_budget == 0 {
            WORKSPACE_DEFAULT_DRAIN_BATCH_BYTES
        } else {
            byte_budget.clamp(CHANGE_OVERHEAD_BYTES, WORKSPACE_MAX_DRAIN_BATCH_BYTES)
        };
        let mut guard = lock_state(&self.state)?;
        let batch = guard.core.drain_changes(budget);
        if !batch.has_more {
            guard.wake_armed = true;
            guard.wake_generation = guard.wake_generation.saturating_add(1);
        }
        Ok(batch.into())
    }

    pub fn stats(&self) -> Result<FfiWorkspaceHandleStats, FfiWorkspaceError> {
        let guard = lock_state(&self.state)?;
        let core_stats = guard.core.stats();
        let listener_attached = guard.listener.is_some();
        drop(guard);
        Ok(FfiWorkspaceHandleStats {
            revision: core_stats.revision,
            project_count: core_stats.project_count,
            thread_count: core_stats.thread_count,
            open_sessions: core_stats.open_sessions,
            pending_changes: core_stats.pending_changes,
            deferred_dirty_scopes: core_stats.deferred_dirty_scopes,
            suppressed_frozen_events: core_stats.suppressed_frozen_events,
            listener_attached,
            listener_failures: self.listener_failures.load(Ordering::Relaxed),
        })
    }

    pub fn focus_state(&self) -> Result<FfiFocusState, FfiWorkspaceError> {
        self.read(|core| core.focus_state().into())
    }

    pub fn set_foreground(&self, foreground: bool) -> Result<(), FfiWorkspaceError> {
        self.set_foreground_if(foreground, || true)
    }

    pub fn reset_workspace(
        &self,
        projects: Vec<FfiProjectRecord>,
        threads: Vec<FfiThreadSummary>,
    ) -> Result<u64, FfiWorkspaceError> {
        let total = projects.len().saturating_add(threads.len());
        if total > WORKSPACE_MAX_RESET_ITEMS {
            return Err(FfiWorkspaceError::BatchTooLarge {
                count: total as u64,
                max: WORKSPACE_MAX_RESET_ITEMS as u64,
            });
        }
        let core_projects = projects.into_iter().map(Into::into).collect();
        let core_threads = threads.into_iter().map(Into::into).collect();
        self.mutate(|core| {
            core.reset_workspace(core_projects, core_threads)
                .map_err(Into::into)
        })
    }

    pub fn upsert_project(&self, project: FfiProjectRecord) -> Result<bool, FfiWorkspaceError> {
        let project = project.into();
        self.mutate(|core| core.upsert_project(project).map_err(Into::into))
    }

    pub fn remove_project(&self, key: FfiProjectKey) -> Result<bool, FfiWorkspaceError> {
        let key = key.into();
        self.mutate(|core| core.remove_project(key).map_err(Into::into))
    }

    pub fn set_thread_pinned(
        &self,
        key: FfiThreadSessionKey,
        pinned: bool,
        pinned_at_ms: Option<i64>,
        pin_order_key: Option<String>,
    ) -> Result<bool, FfiWorkspaceError> {
        let key = key.into();
        self.mutate(|core| {
            core.set_thread_pinned(key, pinned, pinned_at_ms, pin_order_key)
                .map_err(Into::into)
        })
    }

    pub fn set_thread_archived(
        &self,
        key: FfiThreadSessionKey,
        archived: bool,
        archived_at_ms: Option<i64>,
    ) -> Result<bool, FfiWorkspaceError> {
        let key = key.into();
        self.mutate(|core| {
            core.set_thread_archived(key, archived, archived_at_ms)
                .map_err(Into::into)
        })
    }

    pub fn project_groups(
        &self,
        preferred_environment_id: Option<String>,
        include_archived: bool,
    ) -> Result<Vec<FfiProjectGroupView>, FfiWorkspaceError> {
        self.read(|core| {
            core.project_groups(preferred_environment_id.as_deref(), include_archived)
                .into_iter()
                .map(Into::into)
                .collect()
        })
    }

    pub fn reset_session(
        &self,
        snapshot: FfiThreadSessionSnapshot,
        force: bool,
    ) -> Result<u64, FfiWorkspaceError> {
        let snapshot = snapshot.into();
        self.mutate(|core| core.reset_session(snapshot, force).map_err(Into::into))
    }

    pub fn close_session(&self, key: FfiThreadSessionKey) -> Result<bool, FfiWorkspaceError> {
        let key = key.into();
        self.mutate(|core| core.close_session(key).map_err(Into::into))
    }

    pub fn apply_streaming_delta(
        &self,
        key: FfiThreadSessionKey,
        delta: FfiStreamingDelta,
    ) -> Result<FfiStreamApplyOutcome, FfiWorkspaceError> {
        let key = key.into();
        let delta = delta.into();
        self.mutate(|core| {
            core.apply_streaming_delta(key, delta)
                .map(Into::into)
                .map_err(Into::into)
        })
    }
}

/// Not called by an app today, so not exported.
impl WorkspaceHandle {
    pub fn drain_changes_default(&self) -> Result<FfiWorkspaceChangeBatch, FfiWorkspaceError> {
        self.drain_changes(WORKSPACE_DEFAULT_DRAIN_BATCH_BYTES)
    }

    pub fn set_active_tab(&self, tab: FfiWorkspaceTab) -> Result<(), FfiWorkspaceError> {
        self.mutate(|core| {
            core.set_active_tab(tab.into());
            Ok(())
        })
    }

    pub fn set_tab_frozen(
        &self,
        tab: FfiWorkspaceTab,
        frozen: bool,
    ) -> Result<(), FfiWorkspaceError> {
        self.mutate(|core| {
            core.set_tab_frozen(tab.into(), frozen);
            Ok(())
        })
    }

    pub fn set_active_thread(
        &self,
        key: Option<FfiThreadSessionKey>,
    ) -> Result<(), FfiWorkspaceError> {
        self.mutate(|core| {
            core.set_active_thread(key.map(Into::into))
                .map_err(Into::into)
        })
    }

    pub fn set_project_grouping_mode(
        &self,
        mode: FfiProjectGroupingMode,
    ) -> Result<(), FfiWorkspaceError> {
        self.mutate(|core| {
            core.set_project_grouping_mode(mode.into());
            Ok(())
        })
    }

    pub fn set_group_scratch_projects(&self, enabled: bool) -> Result<(), FfiWorkspaceError> {
        self.mutate(|core| {
            core.set_group_scratch_projects(enabled);
            Ok(())
        })
    }

    pub fn set_project_pinned(
        &self,
        key: FfiProjectKey,
        pinned_at_ms: Option<i64>,
    ) -> Result<bool, FfiWorkspaceError> {
        let key = key.into();
        self.mutate(|core| {
            core.set_project_pinned(key, pinned_at_ms)
                .map_err(Into::into)
        })
    }

    pub fn set_project_archived(
        &self,
        key: FfiProjectKey,
        archived_at_ms: Option<i64>,
    ) -> Result<bool, FfiWorkspaceError> {
        let key = key.into();
        self.mutate(|core| {
            core.set_project_archived(key, archived_at_ms)
                .map_err(Into::into)
        })
    }

    pub fn upsert_thread(&self, thread: FfiThreadSummary) -> Result<bool, FfiWorkspaceError> {
        let thread = thread.into();
        self.mutate(|core| core.upsert_thread(thread).map_err(Into::into))
    }

    pub fn remove_thread(&self, key: FfiThreadSessionKey) -> Result<bool, FfiWorkspaceError> {
        let key = key.into();
        self.mutate(|core| core.remove_thread(key).map_err(Into::into))
    }

    pub fn set_thread_folder(
        &self,
        key: FfiThreadSessionKey,
        folder_key: Option<String>,
    ) -> Result<bool, FfiWorkspaceError> {
        let key = key.into();
        self.mutate(|core| core.set_thread_folder(key, folder_key).map_err(Into::into))
    }

    pub fn query_threads(
        &self,
        filter: FfiThreadListFilter,
    ) -> Result<FfiThreadListSnapshot, FfiWorkspaceError> {
        let filter = filter.into();
        self.read(|core| core.query_threads(&filter).into())
    }

    pub fn get_session_snapshot(
        &self,
        key: FfiThreadSessionKey,
    ) -> Result<Option<FfiThreadSessionSnapshot>, FfiWorkspaceError> {
        let key = key.into();
        self.read(|core| core.get_session_snapshot(&key).map(Into::into))
    }

    pub fn upsert_session_item(
        &self,
        key: FfiThreadSessionKey,
        item: FfiConversationItem,
    ) -> Result<bool, FfiWorkspaceError> {
        let key = key.into();
        let item = item.into();
        self.mutate(|core| core.upsert_session_item(key, item).map_err(Into::into))
    }

    pub fn remove_session_item(
        &self,
        key: FfiThreadSessionKey,
        item_id: String,
    ) -> Result<bool, FfiWorkspaceError> {
        let key = key.into();
        self.mutate(|core| core.remove_session_item(key, item_id).map_err(Into::into))
    }

    pub fn set_turn_status(
        &self,
        key: FfiThreadSessionKey,
        turn_id: Option<String>,
        status: FfiTurnLifecycleStatus,
        error_message: Option<String>,
    ) -> Result<bool, FfiWorkspaceError> {
        let key = key.into();
        self.mutate(|core| {
            core.set_turn_status(key, turn_id, status.into(), error_message)
                .map_err(Into::into)
        })
    }

    pub fn upsert_pending_approval(
        &self,
        key: FfiThreadSessionKey,
        approval: FfiPendingApprovalCard,
    ) -> Result<bool, FfiWorkspaceError> {
        let key = key.into();
        let approval = approval.into();
        self.mutate(|core| {
            core.upsert_pending_approval(key, approval)
                .map_err(Into::into)
        })
    }

    pub fn resolve_pending_approval(
        &self,
        key: FfiThreadSessionKey,
        request_id: String,
    ) -> Result<bool, FfiWorkspaceError> {
        let key = key.into();
        self.mutate(|core| {
            core.resolve_pending_approval(key, request_id)
                .map_err(Into::into)
        })
    }

    pub fn upsert_pending_ask(
        &self,
        key: FfiThreadSessionKey,
        ask: FfiPendingAskCard,
    ) -> Result<bool, FfiWorkspaceError> {
        let key = key.into();
        let ask = ask.into();
        self.mutate(|core| core.upsert_pending_ask(key, ask).map_err(Into::into))
    }

    pub fn resolve_pending_ask(
        &self,
        key: FfiThreadSessionKey,
        request_id: String,
    ) -> Result<bool, FfiWorkspaceError> {
        let key = key.into();
        self.mutate(|core| {
            core.resolve_pending_ask(key, request_id)
                .map_err(Into::into)
        })
    }
}

/// Default pull-drain batch budget (`64 KiB`) exposed for Swift and Kotlin callers.
pub fn workspace_default_drain_batch_bytes() -> u64 {
    WORKSPACE_DEFAULT_DRAIN_BATCH_BYTES
}
