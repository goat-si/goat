//! Internal state container, independent per-queue wake arming, atomic draft/outbox transitions,
//! and standalone pure UniFFI helpers for `composer_outbox_ffi`.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;
use std::sync::{Arc, MutexGuard, PoisonError};

use goat2_client_core::composer::{
    ComposerDraftKey, ComposerDraftState, ComposerStore, extract_trigger,
    rebase_ios_container_attachment_path, replace_trigger_token,
};
use goat2_client_core::contracts::DEFAULT_DRAIN_BATCH_BYTES;
use goat2_client_core::outbox_delivery::{
    OutboxDeliveryEngine, OutboxEnqueueOutcome, OutboxEnqueueRequest, OutboxEntry, RetryPolicy,
};

use crate::composer_outbox_ffi::handle::ComposerOutboxHandle;
use crate::composer_outbox_ffi::outbox_types::{
    FfiComposerOutboxWakeSignal, FfiOutboxEntryKind, FfiOutboxError, FfiSubmitDraftOutcome,
};
use crate::composer_outbox_ffi::types::{
    ComposerOutboxWakeListener, FfiComposerError, FfiComposerTriggerMatch, FfiTokenReplacement,
};

const MAX_DRAIN_BUDGET_BYTES: u64 = 1024 * 1024;

/// Standalone pure `@mention` / `/slash` / `$skill` trigger extractor for Swift & Kotlin editors.
#[uniffi::export]
pub fn composer_extract_trigger(
    text: String,
    cursor_utf16: u32,
) -> Option<FfiComposerTriggerMatch> {
    extract_trigger(&text, cursor_utf16).map(Into::into)
}

/// Standalone pure trigger token replacer preventing mid-sentence double spaces.
#[uniffi::export]
pub fn composer_replace_trigger_token(
    text: String,
    range_start_utf16: u32,
    range_end_utf16: u32,
    insertion: String,
    append_space: bool,
    swallow_trailing_space: bool,
) -> FfiTokenReplacement {
    replace_trigger_token(
        &text,
        range_start_utf16,
        range_end_utf16,
        &insertion,
        append_space,
        swallow_trailing_space,
    )
    .into()
}

/// Standalone pure iOS container-UUID attachment path rebaser.
#[uniffi::export]
pub fn composer_rebase_ios_attachment_path(
    attachment_uri: String,
    current_documents_uri: String,
) -> Result<String, FfiComposerError> {
    rebase_ios_container_attachment_path(&attachment_uri, &current_documents_uri)
        .map_err(Into::into)
}

/// Wake payload paired with which independent queue flag(s) were disarmed for this wake so a
/// failed or unsubscribed notification re-arms the exact triggered queue(s).
#[derive(Debug, Clone, Copy)]
pub(crate) struct PendingWake {
    pub(crate) signal: FfiComposerOutboxWakeSignal,
    pub(crate) disarmed_composer: bool,
    pub(crate) disarmed_outbox: bool,
}

pub(crate) struct ComposerOutboxState {
    pub(crate) composer: ComposerStore,
    pub(crate) outbox: OutboxDeliveryEngine,
    /// Independently armed per queue so draining composer vs outbox in any order never permanently
    /// suppresses wakes for the other queue.
    pub(crate) composer_wake_armed: bool,
    pub(crate) outbox_wake_armed: bool,
}

impl ComposerOutboxState {
    pub(crate) fn new(policy: RetryPolicy) -> Self {
        Self {
            composer: ComposerStore::new(),
            outbox: OutboxDeliveryEngine::new(policy),
            composer_wake_armed: true,
            outbox_wake_armed: true,
        }
    }

    pub(crate) fn take_wake(&mut self) -> Option<PendingWake> {
        let composer_pending = self.composer.pending_changes();
        let outbox_pending = self.outbox.pending_changes();
        let trigger_composer = composer_pending > 0 && self.composer_wake_armed;
        let trigger_outbox = outbox_pending > 0 && self.outbox_wake_armed;
        if !trigger_composer && !trigger_outbox {
            return None;
        }
        if trigger_composer {
            self.composer_wake_armed = false;
        }
        if trigger_outbox {
            self.outbox_wake_armed = false;
        }
        Some(PendingWake {
            signal: FfiComposerOutboxWakeSignal {
                composer_revision: self.composer.revision(),
                composer_pending_changes: composer_pending,
                outbox_revision: self.outbox.revision(),
                outbox_pending_changes: outbox_pending,
            },
            disarmed_composer: trigger_composer,
            disarmed_outbox: trigger_outbox,
        })
    }

    pub(crate) fn rearm_failed_wake(&mut self, pending: PendingWake) {
        if pending.disarmed_composer {
            self.composer_wake_armed = true;
        }
        if pending.disarmed_outbox {
            self.outbox_wake_armed = true;
        }
    }

    /// Synchronize composer draft context with outbox edit reservations atomically.
    pub(crate) fn set_draft_context_atomic(
        &mut self,
        key: ComposerDraftKey,
        reply_to_message_id: Option<String>,
        editing_outbox_entry_id: Option<String>,
        now_ms: u64,
    ) -> Result<ComposerDraftState, FfiComposerError> {
        let normalized_edit = editing_outbox_entry_id.filter(|s| !s.trim().is_empty());
        let previous_edit = self
            .composer
            .get_draft(&key)
            .and_then(|state| state.editing_outbox_entry_id.clone());

        if let Some(new_id) = &normalized_edit
            && previous_edit.as_deref() != Some(new_id.as_str())
        {
            self.outbox
                .begin_editing_entry(new_id, now_ms)
                .map_err(map_outbox_to_composer_err)?;
        }

        let updated = match self.composer.set_draft_context(
            key,
            reply_to_message_id,
            normalized_edit.clone(),
            now_ms,
        ) {
            Ok(state) => state,
            Err(err) => {
                if let Some(new_id) = &normalized_edit
                    && previous_edit.as_deref() != Some(new_id.as_str())
                {
                    let _ = self.outbox.cancel_editing_entry(new_id, now_ms);
                }
                return Err(err.into());
            }
        };

        if let Some(prev_id) = &previous_edit
            && normalized_edit.as_deref() != Some(prev_id.as_str())
        {
            let _ = self.outbox.cancel_editing_entry(prev_id, now_ms);
        }

        Ok(updated)
    }

    /// Atomically reserve a queued outbox entry for editing and populate the thread's composer draft.
    pub(crate) fn begin_editing_outbox_entry_atomic(
        &mut self,
        key: ComposerDraftKey,
        entry_id: &str,
        initial_text: String,
        now_ms: u64,
    ) -> Result<ComposerDraftState, FfiOutboxError> {
        let previous_edit = self
            .composer
            .get_draft(&key)
            .and_then(|state| state.editing_outbox_entry_id.clone());
        let reply_to = self
            .composer
            .get_draft(&key)
            .and_then(|state| state.reply_to_message_id.clone());

        self.outbox.begin_editing_entry(entry_id, now_ms)?;
        if let Err(err) = self
            .composer
            .set_draft_text(key.clone(), initial_text, now_ms)
        {
            if previous_edit.as_deref() != Some(entry_id) {
                let _ = self.outbox.cancel_editing_entry(entry_id, now_ms);
            }
            return Err(err.into());
        }
        let updated =
            match self
                .composer
                .set_draft_context(key, reply_to, Some(entry_id.to_owned()), now_ms)
            {
                Ok(state) => state,
                Err(err) => {
                    if previous_edit.as_deref() != Some(entry_id) {
                        let _ = self.outbox.cancel_editing_entry(entry_id, now_ms);
                    }
                    return Err(err.into());
                }
            };
        if let Some(prev_id) = &previous_edit
            && prev_id != entry_id
        {
            let _ = self.outbox.cancel_editing_entry(prev_id, now_ms);
        }
        Ok(updated)
    }

    /// Atomically cancel an active draft edit reservation and clear `editing_outbox_entry_id`.
    pub(crate) fn cancel_editing_outbox_entry_atomic(
        &mut self,
        key: &ComposerDraftKey,
        now_ms: u64,
    ) -> Result<Option<OutboxEntry>, FfiOutboxError> {
        let Some(existing) = self.composer.get_draft(key) else {
            return Ok(None);
        };
        let Some(edit_id) = existing.editing_outbox_entry_id.clone() else {
            return Ok(None);
        };
        let reply_to = existing.reply_to_message_id.clone();
        self.composer
            .set_draft_context(key.clone(), reply_to, None, now_ms)?;
        let released = self.outbox.cancel_editing_entry(&edit_id, now_ms).ok();
        Ok(released)
    }

    /// Atomically commit an edited queued entry OR enqueue a new entry idempotently, clearing the
    /// draft on success and returning `DuplicateIgnored` cleanly on repeated identical submission.
    pub(crate) fn submit_draft_atomic(
        &mut self,
        core_key: ComposerDraftKey,
        entry_id: String,
        client_request_id: String,
        kind: FfiOutboxEntryKind,
        preserve_model_selection: bool,
        now_ms: u64,
    ) -> Result<FfiSubmitDraftOutcome, FfiOutboxError> {
        let editing_id = self
            .composer
            .get_draft(&core_key)
            .and_then(|state| state.editing_outbox_entry_id.clone());

        if let Some(edit_entry_id) = editing_id {
            let validated = self.composer.validate_for_send(&core_key, now_ms)?;
            let payload_json =
                serde_json::to_string(&validated).map_err(|err| FfiOutboxError::Internal {
                    reason: format!("failed to serialize validated draft payload: {err}"),
                })?;
            let attachment_paths: Vec<String> = validated
                .attachments
                .iter()
                .map(|a| a.file_path.clone())
                .collect();
            let edited = self.outbox.edit_before_send(
                &edit_entry_id,
                payload_json,
                attachment_paths,
                now_ms,
            )?;
            let draft_cleared =
                self.composer
                    .clear_draft(&core_key, preserve_model_selection, now_ms);
            return Ok(FfiSubmitDraftOutcome {
                enqueue_outcome: OutboxEnqueueOutcome::Enqueued {
                    entry: Box::new(edited),
                }
                .into(),
                draft_cleared,
            });
        }

        // Idempotent duplicate check BEFORE validating an already-cleared draft.
        if let Some((existing_entry_id, status)) =
            self.outbox.lookup_idempotent_status(&client_request_id)
        {
            return Ok(FfiSubmitDraftOutcome {
                enqueue_outcome: OutboxEnqueueOutcome::DuplicateIgnored {
                    entry_id: existing_entry_id,
                    client_request_id,
                    status,
                }
                .into(),
                draft_cleared: false,
            });
        }

        let validated = self.composer.validate_for_send(&core_key, now_ms)?;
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
        let enqueue_outcome = self.outbox.enqueue(request, now_ms)?;
        let draft_cleared = match enqueue_outcome {
            OutboxEnqueueOutcome::Enqueued { .. } => {
                self.composer
                    .clear_draft(&core_key, preserve_model_selection, now_ms)
            }
            OutboxEnqueueOutcome::DuplicateIgnored { .. } => false,
        };
        Ok(FfiSubmitDraftOutcome {
            enqueue_outcome: enqueue_outcome.into(),
            draft_cleared,
        })
    }
}

fn map_outbox_to_composer_err(
    err: goat2_client_core::outbox_delivery::OutboxDeliveryError,
) -> FfiComposerError {
    match err {
        goat2_client_core::outbox_delivery::OutboxDeliveryError::EntryNotFound { entry_id } => {
            FfiComposerError::NotFound {
                entity: "outbox_entry".into(),
                id: entry_id,
            }
        }
        other => FfiComposerError::Conflict {
            reason: other.to_string(),
        },
    }
}

pub(crate) fn clamp_drain_budget(byte_budget: u64) -> u64 {
    if byte_budget == 0 {
        DEFAULT_DRAIN_BATCH_BYTES
    } else {
        byte_budget.min(MAX_DRAIN_BUDGET_BYTES)
    }
}

impl ComposerOutboxHandle {
    pub(crate) fn lock_state_composer(
        &self,
    ) -> Result<MutexGuard<'_, ComposerOutboxState>, FfiComposerError> {
        self.state.lock().map_err(|_| FfiComposerError::Poisoned)
    }

    pub(crate) fn lock_state_outbox(
        &self,
    ) -> Result<MutexGuard<'_, ComposerOutboxState>, FfiOutboxError> {
        self.state.lock().map_err(|_| FfiOutboxError::Poisoned)
    }

    pub(crate) fn lock_listener(
        &self,
    ) -> MutexGuard<'_, Option<(u64, Arc<dyn ComposerOutboxWakeListener>)>> {
        self.listener.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn mutate_composer<R>(
        &self,
        op: impl FnOnce(&mut ComposerStore) -> Result<R, FfiComposerError>,
    ) -> Result<R, FfiComposerError> {
        let (result, wake) = {
            let mut guard = self.lock_state_composer()?;
            let result = op(&mut guard.composer)?;
            let wake = guard.take_wake();
            (result, wake)
        };
        if let Some(pending) = wake {
            self.notify_wake(pending);
        }
        Ok(result)
    }

    pub(crate) fn mutate_outbox<R>(
        &self,
        op: impl FnOnce(&mut OutboxDeliveryEngine) -> Result<R, FfiOutboxError>,
    ) -> Result<R, FfiOutboxError> {
        let (result, wake) = {
            let mut guard = self.lock_state_outbox()?;
            let result = op(&mut guard.outbox)?;
            let wake = guard.take_wake();
            (result, wake)
        };
        if let Some(pending) = wake {
            self.notify_wake(pending);
        }
        Ok(result)
    }

    pub(crate) fn notify_wake(&self, pending: PendingWake) {
        let listener = { self.lock_listener().as_ref().map(|(_, l)| Arc::clone(l)) };
        let Some(listener) = listener else {
            if let Ok(mut guard) = self.state.lock() {
                guard.rearm_failed_wake(pending);
            }
            return;
        };

        let outcome = catch_unwind(AssertUnwindSafe(|| {
            listener.on_composer_outbox_wake(pending.signal)
        }));
        drop(listener);
        if !matches!(outcome, Ok(Ok(()))) {
            self.listener_failures.fetch_add(1, Ordering::Relaxed);
            if let Ok(mut guard) = self.state.lock() {
                guard.rearm_failed_wake(pending);
            }
        }
    }
}
