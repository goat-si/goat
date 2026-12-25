//! Lock-safe, panic-contained synchronous UniFFI handle for Composer drafts & Outbox delivery.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use goat2_client_core::composer::{ComposerDraftKey, ComposerModelSelection};
use goat2_client_core::outbox_delivery::RetryPolicy;

use crate::composer_outbox_ffi::outbox_types::{
    FfiComposerOutboxHandleStats, FfiOutboxChangeBatch, FfiOutboxEnqueueOutcome,
    FfiOutboxEnqueueRequest, FfiOutboxEntry, FfiOutboxEntryKind, FfiOutboxError,
    FfiOutboxRetryPolicy, FfiOutboxUploadedAttachment, FfiOutboxWaitReason, FfiSubmitDraftOutcome,
};
use crate::composer_outbox_ffi::persistence::OutboxFileStore;
use crate::composer_outbox_ffi::state::{
    ComposerOutboxState, clamp_drain_budget, validate_model_selection,
};
use crate::composer_outbox_ffi::types::{
    ComposerOutboxWakeListener, FfiComposerAttachment, FfiComposerChangeBatch, FfiComposerDraftKey,
    FfiComposerDraftState, FfiComposerError, FfiComposerModelSelection, FfiValidatedSendPayload,
};

/// Unified synchronous UniFFI handle owning both [`goat2_client_core::composer::ComposerStore`]
/// and [`goat2_client_core::outbox_delivery::OutboxDeliveryEngine`].
///
/// Holding both pure stores under one lock guarantees atomic draft-to-outbox transitions and edit
/// reservations without lock-order inversion, while listener callbacks and foreign listener drops
/// always execute strictly outside every lock.
#[derive(uniffi::Object)]
pub struct ComposerOutboxHandle {
    pub(crate) state: Mutex<ComposerOutboxState>,
    pub(crate) listener: Mutex<Option<(u64, Arc<dyn ComposerOutboxWakeListener>)>>,
    pub(crate) next_listener_id: AtomicU64,
    pub(crate) listener_failures: AtomicU64,
}

#[uniffi::export]
impl ComposerOutboxHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(ComposerOutboxState::new(RetryPolicy::default())),
            listener: Mutex::new(None),
            next_listener_id: AtomicU64::new(1),
            listener_failures: AtomicU64::new(0),
        })
    }

    #[uniffi::constructor]
    pub fn with_retry_policy(policy: FfiOutboxRetryPolicy) -> Result<Arc<Self>, FfiOutboxError> {
        let core_policy: RetryPolicy = policy.into();
        core_policy.validate()?;
        Ok(Arc::new(Self {
            state: Mutex::new(ComposerOutboxState::new(core_policy)),
            listener: Mutex::new(None),
            next_listener_id: AtomicU64::new(1),
            listener_failures: AtomicU64::new(0),
        }))
    }

    /// Construct a file-backed persistent `ComposerOutboxHandle` using atomic temp-file + rename
    /// writes, reloading any surviving outbox entries and reconciling crash-interrupted `InFlight`
    /// items immediately.
    #[uniffi::constructor]
    pub fn open_persistent(store_path: String) -> Result<Arc<Self>, FfiOutboxError> {
        let store = OutboxFileStore::new(&store_path)?;
        let state = ComposerOutboxState::open_persistent(store, RetryPolicy::default(), false)?;
        Ok(Arc::new(Self {
            state: Mutex::new(state),
            listener: Mutex::new(None),
            next_listener_id: AtomicU64::new(1),
            listener_failures: AtomicU64::new(0),
        }))
    }

    /// Construct a file-backed persistent `ComposerOutboxHandle` with a custom retry policy.
    #[uniffi::constructor]
    pub fn open_persistent_with_retry_policy(
        store_path: String,
        policy: FfiOutboxRetryPolicy,
    ) -> Result<Arc<Self>, FfiOutboxError> {
        let core_policy: RetryPolicy = policy.into();
        let store = OutboxFileStore::new(&store_path)?;
        let state = ComposerOutboxState::open_persistent(store, core_policy, false)?;
        Ok(Arc::new(Self {
            state: Mutex::new(state),
            listener: Mutex::new(None),
            next_listener_id: AtomicU64::new(1),
            listener_failures: AtomicU64::new(0),
        }))
    }

    pub fn subscribe_wake(
        &self,
        listener: Arc<dyn ComposerOutboxWakeListener>,
    ) -> Result<u64, FfiOutboxError> {
        let id = self.next_listener_id.fetch_add(1, Ordering::Relaxed);
        let previous = {
            let mut slot = self.lock_listener();
            slot.replace((id, listener))
        };
        drop(previous);
        let wake = {
            let mut guard = self.lock_state_outbox()?;
            guard.composer_wake_armed = true;
            guard.outbox_wake_armed = true;
            guard.take_wake()
        };
        if let Some(pending) = wake {
            self.notify_wake(pending);
        }
        Ok(id)
    }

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

    pub fn get_draft(
        &self,
        key: FfiComposerDraftKey,
    ) -> Result<Option<FfiComposerDraftState>, FfiComposerError> {
        let guard = self.lock_state_composer()?;
        Ok(guard
            .composer
            .get_draft(&key.into())
            .cloned()
            .map(|state| guard.to_ffi_draft(state)))
    }

    /// List all active composer drafts in deterministic key order.
    pub fn list_drafts(&self) -> Result<Vec<FfiComposerDraftState>, FfiComposerError> {
        let guard = self.lock_state_composer()?;
        let mut out = Vec::with_capacity(guard.tracked_draft_keys.len());
        for key in &guard.tracked_draft_keys {
            if let Some(state) = guard.composer.get_draft(key) {
                out.push(guard.to_ffi_draft(state.clone()));
            }
        }
        Ok(out)
    }

    /// Return the persisted sticky model selection used for newly created drafts, if any.
    pub fn get_sticky_model_selection(
        &self,
    ) -> Result<Option<FfiComposerModelSelection>, FfiComposerError> {
        let guard = self.lock_state_composer()?;
        Ok(guard.sticky_model_selection.clone().map(Into::into))
    }

    /// Persist the sticky model selection in `composer-outbox.json` (schema v2) with rollback on
    /// storage failure.
    pub fn set_sticky_model_selection(
        &self,
        selection: Option<FfiComposerModelSelection>,
    ) -> Result<(), FfiOutboxError> {
        let core_selection: Option<ComposerModelSelection> = selection.map(Into::into);
        if let Some(ref sel) = core_selection {
            validate_model_selection(sel)?;
        }
        let mut guard = self.lock_state_outbox()?;
        if guard.sticky_model_selection == core_selection {
            return Ok(());
        }
        let previous = std::mem::replace(&mut guard.sticky_model_selection, core_selection);
        if let Err(err) = guard.persist_current_snapshot() {
            guard.sticky_model_selection = previous;
            return Err(err);
        }
        Ok(())
    }

    /// Atomically flush all current composer drafts, sticky selection, and outbox state to
    /// `composer-outbox.json` (schema v2). No-op for in-memory handles.
    pub fn flush_drafts(&self) -> Result<(), FfiOutboxError> {
        let mut guard = self.lock_state_outbox()?;
        guard.sync_tracked_draft_keys();
        guard.persist_current_snapshot()
    }

    pub fn set_draft_text(
        &self,
        key: FfiComposerDraftKey,
        text: String,
        now_ms: u64,
    ) -> Result<FfiComposerDraftState, FfiComposerError> {
        let core_key: ComposerDraftKey = key.into();
        let (result, wake) = {
            let mut guard = self.lock_state_composer()?;
            let state = guard
                .composer
                .set_draft_text(core_key.clone(), text, now_ms)?;
            guard.tracked_draft_keys.insert(core_key);
            guard.drafts_dirty = true;
            let ffi = guard.to_ffi_draft(state);
            let wake = guard.take_wake();
            (ffi, wake)
        };
        if let Some(pending) = wake {
            self.notify_wake(pending);
        }
        Ok(result)
    }

    pub fn add_attachment(
        &self,
        key: FfiComposerDraftKey,
        manifest: FfiComposerAttachment,
        now_ms: u64,
    ) -> Result<FfiComposerDraftState, FfiComposerError> {
        let core_key: ComposerDraftKey = key.into();
        let (result, wake) = {
            let mut guard = self.lock_state_composer()?;
            let state = guard
                .composer
                .add_attachment(core_key.clone(), manifest.into(), now_ms)?;
            guard.tracked_draft_keys.insert(core_key);
            guard.drafts_dirty = true;
            let ffi = guard.to_ffi_draft(state);
            let wake = guard.take_wake();
            (ffi, wake)
        };
        if let Some(pending) = wake {
            self.notify_wake(pending);
        }
        Ok(result)
    }

    pub fn remove_attachment(
        &self,
        key: FfiComposerDraftKey,
        attachment_id: String,
        now_ms: u64,
    ) -> Result<bool, FfiComposerError> {
        let core_key: ComposerDraftKey = key.into();
        let (removed, wake) = {
            let mut guard = self.lock_state_composer()?;
            let removed = guard
                .composer
                .remove_attachment(&core_key, &attachment_id, now_ms)?;
            if removed {
                guard.drafts_dirty = true;
            }
            let wake = guard.take_wake();
            (removed, wake)
        };
        if let Some(pending) = wake {
            self.notify_wake(pending);
        }
        Ok(removed)
    }

    pub fn rebase_draft_attachments(
        &self,
        key: FfiComposerDraftKey,
        current_documents_uri: String,
        now_ms: u64,
    ) -> Result<FfiComposerDraftState, FfiComposerError> {
        let core_key: ComposerDraftKey = key.into();
        let (result, wake) = {
            let mut guard = self.lock_state_composer()?;
            let state = guard.composer.rebase_draft_attachments(
                &core_key,
                &current_documents_uri,
                now_ms,
            )?;
            guard.drafts_dirty = true;
            let ffi = guard.to_ffi_draft(state);
            let wake = guard.take_wake();
            (ffi, wake)
        };
        if let Some(pending) = wake {
            self.notify_wake(pending);
        }
        Ok(result)
    }

    pub fn set_model_selection(
        &self,
        key: FfiComposerDraftKey,
        selection: FfiComposerModelSelection,
        now_ms: u64,
    ) -> Result<FfiComposerDraftState, FfiComposerError> {
        let core_key: ComposerDraftKey = key.into();
        let (result, wake) = {
            let mut guard = self.lock_state_composer()?;
            let state =
                guard
                    .composer
                    .set_model_selection(core_key.clone(), selection.into(), now_ms)?;
            guard.tracked_draft_keys.insert(core_key);
            guard.drafts_dirty = true;
            let ffi = guard.to_ffi_draft(state);
            let wake = guard.take_wake();
            (ffi, wake)
        };
        if let Some(pending) = wake {
            self.notify_wake(pending);
        }
        Ok(result)
    }

    pub fn begin_editing_outbox_entry(
        &self,
        key: FfiComposerDraftKey,
        entry_id: String,
        initial_text: String,
        now_ms: u64,
    ) -> Result<FfiComposerDraftState, FfiOutboxError> {
        let core_key: ComposerDraftKey = key.into();
        let (result, wake) = {
            let mut guard = self.lock_state_outbox()?;
            let state = guard.begin_editing_outbox_entry_atomic(
                core_key.clone(),
                &entry_id,
                initial_text,
                now_ms,
            )?;
            guard.tracked_draft_keys.insert(core_key);
            let ffi = guard.to_ffi_draft(state);
            let wake = guard.take_wake();
            (ffi, wake)
        };
        if let Some(pending) = wake {
            self.notify_wake(pending);
        }
        Ok(result)
    }

    /// Commit an active outbox edit session using its exact `edit_session_id` token.
    pub fn commit_editing_outbox_entry(
        &self,
        key: FfiComposerDraftKey,
        edit_session_id: u64,
        preserve_model_selection: bool,
        now_ms: u64,
    ) -> Result<FfiSubmitDraftOutcome, FfiOutboxError> {
        let core_key: ComposerDraftKey = key.into();
        let (outcome, wake) = {
            let mut guard = self.lock_state_outbox()?;
            if guard
                .active_edits
                .get(&core_key)
                .is_some_and(|session| session.stashed_draft.is_none())
            {
                let preview =
                    guard.preview_cleared_draft(&core_key, preserve_model_selection, now_ms);
                guard.pending_draft_override = Some((core_key.clone(), preview));
            }
            let result = guard.commit_editing_outbox_entry_atomic(
                core_key,
                edit_session_id,
                preserve_model_selection,
                now_ms,
            );
            guard.pending_draft_override = None;
            let outcome = result?;
            if matches!(
                outcome.enqueue_outcome,
                FfiOutboxEnqueueOutcome::Enqueued { .. }
            ) {
                guard.sync_tracked_draft_keys();
            }
            let wake = guard.take_wake();
            (outcome, wake)
        };
        if let Some(pending) = wake {
            self.notify_wake(pending);
        }
        Ok(outcome)
    }

    pub fn cancel_editing_outbox_entry(
        &self,
        key: FfiComposerDraftKey,
        edit_session_id: u64,
        now_ms: u64,
    ) -> Result<Option<FfiOutboxEntry>, FfiOutboxError> {
        let core_key: ComposerDraftKey = key.into();
        let (result, wake) = {
            let mut guard = self.lock_state_outbox()?;
            let result =
                guard.cancel_editing_outbox_entry_atomic(&core_key, edit_session_id, now_ms)?;
            guard.sync_tracked_draft_keys();
            let wake = guard.take_wake();
            (result, wake)
        };
        if let Some(pending) = wake {
            self.notify_wake(pending);
        }
        Ok(result.map(Into::into))
    }

    pub fn validate_draft_for_send(
        &self,
        key: FfiComposerDraftKey,
        now_ms: u64,
    ) -> Result<FfiValidatedSendPayload, FfiComposerError> {
        let guard = self.lock_state_composer()?;
        guard
            .composer
            .validate_for_send(&key.into(), now_ms)
            .map(Into::into)
            .map_err(Into::into)
    }

    pub fn clear_draft(
        &self,
        key: FfiComposerDraftKey,
        preserve_model_selection: bool,
        now_ms: u64,
    ) -> Result<bool, FfiComposerError> {
        let core_key: ComposerDraftKey = key.into();
        let (cleared, wake) = {
            let mut guard = self.lock_state_composer()?;
            let cleared = guard.clear_draft_atomic(&core_key, preserve_model_selection, now_ms)?;
            if cleared {
                guard.sync_tracked_draft_keys();
                guard.drafts_dirty = true;
            }
            let wake = guard.take_wake();
            (cleared, wake)
        };
        if let Some(pending) = wake {
            self.notify_wake(pending);
        }
        Ok(cleared)
    }

    pub fn set_migration_cleanup_complete(&self, complete: bool) -> Result<(), FfiOutboxError> {
        let mut guard = self.lock_state_outbox()?;
        if guard.outbox.is_migration_cleanup_complete() == complete {
            return Ok(());
        }
        let prev = guard.store.as_ref().map(|_| guard.outbox.clone());
        guard.outbox.set_migration_cleanup_complete(complete);
        if let Some(previous) = prev {
            guard.persist_outbox_with_rollback(previous)?;
        }
        Ok(())
    }

    pub fn enqueue_outbox_entry(
        &self,
        request: FfiOutboxEnqueueRequest,
        now_ms: u64,
    ) -> Result<FfiOutboxEnqueueOutcome, FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            outbox
                .enqueue(request.into(), now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn take_ready_for_dispatch(
        &self,
        environment_id: String,
        socket_generation: u64,
        now_ms: u64,
        max_entries: u32,
    ) -> Result<Vec<FfiOutboxEntry>, FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            outbox
                .take_ready_for_dispatch(
                    &environment_id,
                    socket_generation,
                    now_ms,
                    max_entries as usize,
                )
                .map(|entries| entries.into_iter().map(Into::into).collect())
                .map_err(Into::into)
        })
    }

    pub fn on_socket_reconnected(
        &self,
        environment_id: String,
        new_socket_generation: u64,
        now_ms: u64,
    ) -> Result<Vec<FfiOutboxEntry>, FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            outbox
                .on_socket_reconnected(&environment_id, new_socket_generation, now_ms)
                .map(|entries| entries.into_iter().map(Into::into).collect())
                .map_err(Into::into)
        })
    }

    pub fn ack_delivered(
        &self,
        client_request_id: String,
        now_ms: u64,
    ) -> Result<Option<FfiOutboxEntry>, FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            outbox
                .ack_delivered(&client_request_id, now_ms)
                .map(|opt| opt.map(Into::into))
                .map_err(Into::into)
        })
    }

    pub fn record_transient_failure(
        &self,
        client_request_id: String,
        socket_generation: u64,
        error: String,
        now_ms: u64,
    ) -> Result<FfiOutboxEntry, FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            outbox
                .record_transient_failure(&client_request_id, socket_generation, error, now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn record_permanent_failure(
        &self,
        client_request_id: String,
        socket_generation: u64,
        error: String,
        now_ms: u64,
    ) -> Result<FfiOutboxEntry, FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            outbox
                .record_permanent_failure(&client_request_id, socket_generation, error, now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    /// Record a failed attachment upload attempt with typed `UploadRetryScheduled` /
    /// `UploadRetryExhausted` wait reason and partial upload receipts for safe post-restart replay.
    #[allow(clippy::too_many_arguments)] // reason: atomic UniFFI upload-failure transition
    pub fn record_attachment_upload_failure(
        &self,
        client_request_id: String,
        socket_generation: Option<u64>,
        failed_attachment_paths: Vec<String>,
        uploaded_attachments: Vec<FfiOutboxUploadedAttachment>,
        error: String,
        permanent: bool,
        now_ms: u64,
    ) -> Result<FfiOutboxEntry, FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            outbox
                .record_attachment_upload_failure(
                    &client_request_id,
                    socket_generation,
                    failed_attachment_paths,
                    uploaded_attachments.into_iter().map(Into::into).collect(),
                    error,
                    permanent,
                    now_ms,
                )
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    /// Record durable upload receipts for one or more attachments on `entry_id`.
    pub fn record_attachment_upload_succeeded(
        &self,
        entry_id: String,
        uploaded_attachments: Vec<FfiOutboxUploadedAttachment>,
        now_ms: u64,
    ) -> Result<FfiOutboxEntry, FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            outbox
                .record_attachment_upload_succeeded(
                    &entry_id,
                    uploaded_attachments.into_iter().map(Into::into).collect(),
                    now_ms,
                )
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    /// Explicitly set or clear the typed wait reason on an active outbox entry.
    pub fn set_outbox_wait_reason(
        &self,
        entry_id: String,
        wait_reason: Option<FfiOutboxWaitReason>,
        now_ms: u64,
    ) -> Result<FfiOutboxEntry, FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            outbox
                .set_wait_reason(&entry_id, wait_reason.map(Into::into), now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    /// Rebase iOS container-UUID attachment paths across persisted active outbox entries.
    pub fn rebase_outbox_attachments(
        &self,
        current_documents_uri: String,
        now_ms: u64,
    ) -> Result<u32, FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            outbox
                .rebase_attachment_paths(&current_documents_uri, now_ms)
                .map_err(Into::into)
        })
    }

    pub fn cancel_outbox_entry(
        &self,
        entry_id: String,
        now_ms: u64,
    ) -> Result<FfiOutboxEntry, FfiOutboxError> {
        let (removed, wake) = {
            let mut guard = self.lock_state_outbox()?;
            let removed = guard.cancel_outbox_entry_atomic(&entry_id, now_ms)?;
            guard.sync_tracked_draft_keys();
            let wake = guard.take_wake();
            (removed, wake)
        };
        if let Some(pending) = wake {
            self.notify_wake(pending);
        }
        Ok(removed.into())
    }

    pub fn retry_failed_outbox_entry(
        &self,
        entry_id: String,
        now_ms: u64,
    ) -> Result<FfiOutboxEntry, FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            outbox
                .retry_failed_entry(&entry_id, now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn replace_failed_outbox_entry(
        &self,
        entry_id: String,
        new_client_request_id: String,
        new_payload_json: String,
        new_attachment_paths: Vec<String>,
        now_ms: u64,
    ) -> Result<FfiOutboxEntry, FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            outbox
                .replace_failed_entry(
                    &entry_id,
                    new_client_request_id,
                    new_payload_json,
                    new_attachment_paths,
                    now_ms,
                )
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn list_outbox_entries(
        &self,
        environment_id: Option<String>,
        scope_id: Option<String>,
    ) -> Result<Vec<FfiOutboxEntry>, FfiOutboxError> {
        let guard = self.lock_state_outbox()?;
        Ok(guard
            .outbox
            .list_entries(environment_id.as_deref(), scope_id.as_deref())
            .into_iter()
            .map(Into::into)
            .collect())
    }

    pub fn next_retry_deadline_ms(
        &self,
        environment_id: Option<String>,
    ) -> Result<Option<u64>, FfiOutboxError> {
        let guard = self.lock_state_outbox()?;
        Ok(guard
            .outbox
            .next_retry_deadline_ms(environment_id.as_deref()))
    }

    pub fn drain_outbox_changes(
        &self,
        byte_budget: u64,
    ) -> Result<FfiOutboxChangeBatch, FfiOutboxError> {
        let clamped = clamp_drain_budget(byte_budget);
        let mut guard = self.lock_state_outbox()?;
        let batch = guard.outbox.drain_changes(clamped);
        if !batch.has_more {
            guard.outbox_wake_armed = true;
        }
        Ok(batch.into())
    }

    pub fn handle_stats(&self) -> Result<FfiComposerOutboxHandleStats, FfiOutboxError> {
        let guard = self.lock_state_outbox()?;
        Ok(FfiComposerOutboxHandleStats {
            listener_failures: self.listener_failures.load(Ordering::Relaxed),
            draft_count: guard.composer.len() as u32,
            outbox_entry_count: guard.outbox.len() as u32,
            composer_pending_changes: guard.composer.pending_changes(),
            outbox_pending_changes: guard.outbox.pending_changes(),
        })
    }
}

/// Not called by an app today, so not exported.
impl ComposerOutboxHandle {
    /// Return the configured persistent outbox file path, or `None` for in-memory handles.
    pub fn persistence_path(&self) -> Result<Option<String>, FfiOutboxError> {
        let guard = self.lock_state_outbox()?;
        Ok(guard
            .store
            .as_ref()
            .map(|store| store.path().to_string_lossy().into_owned()))
    }

    pub fn set_draft_context(
        &self,
        key: FfiComposerDraftKey,
        reply_to_message_id: Option<String>,
        editing_outbox_entry_id: Option<String>,
        now_ms: u64,
    ) -> Result<FfiComposerDraftState, FfiComposerError> {
        let core_key: ComposerDraftKey = key.into();
        let (result, wake) = {
            let mut guard = self.lock_state_composer()?;
            let state = guard.set_draft_context_atomic(
                core_key.clone(),
                reply_to_message_id,
                editing_outbox_entry_id,
                now_ms,
            )?;
            guard.tracked_draft_keys.insert(core_key);
            guard.drafts_dirty = true;
            let ffi = guard.to_ffi_draft(state);
            let wake = guard.take_wake();
            (ffi, wake)
        };
        if let Some(pending) = wake {
            self.notify_wake(pending);
        }
        Ok(result)
    }

    pub fn submit_draft_to_outbox(
        &self,
        key: FfiComposerDraftKey,
        entry_id: String,
        client_request_id: String,
        kind: FfiOutboxEntryKind,
        preserve_model_selection: bool,
        now_ms: u64,
    ) -> Result<FfiSubmitDraftOutcome, FfiOutboxError> {
        let core_key: ComposerDraftKey = key.into();
        let (outcome, wake) = {
            let mut guard = self.lock_state_outbox()?;
            let preview = guard.preview_cleared_draft(&core_key, preserve_model_selection, now_ms);
            guard.pending_draft_override = Some((core_key.clone(), preview));
            let result = guard.submit_draft_atomic(
                core_key,
                entry_id,
                client_request_id,
                kind,
                preserve_model_selection,
                now_ms,
            );
            guard.pending_draft_override = None;
            let outcome = result?;
            if outcome.draft_cleared {
                guard.sync_tracked_draft_keys();
            }
            let wake = guard.take_wake();
            (outcome, wake)
        };
        if let Some(pending) = wake {
            self.notify_wake(pending);
        }
        Ok(outcome)
    }

    pub fn set_tombstone_floor(
        &self,
        environment_id: String,
        floor_epoch: u64,
        now_ms: u64,
    ) -> Result<u32, FfiOutboxError> {
        let (count, wake) = {
            let mut guard = self.lock_state_outbox()?;
            let count = guard.set_tombstone_floor_atomic(environment_id, floor_epoch, now_ms)?;
            guard.sync_tracked_draft_keys();
            let wake = guard.take_wake();
            (count, wake)
        };
        if let Some(pending) = wake {
            self.notify_wake(pending);
        }
        Ok(count)
    }

    pub fn record_transient_failure_with_reason(
        &self,
        client_request_id: String,
        socket_generation: u64,
        error: String,
        wait_reason: Option<FfiOutboxWaitReason>,
        now_ms: u64,
    ) -> Result<FfiOutboxEntry, FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            outbox
                .record_transient_failure_with_reason(
                    &client_request_id,
                    socket_generation,
                    error,
                    wait_reason.map(Into::into),
                    now_ms,
                )
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn record_permanent_failure_with_reason(
        &self,
        client_request_id: String,
        socket_generation: u64,
        error: String,
        wait_reason: Option<FfiOutboxWaitReason>,
        now_ms: u64,
    ) -> Result<FfiOutboxEntry, FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            outbox
                .record_permanent_failure_with_reason(
                    &client_request_id,
                    socket_generation,
                    error,
                    wait_reason.map(Into::into),
                    now_ms,
                )
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn edit_outbox_entry_before_send(
        &self,
        entry_id: String,
        new_payload_json: String,
        new_attachment_paths: Vec<String>,
        now_ms: u64,
    ) -> Result<FfiOutboxEntry, FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            outbox
                .edit_before_send(&entry_id, new_payload_json, new_attachment_paths, now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn drain_composer_changes(
        &self,
        byte_budget: u64,
    ) -> Result<FfiComposerChangeBatch, FfiComposerError> {
        let clamped = clamp_drain_budget(byte_budget);
        let mut guard = self.lock_state_composer()?;
        let batch = guard.composer.drain_changes(clamped);
        if !batch.has_more {
            guard.composer_wake_armed = true;
        }
        Ok(batch.into())
    }
}

impl ComposerOutboxHandle {
    /// A new socket took over from one that was still attached. The native client calls it when it attaches a socket, so an
    /// app calls nothing and this is not exported.
    pub(crate) fn on_socket_swapped(
        &self,
        environment_id: String,
        new_socket_generation: u64,
        now_ms: u64,
    ) -> Result<(), FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            outbox
                .on_socket_swapped(&environment_id, new_socket_generation, now_ms)
                .map(|_| ())
                .map_err(Into::into)
        })
    }

    /// Construct a sibling persistent `ComposerOutboxHandle` beside `conversations_path` for
    /// [`crate::native_client_ffi::NativeClientHandle`].
    ///
    /// Quarantines corrupt or incompatible-schema snapshots to `composer-outbox.json.corrupt`
    /// instead of bricking app startup, while still failing closed on invalid paths or symlinks.
    pub(crate) fn from_conversations_path(
        conversations_path: &str,
    ) -> Result<Arc<Self>, FfiOutboxError> {
        let store = OutboxFileStore::from_conversations_path(conversations_path)?;
        let state = ComposerOutboxState::open_persistent(store, RetryPolicy::default(), true)?;
        Ok(Arc::new(Self {
            state: Mutex::new(state),
            listener: Mutex::new(None),
            next_listener_id: AtomicU64::new(1),
            listener_failures: AtomicU64::new(0),
        }))
    }
}

impl Drop for ComposerOutboxHandle {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.state.lock()
            && guard.store.is_some()
            && guard.drafts_dirty
        {
            guard.sync_tracked_draft_keys();
            let _ = guard.persist_current_snapshot();
        }
    }
}
