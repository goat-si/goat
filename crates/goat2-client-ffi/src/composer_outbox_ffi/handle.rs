//! Lock-safe, panic-contained synchronous UniFFI handle for Composer drafts & Outbox delivery.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use goat2_client_core::composer::{ComposerDraftKey, ComposerStore};
use goat2_client_core::outbox_delivery::{
    OutboxDeliveryEngine, OutboxEnqueueOutcome, OutboxEnqueueRequest, RetryPolicy,
};

use crate::composer_outbox_ffi::outbox_types::{
    FfiComposerOutboxHandleStats, FfiComposerOutboxWakeSignal, FfiOutboxChangeBatch,
    FfiOutboxEnqueueOutcome, FfiOutboxEnqueueRequest, FfiOutboxEntry, FfiOutboxEntryKind,
    FfiOutboxError, FfiOutboxRetryPolicy, FfiSubmitDraftOutcome,
};
use crate::composer_outbox_ffi::state::{ComposerOutboxState, clamp_drain_budget};
use crate::composer_outbox_ffi::types::{
    ComposerOutboxWakeListener, FfiComposerAttachment, FfiComposerChangeBatch, FfiComposerDraftKey,
    FfiComposerDraftState, FfiComposerError, FfiComposerModelSelection, FfiValidatedSendPayload,
};

/// Unified synchronous UniFFI handle owning both [`ComposerStore`] and [`OutboxDeliveryEngine`].
///
/// Holding both pure stores under one lock guarantees atomic `submit_draft_to_outbox` without
/// lock-order inversion, while listener callbacks always execute outside every lock inside
/// `catch_unwind`.
#[derive(uniffi::Object)]
pub struct ComposerOutboxHandle {
    state: Mutex<ComposerOutboxState>,
    listener: Mutex<Option<(u64, Arc<dyn ComposerOutboxWakeListener>)>>,
    next_listener_id: AtomicU64,
    listener_failures: AtomicU64,
}

impl ComposerOutboxHandle {
    fn lock_state_composer(&self) -> Result<MutexGuard<'_, ComposerOutboxState>, FfiComposerError> {
        self.state.lock().map_err(|_| FfiComposerError::Poisoned)
    }

    fn lock_state_outbox(&self) -> Result<MutexGuard<'_, ComposerOutboxState>, FfiOutboxError> {
        self.state.lock().map_err(|_| FfiOutboxError::Poisoned)
    }

    fn lock_listener(&self) -> MutexGuard<'_, Option<(u64, Arc<dyn ComposerOutboxWakeListener>)>> {
        self.listener.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn mutate_composer<R>(
        &self,
        op: impl FnOnce(&mut ComposerStore) -> Result<R, FfiComposerError>,
    ) -> Result<R, FfiComposerError> {
        let (result, wake) = {
            let mut guard = self.lock_state_composer()?;
            let result = op(&mut guard.composer)?;
            let wake = guard.take_wake();
            (result, wake)
        };
        if let Some(signal) = wake {
            self.notify_wake(signal);
        }
        Ok(result)
    }

    fn mutate_outbox<R>(
        &self,
        op: impl FnOnce(&mut OutboxDeliveryEngine) -> Result<R, FfiOutboxError>,
    ) -> Result<R, FfiOutboxError> {
        let (result, wake) = {
            let mut guard = self.lock_state_outbox()?;
            let result = op(&mut guard.outbox)?;
            let wake = guard.take_wake();
            (result, wake)
        };
        if let Some(signal) = wake {
            self.notify_wake(signal);
        }
        Ok(result)
    }

    fn notify_wake(&self, signal: FfiComposerOutboxWakeSignal) {
        let listener = self.lock_listener().as_ref().map(|(_, l)| Arc::clone(l));
        let Some(listener) = listener else {
            if let Ok(mut guard) = self.state.lock() {
                guard.wake_armed = true;
            }
            return;
        };

        let outcome = catch_unwind(AssertUnwindSafe(|| {
            listener.on_composer_outbox_wake(signal)
        }));
        if !matches!(outcome, Ok(Ok(()))) {
            self.listener_failures.fetch_add(1, Ordering::Relaxed);
            if let Ok(mut guard) = self.state.lock() {
                guard.wake_armed = true;
            }
        }
    }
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

    pub fn subscribe_wake(
        &self,
        listener: Arc<dyn ComposerOutboxWakeListener>,
    ) -> Result<u64, FfiOutboxError> {
        let id = self.next_listener_id.fetch_add(1, Ordering::Relaxed);
        {
            let mut slot = self.lock_listener();
            *slot = Some((id, listener));
        }
        let wake = {
            let mut guard = self.lock_state_outbox()?;
            guard.wake_armed = true;
            guard.take_wake()
        };
        if let Some(signal) = wake {
            self.notify_wake(signal);
        }
        Ok(id)
    }

    pub fn unsubscribe_wake(&self, subscription_id: u64) -> bool {
        let mut slot = self.lock_listener();
        if slot.as_ref().is_some_and(|(id, _)| *id == subscription_id) {
            *slot = None;
            true
        } else {
            false
        }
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
            .map(Into::into))
    }

    pub fn set_draft_text(
        &self,
        key: FfiComposerDraftKey,
        text: String,
        now_ms: u64,
    ) -> Result<FfiComposerDraftState, FfiComposerError> {
        self.mutate_composer(|store| {
            store
                .set_draft_text(key.into(), text, now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn add_attachment(
        &self,
        key: FfiComposerDraftKey,
        manifest: FfiComposerAttachment,
        now_ms: u64,
    ) -> Result<FfiComposerDraftState, FfiComposerError> {
        self.mutate_composer(|store| {
            store
                .add_attachment(key.into(), manifest.into(), now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn remove_attachment(
        &self,
        key: FfiComposerDraftKey,
        attachment_id: String,
        now_ms: u64,
    ) -> Result<bool, FfiComposerError> {
        let core_key: ComposerDraftKey = key.into();
        self.mutate_composer(|store| {
            store
                .remove_attachment(&core_key, &attachment_id, now_ms)
                .map_err(Into::into)
        })
    }

    pub fn rebase_draft_attachments(
        &self,
        key: FfiComposerDraftKey,
        current_documents_uri: String,
        now_ms: u64,
    ) -> Result<FfiComposerDraftState, FfiComposerError> {
        let core_key: ComposerDraftKey = key.into();
        self.mutate_composer(|store| {
            store
                .rebase_draft_attachments(&core_key, &current_documents_uri, now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn set_model_selection(
        &self,
        key: FfiComposerDraftKey,
        selection: FfiComposerModelSelection,
        now_ms: u64,
    ) -> Result<FfiComposerDraftState, FfiComposerError> {
        self.mutate_composer(|store| {
            store
                .set_model_selection(key.into(), selection.into(), now_ms)
                .map(Into::into)
                .map_err(Into::into)
        })
    }

    pub fn set_draft_context(
        &self,
        key: FfiComposerDraftKey,
        reply_to_message_id: Option<String>,
        editing_outbox_entry_id: Option<String>,
        now_ms: u64,
    ) -> Result<FfiComposerDraftState, FfiComposerError> {
        self.mutate_composer(|store| {
            store
                .set_draft_context(
                    key.into(),
                    reply_to_message_id,
                    editing_outbox_entry_id,
                    now_ms,
                )
                .map(Into::into)
                .map_err(Into::into)
        })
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
        self.mutate_composer(|store| {
            Ok(store.clear_draft(&core_key, preserve_model_selection, now_ms))
        })
    }

    /// Atomically validate the draft for `key`, enqueue it idempotently into the outbox under
    /// `client_request_id`, and clear the draft only if newly enqueued.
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
            let validated = guard.composer.validate_for_send(&core_key, now_ms)?;
            let payload_json =
                serde_json::to_string(&validated).map_err(|err| FfiOutboxError::Internal {
                    reason: format!("failed to serialize validated draft payload: {err}"),
                })?;
            let attachment_paths: Vec<String> = validated
                .attachments
                .iter()
                .map(|a| a.file_path.clone())
                .collect();
            let request = OutboxEnqueueRequest {
                entry_id,
                client_request_id,
                environment_id: core_key.environment_id.clone(),
                scope_id: core_key.scope_id.clone(),
                kind: kind.into(),
                payload_json,
                attachment_paths,
                tombstone_epoch: None,
            };
            let enqueue_outcome = guard.outbox.enqueue(request, now_ms)?;
            let draft_cleared = match enqueue_outcome {
                OutboxEnqueueOutcome::Enqueued { .. } => {
                    guard
                        .composer
                        .clear_draft(&core_key, preserve_model_selection, now_ms)
                }
                OutboxEnqueueOutcome::DuplicateIgnored { .. } => false,
            };
            let wake = guard.take_wake();
            (
                FfiSubmitDraftOutcome {
                    enqueue_outcome: enqueue_outcome.into(),
                    draft_cleared,
                },
                wake,
            )
        };
        if let Some(signal) = wake {
            self.notify_wake(signal);
        }
        Ok(outcome)
    }

    pub fn set_migration_cleanup_complete(&self, complete: bool) -> Result<(), FfiOutboxError> {
        let mut guard = self.lock_state_outbox()?;
        guard.outbox.set_migration_cleanup_complete(complete);
        Ok(())
    }

    pub fn set_tombstone_floor(
        &self,
        environment_id: String,
        floor_epoch: u64,
        now_ms: u64,
    ) -> Result<u32, FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            Ok(outbox.set_tombstone_floor(environment_id, floor_epoch, now_ms))
        })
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

    pub fn cancel_outbox_entry(
        &self,
        entry_id: String,
        now_ms: u64,
    ) -> Result<FfiOutboxEntry, FfiOutboxError> {
        self.mutate_outbox(|outbox| {
            outbox
                .cancel_entry(&entry_id, now_ms)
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

    pub fn drain_composer_changes(
        &self,
        byte_budget: u64,
    ) -> Result<FfiComposerChangeBatch, FfiComposerError> {
        let clamped = clamp_drain_budget(byte_budget);
        let mut guard = self.lock_state_composer()?;
        let batch = guard.composer.drain_changes(clamped);
        if !batch.has_more && guard.outbox.pending_changes() == 0 {
            guard.wake_armed = true;
        }
        Ok(batch.into())
    }

    pub fn drain_outbox_changes(
        &self,
        byte_budget: u64,
    ) -> Result<FfiOutboxChangeBatch, FfiOutboxError> {
        let clamped = clamp_drain_budget(byte_budget);
        let mut guard = self.lock_state_outbox()?;
        let batch = guard.outbox.drain_changes(clamped);
        if !batch.has_more && guard.composer.pending_changes() == 0 {
            guard.wake_armed = true;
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
