//! Lock-safe, panic-contained synchronous UniFFI handle for Priority Inbox & Thread Sessions.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use goat2_client_core::activity::{
    ActivityInboxStore, ActivityItemKey, SessionDeltaMeta, TaggedDeltaInput, TaggedEnqueueOutcome,
    TaggedSessionDeltaPacket, ThreadSessionCoalescer,
};
use goat2_client_core::contracts::DEFAULT_DRAIN_BATCH_BYTES;
use goat2_client_core::feed_projection::ThreadReplayBackfillStore;
use goat2_client_core::ingest::{HostFrameRouteKind, parse_and_route_host_frame};
use goat2_client_core::routing::WireMachineRef;

use crate::internal_delivery_ffi::{FfiHostFrameParseError, FfiNormalizedHostFrame};

use crate::thread_session_ffi::backfill_types::{
    FfiBackfillMachineRef, FfiHistoryBackfillApplyResult, FfiHistoryBackfillCommand,
    FfiThreadBackfillState,
};
use crate::thread_session_ffi::session_types::{
    FfiActivityHandleStats, FfiClientSurface, FfiMemoryEvictionReport, FfiSessionCoalesceDecision,
    FfiSessionDeltaPacket, FfiThreadSessionStats,
};
use crate::thread_session_ffi::types::{
    ActivityWakeListener, FfiActivityChangeBatch, FfiActivityError, FfiActivityFilter,
    FfiActivityItem, FfiActivityItemInput, FfiActivityItemKey, FfiActivitySummary,
    FfiActivityWakeSignal,
};

/// Upper bound on a single pull-drain batch budget (`1 MiB`).
const MAX_DRAIN_BUDGET_BYTES: u64 = 1024 * 1024;

struct ActivityEngineState {
    inbox: ActivityInboxStore,
    coalescer: ThreadSessionCoalescer,
    backfill: ThreadReplayBackfillStore,
    wake_armed: bool,
}

impl ActivityEngineState {
    fn new() -> Self {
        Self {
            inbox: ActivityInboxStore::new(),
            coalescer: ThreadSessionCoalescer::new()
                .with_streaming_window_ms(ThreadSessionCoalescer::STREAMING_FOREGROUND_WINDOW_MS),
            backfill: ThreadReplayBackfillStore::new(),
            wake_armed: true,
        }
    }

    fn take_wake(&mut self) -> Option<FfiActivityWakeSignal> {
        let pending_changes = self.inbox.pending_changes();
        if pending_changes == 0 || !self.wake_armed {
            return None;
        }
        self.wake_armed = false;
        Some(FfiActivityWakeSignal {
            revision: self.inbox.revision(),
            pending_changes,
        })
    }
}

/// UniFFI facade wrapping [`ActivityInboxStore`] and [`ThreadSessionCoalescer`] behind a strict
/// non-nested lock hierarchy with panic-contained one-shot wake notifications and `64 KiB` pull-drain.
#[derive(uniffi::Object)]
pub struct ThreadSessionHandle {
    state: Mutex<ActivityEngineState>,
    listener: Mutex<Option<(u64, Arc<dyn ActivityWakeListener>)>>,
    next_listener_id: AtomicU64,
    listener_failures: AtomicU64,
    #[cfg(test)]
    list_items_calls: AtomicU64,
}

impl ThreadSessionHandle {
    fn lock_state(&self) -> Result<MutexGuard<'_, ActivityEngineState>, FfiActivityError> {
        self.state.lock().map_err(|_| FfiActivityError::Poisoned)
    }

    fn lock_listener(&self) -> MutexGuard<'_, Option<(u64, Arc<dyn ActivityWakeListener>)>> {
        self.listener.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn mutate_inbox<R>(
        &self,
        op: impl FnOnce(&mut ActivityInboxStore) -> Result<R, FfiActivityError>,
    ) -> Result<R, FfiActivityError> {
        let (result, wake) = {
            let mut guard = self.lock_state()?;
            let result = op(&mut guard.inbox)?;
            let wake = guard.take_wake();
            (result, wake)
        };
        if let Some(signal) = wake {
            self.notify_wake(signal);
        }
        Ok(result)
    }

    fn notify_wake(&self, signal: FfiActivityWakeSignal) {
        let listener = self.lock_listener().as_ref().map(|(_, l)| Arc::clone(l));
        let Some(listener) = listener else {
            // Re-arm wake when no listener is registered so subscribing later wakes immediately.
            if let Ok(mut guard) = self.state.lock() {
                guard.wake_armed = true;
            }
            return;
        };

        let outcome = catch_unwind(AssertUnwindSafe(|| listener.on_activity_wake(signal)));
        let failed = !matches!(outcome, Ok(Ok(())));
        if failed {
            self.listener_failures.fetch_add(1, Ordering::Relaxed);
            if let Ok(mut guard) = self.state.lock() {
                guard.wake_armed = true;
            }
        }
    }

    /// Crate-internal O(log N) single-item lookup avoiding full-inbox projection/sort scans.
    pub(crate) fn get_activity_item(
        &self,
        environment_id: &str,
        item_id: &str,
        now_ms: u64,
    ) -> Result<Option<FfiActivityItem>, FfiActivityError> {
        let guard = self.lock_state()?;
        let key = ActivityItemKey::new(environment_id, item_id);
        Ok(guard.inbox.get_item(&key, now_ms).map(Into::into))
    }

    /// Crate-internal atomic upsert returning the updated O(1 + K) inbox summary under one lock.
    pub(crate) fn upsert_activity_item_and_summary(
        &self,
        input: FfiActivityItemInput,
        now_ms: u64,
    ) -> Result<FfiActivitySummary, FfiActivityError> {
        self.mutate_inbox(|inbox| {
            let _ = inbox.upsert_item(input.into(), now_ms)?;
            Ok(inbox.summary(false, now_ms).into())
        })
    }

    /// Crate-internal atomic tagged enqueue carrying item/stream-kind/epoch metadata inside the
    /// single coalescer lock (eliminates split-lock TOCTOU between text buffers and metadata).
    pub(crate) fn enqueue_tagged_session_delta(
        &self,
        input: TaggedDeltaInput,
        now_ms: u64,
    ) -> Result<TaggedEnqueueOutcome, FfiActivityError> {
        let mut guard = self.lock_state()?;
        guard
            .coalescer
            .enqueue_tagged_delta(input, now_ms)
            .map_err(Into::into)
    }

    /// Crate-internal flush of due sessions returning packets paired atomically with their metadata.
    pub(crate) fn flush_due_tagged_session_deltas(
        &self,
        now_ms: u64,
    ) -> Result<Vec<TaggedSessionDeltaPacket>, FfiActivityError> {
        let mut guard = self.lock_state()?;
        Ok(guard.coalescer.flush_due_tagged(now_ms))
    }

    /// Crate-internal atomic conditional drain (and optional epoch fence) for one thread session.
    pub(crate) fn drain_tagged_session_if(
        &self,
        environment_id: &str,
        thread_id: &str,
        fence_epoch: Option<u64>,
        predicate: impl FnOnce(&SessionDeltaMeta) -> bool,
    ) -> Result<Option<TaggedSessionDeltaPacket>, FfiActivityError> {
        let mut guard = self.lock_state()?;
        Ok(guard.coalescer.drain_tagged_session_if(
            environment_id,
            thread_id,
            fence_epoch,
            predicate,
        ))
    }

    /// Crate-internal session epoch fence discarding `< epoch` buffered deltas while preserving `>= epoch`.
    pub(crate) fn fence_session_epoch(
        &self,
        environment_id: &str,
        thread_id: &str,
        epoch: u64,
        close_if_stale: bool,
    ) -> Result<(), FfiActivityError> {
        let mut guard = self.lock_state()?;
        guard
            .coalescer
            .fence_session_epoch(environment_id, thread_id, epoch, close_if_stale);
        Ok(())
    }

    /// Crate-internal environment epoch fence discarding `< epoch` buffered deltas in `environment_id`.
    pub(crate) fn fence_environment_epoch(
        &self,
        environment_id: &str,
        epoch: u64,
    ) -> Result<(), FfiActivityError> {
        let mut guard = self.lock_state()?;
        guard
            .coalescer
            .fence_environment_epoch(environment_id, epoch);
        Ok(())
    }

    /// Crate-internal global epoch fence discarding `< epoch` buffered deltas across all sessions.
    pub(crate) fn fence_global_epoch(&self, epoch: u64) -> Result<(), FfiActivityError> {
        let mut guard = self.lock_state()?;
        guard.coalescer.fence_global_epoch(epoch);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn debug_list_items_calls(&self) -> u64 {
        self.list_items_calls.load(Ordering::Relaxed)
    }
}

#[uniffi::export]
impl ThreadSessionHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(ActivityEngineState::new()),
            listener: Mutex::new(None),
            next_listener_id: AtomicU64::new(1),
            listener_failures: AtomicU64::new(0),
            #[cfg(test)]
            list_items_calls: AtomicU64::new(0),
        })
    }

    /// Register the single wake-signal drainer listener. Wakes immediately if changes are pending.
    pub fn subscribe_wake(
        &self,
        listener: Arc<dyn ActivityWakeListener>,
    ) -> Result<u64, FfiActivityError> {
        let id = self.next_listener_id.fetch_add(1, Ordering::Relaxed);
        let previous = {
            let mut slot = self.lock_listener();
            slot.replace((id, listener))
        };
        drop(previous);
        let wake = {
            let mut guard = self.lock_state()?;
            guard.wake_armed = true;
            guard.take_wake()
        };
        if let Some(signal) = wake {
            self.notify_wake(signal);
        }
        Ok(id)
    }

    /// Unregister the active wake listener if its subscription id matches.
    pub fn unsubscribe_wake(&self, subscription_id: u64) -> bool {
        let removed = {
            let mut slot = self.lock_listener();
            if slot.as_ref().is_some_and(|(id, _)| *id == subscription_id) {
                slot.take()
            } else {
                None
            }
        };
        let was_removed = removed.is_some();
        drop(removed);
        was_removed
    }

    pub fn upsert_activity_item(
        &self,
        input: FfiActivityItemInput,
        now_ms: u64,
    ) -> Result<FfiActivityItem, FfiActivityError> {
        self.mutate_inbox(|inbox| {
            inbox
                .upsert_item(input.into(), now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn remove_activity_item(
        &self,
        key: FfiActivityItemKey,
        now_ms: u64,
    ) -> Result<bool, FfiActivityError> {
        let core_key = key.into();
        self.mutate_inbox(|inbox| Ok(inbox.remove_item(&core_key, now_ms)))
    }

    pub fn can_snooze(&self, key: FfiActivityItemKey) -> Result<bool, FfiActivityError> {
        let guard = self.lock_state()?;
        guard.inbox.can_snooze(&key.into()).map_err(Into::into)
    }

    pub fn snooze_item(
        &self,
        key: FfiActivityItemKey,
        now_ms: u64,
        until_ms: u64,
    ) -> Result<FfiActivityItem, FfiActivityError> {
        let core_key = key.into();
        self.mutate_inbox(|inbox| {
            inbox
                .snooze_item(&core_key, now_ms, until_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn mark_read(
        &self,
        key: FfiActivityItemKey,
        read_at_ms: u64,
        now_ms: u64,
    ) -> Result<FfiActivityItem, FfiActivityError> {
        let core_key = key.into();
        self.mutate_inbox(|inbox| {
            inbox
                .mark_read(&core_key, read_at_ms, now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn mark_unread(
        &self,
        key: FfiActivityItemKey,
        now_ms: u64,
    ) -> Result<FfiActivityItem, FfiActivityError> {
        let core_key = key.into();
        self.mutate_inbox(|inbox| {
            inbox
                .mark_unread(&core_key, now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn mark_all_read(
        &self,
        filter: FfiActivityFilter,
        read_at_ms: u64,
        now_ms: u64,
    ) -> Result<u32, FfiActivityError> {
        let core_filter = filter.into();
        self.mutate_inbox(|inbox| Ok(inbox.mark_all_read(&core_filter, read_at_ms, now_ms)))
    }

    pub fn list_activity_items(
        &self,
        filter: FfiActivityFilter,
        now_ms: u64,
    ) -> Result<Vec<FfiActivityItem>, FfiActivityError> {
        #[cfg(test)]
        self.list_items_calls.fetch_add(1, Ordering::Relaxed);
        let guard = self.lock_state()?;
        Ok(guard
            .inbox
            .list_items(&filter.into(), now_ms)
            .into_iter()
            .map(Into::into)
            .collect())
    }

    pub fn activity_summary(
        &self,
        owned_agents_only: bool,
        now_ms: u64,
    ) -> Result<FfiActivitySummary, FfiActivityError> {
        let guard = self.lock_state()?;
        Ok(guard.inbox.summary(owned_agents_only, now_ms).into())
    }

    pub fn set_active_surface(&self, surface: FfiClientSurface) -> Result<(), FfiActivityError> {
        let mut guard = self.lock_state()?;
        guard.coalescer.set_active_surface(surface.into());
        Ok(())
    }

    pub fn open_thread_session(
        &self,
        environment_id: String,
        thread_id: String,
        now_ms: u64,
    ) -> Result<bool, FfiActivityError> {
        let mut guard = self.lock_state()?;
        guard
            .coalescer
            .open_session(environment_id, thread_id, now_ms)
            .map_err(Into::into)
    }

    pub fn close_thread_session(
        &self,
        environment_id: String,
        thread_id: String,
    ) -> Result<bool, FfiActivityError> {
        let mut guard = self.lock_state()?;
        guard.backfill.clear_session(&environment_id, &thread_id);
        Ok(guard.coalescer.close_session(&environment_id, &thread_id))
    }

    /// Applies an inbound `HostFrame::ThreadCaughtUp` JSON frame, preserving latest-first session
    /// state without blanking or reloading from seq 0 and merging any same-epoch `replayGap`.
    pub fn apply_thread_caught_up_json(
        &self,
        environment_id: String,
        caught_up_json: String,
    ) -> Result<FfiThreadBackfillState, FfiActivityError> {
        let mut guard = self.lock_state()?;
        guard
            .backfill
            .apply_thread_caught_up_json(&environment_id, &caught_up_json)
            .map(Into::into)
            .map_err(Into::into)
    }

    /// Returns the tracked latest-first `replayGap` / backfill state for `(environment_id, thread_id)`.
    pub fn replay_gap_state(
        &self,
        environment_id: String,
        thread_id: String,
    ) -> Result<Option<FfiThreadBackfillState>, FfiActivityError> {
        let guard = self.lock_state()?;
        Ok(guard
            .backfill
            .state(&environment_id, &thread_id)
            .map(Into::into))
    }

    /// Starts one bounded `ClientFrame::HistoryBackfill` request for the active `replayGap`
    /// (`limit == 0` uses the default `100`, capped at `500`).
    pub fn begin_history_backfill(
        &self,
        environment_id: String,
        thread_id: String,
        req_id: String,
        machine: Option<FfiBackfillMachineRef>,
        limit: u32,
        max_bytes: Option<u32>,
    ) -> Result<FfiHistoryBackfillCommand, FfiActivityError> {
        let core_machine: Option<WireMachineRef> = machine.map(Into::into);
        let mut guard = self.lock_state()?;
        guard
            .backfill
            .begin_history_backfill(
                &environment_id,
                &thread_id,
                &req_id,
                core_machine.as_ref(),
                limit,
                max_bytes,
            )
            .map(Into::into)
            .map_err(Into::into)
    }

    /// Applies an inbound `HostFrame::HistoryBackfill` JSON frame correlated by `reqId`.
    pub fn apply_history_backfill_json(
        &self,
        environment_id: String,
        backfill_json: String,
    ) -> Result<FfiHistoryBackfillApplyResult, FfiActivityError> {
        let mut guard = self.lock_state()?;
        guard
            .backfill
            .apply_history_backfill_json(&environment_id, &backfill_json)
            .map(Into::into)
            .map_err(Into::into)
    }

    /// Marks an in-flight `history_backfill` request failed, clearing its in-flight lock while
    /// preserving the active `replayGap` for retry or `read_page` fallback.
    pub fn fail_history_backfill(
        &self,
        environment_id: String,
        thread_id: String,
        req_id: String,
        error_message: String,
    ) -> Result<bool, FfiActivityError> {
        let mut guard = self.lock_state()?;
        Ok(guard.backfill.fail_history_backfill(
            &environment_id,
            &thread_id,
            &req_id,
            &error_message,
        ))
    }

    /// Reconciles an applied legacy `read_page` response against an active `replayGap`.
    pub fn reconcile_page_read_with_replay_gap(
        &self,
        environment_id: String,
        thread_id: String,
        requested_before_seq: Option<u64>,
        line_seqs: Vec<u64>,
        has_more: bool,
        is_internal: bool,
    ) -> Result<Option<FfiThreadBackfillState>, FfiActivityError> {
        let mut guard = self.lock_state()?;
        Ok(guard
            .backfill
            .reconcile_page_read(
                &environment_id,
                &thread_id,
                requested_before_seq,
                &line_seqs,
                has_more,
                is_internal,
            )
            .map(Into::into))
    }

    /// Clears an active `replayGap` once window eviction advances past `gap.to_seq`.
    pub fn note_thread_window_evicted(
        &self,
        environment_id: String,
        thread_id: String,
        oldest_retained_seq: u64,
    ) -> Result<Option<FfiThreadBackfillState>, FfiActivityError> {
        let mut guard = self.lock_state()?;
        Ok(guard
            .backfill
            .note_window_evicted(&environment_id, &thread_id, oldest_retained_seq)
            .map(Into::into))
    }

    /// Clears tracked `replayGap` state for `(environment_id, thread_id)` (e.g. on `thread_reset`).
    pub fn clear_replay_gap(
        &self,
        environment_id: String,
        thread_id: String,
    ) -> Result<bool, FfiActivityError> {
        let mut guard = self.lock_state()?;
        Ok(guard.backfill.clear_session(&environment_id, &thread_id))
    }

    /// Exhaustively routes any of the 87 `HostFrame` variants and synchronizes latest-first
    /// `replayGap` / `history_backfill` state for `ThreadCaughtUp`, `HistoryBackfill`, and
    /// `ThreadReset` frames under the session handle lock.
    ///
    /// Frames carrying a remote `machine.nodeId` are scoped to that machine's namespace so
    /// forwarded remote frames can never clobber a local thread sharing the same `threadId`.
    pub fn route_host_frame_json(
        &self,
        environment_id: String,
        raw_json: String,
    ) -> Result<FfiNormalizedHostFrame, FfiHostFrameParseError> {
        match catch_unwind(AssertUnwindSafe(|| {
            let env_trimmed = environment_id.trim();
            if env_trimmed.is_empty() {
                return Err(FfiHostFrameParseError::InvalidInput {
                    reason: "environment_id must not be empty".to_owned(),
                });
            }
            let routed =
                parse_and_route_host_frame(&raw_json).map_err(FfiHostFrameParseError::from)?;
            let effective_env = routed.machine_node_id.as_deref().unwrap_or(env_trimmed);
            match routed.kind {
                HostFrameRouteKind::ThreadCaughtUp => {
                    let mut guard = self
                        .lock_state()
                        .map_err(|_| FfiHostFrameParseError::InternalError)?;
                    guard
                        .backfill
                        .apply_thread_caught_up_json(effective_env, &raw_json)
                        .map_err(|e| FfiHostFrameParseError::SyncFailed {
                            reason: e.to_string(),
                        })?;
                }
                HostFrameRouteKind::HistoryBackfill => {
                    let mut guard = self
                        .lock_state()
                        .map_err(|_| FfiHostFrameParseError::InternalError)?;
                    let target_env = if effective_env != env_trimmed
                        && routed.thread_id.as_deref().is_some_and(|tid| {
                            guard.backfill.state(effective_env, tid).is_none()
                                && guard.backfill.state(env_trimmed, tid).is_some()
                        }) {
                        env_trimmed
                    } else {
                        effective_env
                    };
                    guard
                        .backfill
                        .apply_history_backfill_json(target_env, &raw_json)
                        .map_err(|e| FfiHostFrameParseError::SyncFailed {
                            reason: e.to_string(),
                        })?;
                }
                HostFrameRouteKind::ThreadReset => {
                    if let Some(ref thread_id) = routed.thread_id {
                        let mut guard = self
                            .lock_state()
                            .map_err(|_| FfiHostFrameParseError::InternalError)?;
                        guard.backfill.clear_session(effective_env, thread_id);
                    }
                }
                _ => {}
            }
            Ok(routed.into())
        })) {
            Ok(result) => result,
            Err(_) => Err(FfiHostFrameParseError::InternalError),
        }
    }

    pub fn enqueue_session_delta(
        &self,
        environment_id: String,
        thread_id: String,
        delta: String,
        now_ms: u64,
    ) -> Result<FfiSessionCoalesceDecision, FfiActivityError> {
        let mut guard = self.lock_state()?;
        guard
            .coalescer
            .enqueue_delta(&environment_id, &thread_id, delta, now_ms)
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn flush_due_session_deltas(
        &self,
        now_ms: u64,
    ) -> Result<Vec<FfiSessionDeltaPacket>, FfiActivityError> {
        let mut guard = self.lock_state()?;
        Ok(guard
            .coalescer
            .flush_due(now_ms)
            .into_iter()
            .map(Into::into)
            .collect())
    }

    pub fn next_session_flush_deadline_ms(&self) -> Result<Option<u64>, FfiActivityError> {
        let guard = self.lock_state()?;
        Ok(guard.coalescer.next_deadline_ms())
    }

    pub fn evict_sessions_on_memory_warning(
        &self,
        keep_active_surface: bool,
    ) -> Result<FfiMemoryEvictionReport, FfiActivityError> {
        let mut guard = self.lock_state()?;
        Ok(guard
            .coalescer
            .evict_on_memory_warning(keep_active_surface)
            .into())
    }

    pub fn session_stats(&self) -> Result<FfiThreadSessionStats, FfiActivityError> {
        let guard = self.lock_state()?;
        Ok(guard.coalescer.stats().into())
    }

    pub fn handle_stats(&self) -> Result<FfiActivityHandleStats, FfiActivityError> {
        let guard = self.lock_state()?;
        Ok(FfiActivityHandleStats {
            listener_failures: self.listener_failures.load(Ordering::Relaxed),
            pending_changes: guard.inbox.pending_changes(),
            revision: guard.inbox.revision(),
            item_count: guard.inbox.len() as u32,
            open_sessions: guard.coalescer.stats().open_sessions,
        })
    }
}

/// Not called by an app today, so not exported.
impl ThreadSessionHandle {
    pub fn unsnooze_item(
        &self,
        key: FfiActivityItemKey,
        now_ms: u64,
    ) -> Result<FfiActivityItem, FfiActivityError> {
        let core_key = key.into();
        self.mutate_inbox(|inbox| {
            inbox
                .unsnooze_item(&core_key, now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn process_expired_snoozes(
        &self,
        now_ms: u64,
    ) -> Result<Vec<FfiActivityItemKey>, FfiActivityError> {
        self.mutate_inbox(|inbox| {
            Ok(inbox
                .process_expired_snoozes(now_ms)
                .into_iter()
                .map(Into::into)
                .collect())
        })
    }

    pub fn set_settled(
        &self,
        key: FfiActivityItemKey,
        settled: bool,
        now_ms: u64,
    ) -> Result<FfiActivityItem, FfiActivityError> {
        let core_key = key.into();
        self.mutate_inbox(|inbox| {
            inbox
                .set_settled(&core_key, settled, now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    /// Pull-drain queued activity changes within `byte_budget` (`0` defaults to `64 KiB`).
    /// Re-arms the one-shot wake signal under lock once drained.
    pub fn drain_activity_changes(
        &self,
        byte_budget: u64,
    ) -> Result<FfiActivityChangeBatch, FfiActivityError> {
        let clamped = if byte_budget == 0 {
            DEFAULT_DRAIN_BATCH_BYTES
        } else {
            byte_budget.min(MAX_DRAIN_BUDGET_BYTES)
        };
        let mut guard = self.lock_state()?;
        let batch = guard.inbox.drain_changes(clamped);
        if !batch.has_more {
            guard.wake_armed = true;
        }
        Ok(batch.into())
    }
}
