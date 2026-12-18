//! Ownership-verified outbox edit session lifecycle (`ActiveEditSession`) for
//! [`ComposerOutboxState`].
//!
//! Invariants:
//! - Every active edit session is bound to `(ComposerDraftKey, entry_id, client_request_id)`.
//! - Cross-environment, cross-scope, and competing edit reservations are rejected BEFORE mutating
//!   any state (so failed edits emit zero spurious changes).
//! - Starting an edit stashes any pre-existing unsent composer draft and hydrates the editing
//!   draft strictly from the queued outbox entry's own payload/attachments.
//! - Committing, cancelling the edit, or cancelling the underlying outbox entry atomically
//!   clears the reservation and restores the stashed pre-edit draft.

use goat2_client_core::composer::{
    ComposerDraft, ComposerDraftKey, ComposerDraftState, MAX_DRAFT_TEXT_BYTES, ValidatedSendPayload,
};
use goat2_client_core::outbox_delivery::{
    OutboxDeliveryError, OutboxEnqueueOutcome, OutboxEnqueueRequest, OutboxEntry, OutboxEntryStatus,
};

use crate::composer_outbox_ffi::outbox_types::{
    FfiOutboxEntryKind, FfiOutboxError, FfiSubmitDraftOutcome,
};
use crate::composer_outbox_ffi::state::ComposerOutboxState;
use crate::composer_outbox_ffi::types::FfiComposerError;

/// Active edit reservation tying one composer draft key to one exact outbox entry & request ID.
#[derive(Debug, Clone)]
pub(crate) struct ActiveEditSession {
    pub(crate) entry_id: String,
    pub(crate) client_request_id: String,
    /// Pre-existing unsent draft stashed when entering edit mode, restored upon commit or cancel.
    pub(crate) stashed_draft: Option<ComposerDraftState>,
}

impl ComposerOutboxState {
    /// Synchronize composer draft context with outbox edit reservations atomically.
    pub(crate) fn set_draft_context_atomic(
        &mut self,
        key: ComposerDraftKey,
        reply_to_message_id: Option<String>,
        editing_outbox_entry_id: Option<String>,
        now_ms: u64,
    ) -> Result<ComposerDraftState, FfiComposerError> {
        let normalized_edit = editing_outbox_entry_id.filter(|s| !s.trim().is_empty());

        match normalized_edit {
            Some(entry_id) => {
                if let Some(active) = self.active_edits.get(&key)
                    && active.entry_id == entry_id
                {
                    return self
                        .composer
                        .set_draft_context(key, reply_to_message_id, Some(entry_id), now_ms)
                        .map_err(Into::into);
                }
                if self.active_edits.contains_key(&key) {
                    return Err(FfiComposerError::Conflict {
                        reason:
                            "draft already has an active edit session; cancel or submit it first"
                                .into(),
                    });
                }
                let mut state = self
                    .start_edit_session(key, &entry_id, None, now_ms)
                    .map_err(map_outbox_ffi_to_composer_err)?;
                if reply_to_message_id.is_some() {
                    state = self.composer.set_draft_context(
                        state.key,
                        reply_to_message_id,
                        Some(entry_id),
                        now_ms,
                    )?;
                }
                Ok(state)
            }
            None => {
                if let Some(session) = self.active_edits.remove(&key) {
                    let _ = self.outbox.cancel_editing_entry(
                        &session.entry_id,
                        &key.environment_id,
                        &key.scope_id,
                        &session.client_request_id,
                        now_ms,
                    );
                    self.restore_stashed_draft(&key, session.stashed_draft, false, now_ms);
                }
                self.composer
                    .set_draft_context(key, reply_to_message_id, None, now_ms)
                    .map_err(Into::into)
            }
        }
    }

    /// Atomically reserve a queued outbox entry for editing, stash any pre-existing unsent draft,
    /// and hydrate the editing draft from the queued entry's own complete payload/attachments.
    pub(crate) fn begin_editing_outbox_entry_atomic(
        &mut self,
        key: ComposerDraftKey,
        entry_id: &str,
        initial_text: String,
        now_ms: u64,
    ) -> Result<ComposerDraftState, FfiOutboxError> {
        self.start_edit_session(key, entry_id, Some(initial_text), now_ms)
    }

    /// Atomically cancel an active edit session, release the ownership-verified outbox
    /// reservation, and restore any stashed pre-edit draft.
    pub(crate) fn cancel_editing_outbox_entry_atomic(
        &mut self,
        key: &ComposerDraftKey,
        now_ms: u64,
    ) -> Result<Option<OutboxEntry>, FfiOutboxError> {
        let Some(session) = self.active_edits.remove(key) else {
            return Ok(None);
        };
        let released = self
            .outbox
            .cancel_editing_entry(
                &session.entry_id,
                &key.environment_id,
                &key.scope_id,
                &session.client_request_id,
                now_ms,
            )
            .ok();
        self.restore_stashed_draft(key, session.stashed_draft, false, now_ms);
        Ok(released)
    }

    /// Atomically cancel an outbox entry and invalidate any bound edit session (restoring the
    /// user's stashed pre-edit draft) so a cancelled entry can never leave a stale edit behind.
    pub(crate) fn cancel_outbox_entry_atomic(
        &mut self,
        entry_id: &str,
        now_ms: u64,
    ) -> Result<OutboxEntry, FfiOutboxError> {
        let removed = self.outbox.cancel_entry(entry_id, now_ms)?;
        let matching_key = self
            .active_edits
            .iter()
            .find(|(_, session)| {
                session.entry_id == removed.entry_id
                    && session.client_request_id == removed.client_request_id
            })
            .map(|(k, _)| k.clone());
        if let Some(key) = matching_key
            && let Some(session) = self.active_edits.remove(&key)
        {
            self.restore_stashed_draft(&key, session.stashed_draft, false, now_ms);
        }
        Ok(removed)
    }

    /// Clear a draft and release any owned edit reservation atomically.
    pub(crate) fn clear_draft_atomic(
        &mut self,
        key: &ComposerDraftKey,
        preserve_model_selection: bool,
        now_ms: u64,
    ) -> bool {
        if let Some(session) = self.active_edits.remove(key) {
            let _ = self.outbox.cancel_editing_entry(
                &session.entry_id,
                &key.environment_id,
                &key.scope_id,
                &session.client_request_id,
                now_ms,
            );
            self.restore_stashed_draft(
                key,
                session.stashed_draft,
                preserve_model_selection,
                now_ms,
            );
            return true;
        }
        self.composer
            .clear_draft(key, preserve_model_selection, now_ms)
    }

    /// Atomically commit an owned edit session OR enqueue a new entry idempotently.
    pub(crate) fn submit_draft_atomic(
        &mut self,
        core_key: ComposerDraftKey,
        entry_id: String,
        client_request_id: String,
        kind: FfiOutboxEntryKind,
        preserve_model_selection: bool,
        now_ms: u64,
    ) -> Result<FfiSubmitDraftOutcome, FfiOutboxError> {
        if let Some(session) = self.active_edits.get(&core_key).cloned() {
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
            let edited = self.outbox.commit_edit_before_send(
                &session.entry_id,
                &core_key.environment_id,
                &core_key.scope_id,
                &session.client_request_id,
                payload_json,
                attachment_paths,
                now_ms,
            )?;
            let removed_session = self.active_edits.remove(&core_key);
            let stashed = removed_session.and_then(|s| s.stashed_draft);
            let draft_cleared =
                self.restore_stashed_draft(&core_key, stashed, preserve_model_selection, now_ms);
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

    fn start_edit_session(
        &mut self,
        key: ComposerDraftKey,
        entry_id: &str,
        initial_text_override: Option<String>,
        now_ms: u64,
    ) -> Result<ComposerDraftState, FfiOutboxError> {
        if key.environment_id.trim().is_empty() || key.scope_id.trim().is_empty() {
            return Err(FfiOutboxError::InvalidInput {
                field: "draft_key".into(),
                reason: "environment_id and scope_id must not be empty".into(),
            });
        }
        if let Some(ref text) = initial_text_override {
            if text.contains('\0') {
                return Err(FfiOutboxError::InvalidInput {
                    field: "initial_text".into(),
                    reason: "draft text must not contain NUL bytes".into(),
                });
            }
            if text.len() > MAX_DRAFT_TEXT_BYTES {
                return Err(FfiOutboxError::InvalidInput {
                    field: "initial_text".into(),
                    reason: format!(
                        "draft text exceeds maximum size of {MAX_DRAFT_TEXT_BYTES} bytes"
                    ),
                });
            }
        }
        if self.active_edits.contains_key(&key) {
            return Err(FfiOutboxError::Conflict {
                reason: "draft already has an active edit session; cancel or submit it first"
                    .into(),
            });
        }

        // Pre-validate entry ownership & state BEFORE mutating either store (zero spurious events on failure).
        let entry = self
            .outbox
            .get_entry(entry_id)
            .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                entry_id: entry_id.to_owned(),
            })?
            .clone();
        if entry.environment_id != key.environment_id || entry.scope_id != key.scope_id {
            return Err(FfiOutboxError::Conflict {
                reason: format!(
                    "outbox entry `{entry_id}` belongs to `{}:{}` and cannot be edited from `{}:{}`",
                    entry.environment_id, entry.scope_id, key.environment_id, key.scope_id
                ),
            });
        }
        if entry.status != OutboxEntryStatus::Queued
            || entry.lifetime_attempts > 0
            || entry.is_editing
        {
            return Err(FfiOutboxError::Conflict {
                reason: format!("outbox entry `{entry_id}` is not available for editing"),
            });
        }

        let hydrated = hydrate_edit_draft(&key, &entry, initial_text_override, now_ms);
        let stashed_draft = self.composer.get_draft(&key).cloned();

        // Reserve outbox entry AFTER all preconditions passed.
        let reserved = self.outbox.begin_editing_entry(
            entry_id,
            &key.environment_id,
            &key.scope_id,
            now_ms,
        )?;
        let replaced = match self.composer.replace_draft_state(hydrated) {
            Ok(state) => state,
            Err(err) => {
                let _ = self.outbox.cancel_editing_entry(
                    entry_id,
                    &key.environment_id,
                    &key.scope_id,
                    &reserved.client_request_id,
                    now_ms,
                );
                return Err(err.into());
            }
        };

        self.active_edits.insert(
            key,
            ActiveEditSession {
                entry_id: reserved.entry_id,
                client_request_id: reserved.client_request_id,
                stashed_draft,
            },
        );
        Ok(replaced)
    }

    fn restore_stashed_draft(
        &mut self,
        key: &ComposerDraftKey,
        stashed: Option<ComposerDraftState>,
        preserve_model_selection: bool,
        now_ms: u64,
    ) -> bool {
        if let Some(previous) = stashed {
            let _ = self.composer.replace_draft_state(previous);
            false
        } else {
            self.composer
                .clear_draft(key, preserve_model_selection, now_ms)
        }
    }
}

fn hydrate_edit_draft(
    key: &ComposerDraftKey,
    entry: &OutboxEntry,
    initial_text_override: Option<String>,
    now_ms: u64,
) -> ComposerDraftState {
    if let Ok(validated) = serde_json::from_str::<ValidatedSendPayload>(&entry.payload_json) {
        let text = initial_text_override.unwrap_or(validated.text);
        let attachment_paths = validated
            .attachments
            .iter()
            .map(|a| a.file_path.clone())
            .collect();
        ComposerDraftState {
            key: key.clone(),
            draft: ComposerDraft {
                text,
                attachment_paths,
                updated_at_ms: now_ms,
            },
            attachments: validated.attachments,
            model_selection: validated.model_selection,
            reply_to_message_id: validated.reply_to_message_id,
            editing_outbox_entry_id: Some(entry.entry_id.clone()),
        }
    } else {
        let text = initial_text_override.unwrap_or_default();
        ComposerDraftState {
            key: key.clone(),
            draft: ComposerDraft {
                text,
                attachment_paths: Vec::new(),
                updated_at_ms: now_ms,
            },
            attachments: Vec::new(),
            model_selection: None,
            reply_to_message_id: None,
            editing_outbox_entry_id: Some(entry.entry_id.clone()),
        }
    }
}

fn map_outbox_ffi_to_composer_err(err: FfiOutboxError) -> FfiComposerError {
    match err {
        FfiOutboxError::EntryNotFound { entry_id } => FfiComposerError::NotFound {
            entity: "outbox_entry".into(),
            id: entry_id,
        },
        FfiOutboxError::InvalidInput { field, reason } => {
            FfiComposerError::InvalidDraft { field, reason }
        }
        FfiOutboxError::Poisoned => FfiComposerError::Poisoned,
        other => FfiComposerError::Conflict {
            reason: other.to_string(),
        },
    }
}
