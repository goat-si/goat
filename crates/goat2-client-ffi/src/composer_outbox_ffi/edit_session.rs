//! Ownership-verified outbox edit session lifecycle (`ActiveEditSession`) for
//! [`ComposerOutboxState`].
//!
//! Invariants:
//! - Every active edit session has a unique monotonic `edit_session_id` bound to
//!   `(ComposerDraftKey, entry_id, client_request_id)`.
//! - Committing an edit requires the exact `edit_session_id` via `commit_editing_outbox_entry`;
//!   `submit_draft_to_outbox` strictly creates new sends and rejects while an edit session is open,
//!   so stale/repeated edit commits can NEVER accidentally send a restored private draft or commit
//!   a different queued entry.
//! - Only lossless `ThreadMessage`/`BotMessage` `ValidatedSendPayload` entries may be opened for
//!   composer editing (rejecting `OfflineApproval`, `TriageAction`, unknown JSON fields, or
//!   mismatched attachment paths before any reservation occurs).

use goat2_client_core::composer::{
    ComposerDraftKey, ComposerDraftState, MAX_DRAFT_TEXT_BYTES, MAX_DRAFTS_STORED,
};
use goat2_client_core::outbox_delivery::{
    OutboxDeliveryError, OutboxEnqueueOutcome, OutboxEnqueueRequest, OutboxEntry, OutboxEntryKind,
    OutboxEntryStatus,
};

use crate::composer_outbox_ffi::outbox_types::{
    FfiOutboxEntryKind, FfiOutboxError, FfiSubmitDraftOutcome,
};
use crate::composer_outbox_ffi::state::{
    ComposerOutboxState, hydrate_edit_draft_strict, map_outbox_ffi_to_composer_err,
};
use crate::composer_outbox_ffi::types::FfiComposerError;

/// Active edit reservation tying one composer draft key to one exact outbox entry, request ID,
/// and unique monotonic session token.
#[derive(Debug, Clone)]
pub(crate) struct ActiveEditSession {
    pub(crate) edit_session_id: u64,
    pub(crate) entry_id: String,
    pub(crate) client_request_id: String,
    /// Pre-existing unsent draft stashed when entering edit mode, restored upon commit or cancel.
    pub(crate) stashed_draft: Option<ComposerDraftState>,
}

/// Terminal outcome recorded for completed edit sessions to keep replays idempotent and reject
/// stale commits/cancellations cleanly across keys and sessions.
#[derive(Debug, Clone)]
pub(crate) enum CompletedEditRecord {
    Committed {
        key: ComposerDraftKey,
        entry_id: String,
        client_request_id: String,
        sequence_order: u64,
    },
    Cancelled {
        key: ComposerDraftKey,
    },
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
                            "draft already has an active edit session; cancel or commit it first"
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
                if self.active_edits.contains_key(&key) {
                    return Err(FfiComposerError::Conflict {
                        reason: "cannot clear active edit session via set_draft_context; call cancel_editing_outbox_entry with edit_session_id".into(),
                    });
                }
                self.composer
                    .set_draft_context(key, reply_to_message_id, None, now_ms)
                    .map_err(Into::into)
            }
        }
    }

    /// Atomically reserve a queued outbox entry for editing, stash any pre-existing unsent draft,
    /// and hydrate the editing draft strictly from the queued entry's lossless payload.
    pub(crate) fn begin_editing_outbox_entry_atomic(
        &mut self,
        key: ComposerDraftKey,
        entry_id: &str,
        initial_text: String,
        now_ms: u64,
    ) -> Result<ComposerDraftState, FfiOutboxError> {
        self.start_edit_session(key, entry_id, Some(initial_text), now_ms)
    }

    /// Atomically commit an active edit session verified by exact `edit_session_id` token.
    ///
    /// - Replaying an already-committed `edit_session_id` returns `DuplicateIgnored` without
    ///   touching any restored private draft.
    /// - Replaying a cancelled or mismatched `edit_session_id` returns `Conflict`.
    pub(crate) fn commit_editing_outbox_entry_atomic(
        &mut self,
        core_key: ComposerDraftKey,
        edit_session_id: u64,
        preserve_model_selection: bool,
        now_ms: u64,
    ) -> Result<FfiSubmitDraftOutcome, FfiOutboxError> {
        if let Some(active) = self.active_edits.get(&core_key).cloned() {
            if active.edit_session_id != edit_session_id {
                return Err(FfiOutboxError::Conflict {
                    reason: format!(
                        "stale edit_session_id {edit_session_id} does not match active edit session {}",
                        active.edit_session_id
                    ),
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
            let prev = self.store.as_ref().map(|_| self.outbox.clone());
            let edited = self.outbox.commit_edit_before_send(
                &active.entry_id,
                &core_key.environment_id,
                &core_key.scope_id,
                &active.client_request_id,
                payload_json,
                attachment_paths,
                now_ms,
            )?;
            if let Some(previous) = prev {
                self.persist_outbox_with_rollback(previous)?;
            }
            let removed = self.active_edits.remove(&core_key);
            let stashed = removed.and_then(|s| s.stashed_draft);
            self.record_completed_edit(
                active.edit_session_id,
                CompletedEditRecord::Committed {
                    key: core_key.clone(),
                    entry_id: edited.entry_id.clone(),
                    client_request_id: edited.client_request_id.clone(),
                    sequence_order: edited.sequence_order,
                },
            );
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

        match self.completed_edit_sessions.get(&edit_session_id).cloned() {
            Some(CompletedEditRecord::Committed {
                key,
                entry_id,
                client_request_id,
                sequence_order,
            }) => {
                if key != core_key {
                    return Err(FfiOutboxError::Conflict {
                        reason: format!(
                            "edit session {edit_session_id} belongs to a different draft key"
                        ),
                    });
                }
                let exact_status = self
                    .outbox
                    .get_entry(&entry_id)
                    .filter(|live| {
                        live.environment_id == key.environment_id
                            && live.scope_id == key.scope_id
                            && live.client_request_id == client_request_id
                            && live.sequence_order == sequence_order
                    })
                    .map(|live| live.status)
                    .or_else(|| {
                        self.outbox
                            .is_exact_entry_delivered(&entry_id, &client_request_id, sequence_order)
                            .then_some(OutboxEntryStatus::Delivered)
                    });
                let Some(status) = exact_status else {
                    return Err(FfiOutboxError::Conflict {
                        reason: format!(
                            "committed edit entry `{entry_id}` (seq {sequence_order}) is no longer present in outbox"
                        ),
                    });
                };
                Ok(FfiSubmitDraftOutcome {
                    enqueue_outcome: OutboxEnqueueOutcome::DuplicateIgnored {
                        entry_id,
                        client_request_id,
                        status,
                    }
                    .into(),
                    draft_cleared: false,
                })
            }
            Some(CompletedEditRecord::Cancelled { .. }) => Err(FfiOutboxError::Conflict {
                reason: format!("edit session {edit_session_id} was cancelled or invalidated"),
            }),
            None => Err(FfiOutboxError::Conflict {
                reason: format!("edit session {edit_session_id} is not active"),
            }),
        }
    }

    /// Atomically cancel an active edit session verified by exact `edit_session_id`, release the
    /// ownership-verified outbox reservation, record it cancelled, and restore any stashed draft.
    pub(crate) fn cancel_editing_outbox_entry_atomic(
        &mut self,
        key: &ComposerDraftKey,
        edit_session_id: u64,
        now_ms: u64,
    ) -> Result<Option<OutboxEntry>, FfiOutboxError> {
        if let Some(active) = self.active_edits.get(key) {
            if active.edit_session_id != edit_session_id {
                return Err(FfiOutboxError::Conflict {
                    reason: format!(
                        "stale edit_session_id {edit_session_id} does not match active edit session {}",
                        active.edit_session_id
                    ),
                });
            }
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
            self.record_completed_edit(
                session.edit_session_id,
                CompletedEditRecord::Cancelled { key: key.clone() },
            );
            self.restore_stashed_draft(key, session.stashed_draft, false, now_ms);
            return Ok(released);
        }

        match self.completed_edit_sessions.get(&edit_session_id) {
            Some(CompletedEditRecord::Cancelled { key: rec_key }) if rec_key == key => Ok(None),
            Some(CompletedEditRecord::Committed { .. }) => Err(FfiOutboxError::Conflict {
                reason: format!("edit session {edit_session_id} was already committed"),
            }),
            _ => Err(FfiOutboxError::Conflict {
                reason: format!("edit session {edit_session_id} is not active for this draft"),
            }),
        }
    }

    /// Atomically cancel an outbox entry and invalidate any bound edit session.
    pub(crate) fn cancel_outbox_entry_atomic(
        &mut self,
        entry_id: &str,
        now_ms: u64,
    ) -> Result<OutboxEntry, FfiOutboxError> {
        let prev = self.store.as_ref().map(|_| self.outbox.clone());
        let removed = self.outbox.cancel_entry(entry_id, now_ms)?;
        if let Some(previous) = prev {
            self.persist_outbox_with_rollback(previous)?;
        }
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
            self.record_completed_edit(
                session.edit_session_id,
                CompletedEditRecord::Cancelled { key: key.clone() },
            );
            self.restore_stashed_draft(&key, session.stashed_draft, false, now_ms);
        }
        Ok(removed)
    }

    /// Advance the tombstone floor and prune any orphaned edit sessions invalidated by it.
    pub(crate) fn set_tombstone_floor_atomic(
        &mut self,
        environment_id: String,
        floor_epoch: u64,
        now_ms: u64,
    ) -> Result<u32, FfiOutboxError> {
        let floor_before = self.outbox.tombstone_floor(&environment_id);
        let prev = self.store.as_ref().map(|_| self.outbox.clone());
        let count = self
            .outbox
            .set_tombstone_floor(environment_id.clone(), floor_epoch, now_ms);
        let floor_after = self.outbox.tombstone_floor(&environment_id);
        if (floor_after != floor_before || count > 0)
            && let Some(previous) = prev
        {
            self.persist_outbox_with_rollback(previous)?;
        }
        let orphaned_keys: Vec<ComposerDraftKey> = self
            .active_edits
            .iter()
            .filter(|(_, session)| {
                !self.outbox.get_entry(&session.entry_id).is_some_and(|e| {
                    e.is_editing && e.client_request_id == session.client_request_id
                })
            })
            .map(|(k, _)| k.clone())
            .collect();
        for key in orphaned_keys {
            if let Some(session) = self.active_edits.remove(&key) {
                self.record_completed_edit(
                    session.edit_session_id,
                    CompletedEditRecord::Cancelled { key: key.clone() },
                );
                self.restore_stashed_draft(&key, session.stashed_draft, false, now_ms);
            }
        }
        Ok(count)
    }

    /// Clear a draft; refuses untokened clears while an edit session is active so callers must
    /// cancel via `cancel_editing_outbox_entry` with the exact `edit_session_id`.
    pub(crate) fn clear_draft_atomic(
        &mut self,
        key: &ComposerDraftKey,
        preserve_model_selection: bool,
        now_ms: u64,
    ) -> Result<bool, FfiComposerError> {
        if self.active_edits.contains_key(key) {
            return Err(FfiComposerError::Conflict {
                reason: "cannot clear draft while an edit session is active; call cancel_editing_outbox_entry with edit_session_id".into(),
            });
        }
        Ok(self
            .composer
            .clear_draft(key, preserve_model_selection, now_ms))
    }

    /// Atomically enqueue a NEW outbound message from the thread's composer draft.
    ///
    /// Rejects with `Conflict` if an edit session is currently active for `core_key` (callers
    /// must use `commit_editing_outbox_entry` with the explicit `edit_session_id` token).
    pub(crate) fn submit_draft_atomic(
        &mut self,
        core_key: ComposerDraftKey,
        entry_id: String,
        client_request_id: String,
        kind: FfiOutboxEntryKind,
        preserve_model_selection: bool,
        now_ms: u64,
    ) -> Result<FfiSubmitDraftOutcome, FfiOutboxError> {
        if self.active_edits.contains_key(&core_key) {
            return Err(FfiOutboxError::Conflict {
                reason: "cannot submit a new draft while an edit session is active; commit via commit_editing_outbox_entry or cancel editing first".into(),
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
        let prev = self.store.as_ref().map(|_| self.outbox.clone());
        let enqueue_outcome = self.outbox.enqueue(request, now_ms)?;
        if matches!(enqueue_outcome, OutboxEnqueueOutcome::Enqueued { .. })
            && let Some(previous) = prev
        {
            self.persist_outbox_with_rollback(previous)?;
        }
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
                reason: "draft already has an active edit session; cancel or commit it first"
                    .into(),
            });
        }
        if !self.composer.can_store_draft(&key) {
            return Err(FfiOutboxError::CapacityExceeded {
                resource: "composer_drafts".into(),
                limit: MAX_DRAFTS_STORED as u64,
            });
        }

        // Pre-validate entry kind, ownership, state, and lossless payload hydration BEFORE mutating.
        let entry = self
            .outbox
            .get_entry(entry_id)
            .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                entry_id: entry_id.to_owned(),
            })?
            .clone();
        if !matches!(
            entry.kind,
            OutboxEntryKind::ThreadMessage | OutboxEntryKind::BotMessage
        ) {
            return Err(FfiOutboxError::Conflict {
                reason: format!(
                    "outbox entry `{entry_id}` kind {:?} cannot be edited in composer",
                    entry.kind
                ),
            });
        }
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

        let hydrated = hydrate_edit_draft_strict(&key, &entry, initial_text_override, now_ms)?;
        let stashed_draft = self.composer.get_draft(&key).cloned();

        // Reserve outbox entry ONLY after all composer & payload preconditions succeeded.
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

        let edit_session_id = self.alloc_edit_session_id();
        self.active_edits.insert(
            key,
            ActiveEditSession {
                edit_session_id,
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
