//! Internal state container, independent per-queue wake arming, handle locking helpers, and
//! standalone pure UniFFI helpers for `composer_outbox_ffi`.

use std::collections::{BTreeMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;
use std::sync::{Arc, MutexGuard, PoisonError};

use goat2_client_core::composer::{
    ComposerDraft, ComposerDraftKey, ComposerDraftState, ComposerStore, MAX_DRAFT_TEXT_BYTES,
    ValidatedSendPayload, extract_trigger, rebase_ios_container_attachment_path,
    replace_trigger_token, validate_attachment_manifest,
};
use goat2_client_core::contracts::DEFAULT_DRAIN_BATCH_BYTES;
use goat2_client_core::outbox_delivery::{OutboxDeliveryEngine, OutboxEntry, RetryPolicy};

use crate::composer_outbox_ffi::edit_session::{ActiveEditSession, CompletedEditRecord};
use crate::composer_outbox_ffi::handle::ComposerOutboxHandle;
use crate::composer_outbox_ffi::outbox_types::{FfiComposerOutboxWakeSignal, FfiOutboxError};
use crate::composer_outbox_ffi::persistence::{OutboxFileStore, OutboxLoadError};
use crate::composer_outbox_ffi::types::{
    ComposerOutboxWakeListener, FfiComposerDraftState, FfiComposerError, FfiComposerTriggerMatch,
    FfiTokenReplacement,
};

const MAX_DRAIN_BUDGET_BYTES: u64 = 1024 * 1024;
pub(crate) const MAX_COMPLETED_EDIT_SESSIONS: usize = 1_024;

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

/// Wake payload paired with which independent queue flag(s) were disarmed for this wake.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PendingWake {
    pub(crate) signal: FfiComposerOutboxWakeSignal,
    pub(crate) disarmed_composer: bool,
    pub(crate) disarmed_outbox: bool,
}

pub(crate) struct ComposerOutboxState {
    pub(crate) composer: ComposerStore,
    pub(crate) outbox: OutboxDeliveryEngine,
    pub(crate) store: Option<OutboxFileStore>,
    pub(crate) active_edits: BTreeMap<ComposerDraftKey, ActiveEditSession>,
    pub(crate) next_edit_session_id: u64,
    pub(crate) completed_edit_order: VecDeque<u64>,
    pub(crate) completed_edit_sessions: BTreeMap<u64, CompletedEditRecord>,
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
            store: None,
            active_edits: BTreeMap::new(),
            next_edit_session_id: 0,
            completed_edit_order: VecDeque::new(),
            completed_edit_sessions: BTreeMap::new(),
            composer_wake_armed: true,
            outbox_wake_armed: true,
        }
    }

    pub(crate) fn open_persistent(
        store: OutboxFileStore,
        policy: RetryPolicy,
        quarantine_on_corrupt: bool,
    ) -> Result<Self, FfiOutboxError> {
        policy.validate()?;
        let outbox = match store.load_snapshot() {
            Ok(Some(snapshot)) => match OutboxDeliveryEngine::from_snapshot(snapshot, policy) {
                Ok((engine, report)) => {
                    if report.mutated_on_restore {
                        // Best-effort write-back: `from_snapshot` is idempotent and the next
                        // durable mutation will persist the reconciled snapshot if startup I/O
                        // hits transient ENOSPC or prewarm read-only storage.
                        let _ = store.save_snapshot(&engine.to_snapshot());
                    }
                    engine
                }
                Err(_) if quarantine_on_corrupt => {
                    store.quarantine_corrupt();
                    OutboxDeliveryEngine::new(policy)
                }
                Err(err) => return Err(err.into()),
            },
            Ok(None) => OutboxDeliveryEngine::new(policy),
            Err(OutboxLoadError::Corrupt(_)) if quarantine_on_corrupt => {
                store.quarantine_corrupt();
                OutboxDeliveryEngine::new(policy)
            }
            Err(err) => return Err(err.into_ffi()),
        };
        Ok(Self {
            composer: ComposerStore::new(),
            outbox,
            store: Some(store),
            active_edits: BTreeMap::new(),
            next_edit_session_id: 0,
            completed_edit_order: VecDeque::new(),
            completed_edit_sessions: BTreeMap::new(),
            composer_wake_armed: true,
            outbox_wake_armed: true,
        })
    }

    pub(crate) fn persist_outbox_with_rollback(
        &mut self,
        previous: OutboxDeliveryEngine,
    ) -> Result<(), FfiOutboxError> {
        if let Some(ref store) = self.store {
            let snapshot = self.outbox.to_snapshot();
            if let Err(err) = store.save_snapshot(&snapshot) {
                self.outbox = previous;
                return Err(err);
            }
        }
        Ok(())
    }

    pub(crate) fn alloc_edit_session_id(&mut self) -> u64 {
        self.next_edit_session_id = self.next_edit_session_id.saturating_add(1);
        self.next_edit_session_id
    }

    pub(crate) fn record_completed_edit(&mut self, id: u64, record: CompletedEditRecord) {
        if self.completed_edit_sessions.contains_key(&id) {
            return;
        }
        while self.completed_edit_order.len() >= MAX_COMPLETED_EDIT_SESSIONS {
            if let Some(evicted) = self.completed_edit_order.pop_front() {
                self.completed_edit_sessions.remove(&evicted);
            }
        }
        self.completed_edit_order.push_back(id);
        self.completed_edit_sessions.insert(id, record);
    }

    pub(crate) fn to_ffi_draft(&self, state: ComposerDraftState) -> FfiComposerDraftState {
        let session_id = self
            .active_edits
            .get(&state.key)
            .map(|session| session.edit_session_id);
        let mut ffi: FfiComposerDraftState = state.into();
        ffi.edit_session_id = session_id;
        ffi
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

    pub(crate) fn mutate_composer_draft(
        &self,
        op: impl FnOnce(&mut ComposerStore) -> Result<ComposerDraftState, FfiComposerError>,
    ) -> Result<FfiComposerDraftState, FfiComposerError> {
        let (result, wake) = {
            let mut guard = self.lock_state_composer()?;
            let state = op(&mut guard.composer)?;
            let ffi = guard.to_ffi_draft(state);
            let wake = guard.take_wake();
            (ffi, wake)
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
            let prev = guard.store.as_ref().map(|_| guard.outbox.clone());
            let durable_before = guard.outbox.durable_version();

            let result = match op(&mut guard.outbox) {
                Ok(val) => val,
                Err(err) => {
                    if let Some(previous) = prev {
                        guard.outbox = previous;
                    }
                    return Err(err);
                }
            };

            if guard.outbox.durable_version() != durable_before
                && let Some(previous) = prev
            {
                guard.persist_outbox_with_rollback(previous)?;
            }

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

/// Strictly parse and verify that an outbox entry's payload & attachment paths round-trip
/// losslessly (recursively across all nested objects/arrays) into a [`ComposerDraftState`].
pub(crate) fn hydrate_edit_draft_strict(
    key: &ComposerDraftKey,
    entry: &OutboxEntry,
    initial_text_override: Option<String>,
    now_ms: u64,
) -> Result<ComposerDraftState, FfiOutboxError> {
    let raw_value: serde_json::Value =
        serde_json::from_str(&entry.payload_json).map_err(|err| FfiOutboxError::InvalidJson {
            context: "outbox.edit.payload_json".into(),
            reason: err.to_string(),
        })?;
    if !raw_value.is_object() {
        return Err(FfiOutboxError::Conflict {
            reason: "raw non-object outbox payload cannot be losslessly edited in composer".into(),
        });
    }

    let validated: ValidatedSendPayload =
        serde_json::from_value(raw_value.clone()).map_err(|err| FfiOutboxError::Conflict {
            reason: format!(
                "outbox payload is not a lossless composer ValidatedSendPayload: {err}"
            ),
        })?;
    let round_tripped =
        serde_json::to_value(&validated).map_err(|err| FfiOutboxError::Internal {
            reason: format!("failed to verify lossless round-trip of payload: {err}"),
        })?;
    if round_tripped != raw_value {
        return Err(FfiOutboxError::Conflict {
            reason:
                "outbox payload contains unsupported or nested fields that would be lost on edit"
                    .into(),
        });
    }
    if validated.key != *key {
        return Err(FfiOutboxError::Conflict {
            reason: "outbox payload draft key does not match entry scope".into(),
        });
    }
    let hydrated_paths: Vec<String> = validated
        .attachments
        .iter()
        .map(|a| a.file_path.clone())
        .collect();
    if hydrated_paths != entry.attachment_paths {
        return Err(FfiOutboxError::Conflict {
            reason: "outbox entry attachment_paths do not match hydrated payload attachments"
                .into(),
        });
    }
    for attachment in &validated.attachments {
        validate_attachment_manifest(attachment)?;
    }

    let text = initial_text_override.unwrap_or(validated.text);
    if text.contains('\0') {
        return Err(FfiOutboxError::InvalidInput {
            field: "text".into(),
            reason: "draft text must not contain NUL bytes".into(),
        });
    }
    if text.len() > MAX_DRAFT_TEXT_BYTES {
        return Err(FfiOutboxError::InvalidInput {
            field: "text".into(),
            reason: format!("draft text exceeds maximum size of {MAX_DRAFT_TEXT_BYTES} bytes"),
        });
    }
    Ok(ComposerDraftState {
        key: key.clone(),
        draft: ComposerDraft {
            text,
            attachment_paths: hydrated_paths,
            updated_at_ms: now_ms,
        },
        attachments: validated.attachments,
        model_selection: validated.model_selection,
        reply_to_message_id: validated.reply_to_message_id,
        editing_outbox_entry_id: Some(entry.entry_id.clone()),
    })
}

pub(crate) fn map_outbox_ffi_to_composer_err(err: FfiOutboxError) -> FfiComposerError {
    match err {
        FfiOutboxError::EntryNotFound { entry_id } => FfiComposerError::NotFound {
            entity: "outbox_entry".into(),
            id: entry_id,
        },
        FfiOutboxError::InvalidInput { field, reason } => {
            FfiComposerError::InvalidDraft { field, reason }
        }
        FfiOutboxError::CapacityExceeded { resource, limit } => {
            FfiComposerError::CapacityExceeded { resource, limit }
        }
        FfiOutboxError::Poisoned => FfiComposerError::Poisoned,
        other => FfiComposerError::Conflict {
            reason: other.to_string(),
        },
    }
}
