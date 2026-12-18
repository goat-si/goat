//! Per-thread composer draft store, model/effort/mode selection state, safe send validation,
//! and byte-budgeted pull-drain change queue (`M1-E`).

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::composer::attachments::{
    ComposerAttachmentManifest, MAX_ATTACHMENTS_PER_DRAFT, MAX_TOTAL_ATTACHMENTS_BYTES,
    rebase_ios_container_attachment_path, validate_attachment_manifest,
};
use crate::composer::{ComposerDraft, ComposerDraftKey, ComposerError};
use crate::contracts::{CoreContractError, DEFAULT_DRAIN_BATCH_BYTES};

/// Maximum UTF-8 byte length of a single composer draft payload (128 KiB).
pub const MAX_DRAFT_TEXT_BYTES: usize = 128 * 1024;

/// Maximum concurrent per-thread drafts retained in memory.
pub const MAX_DRAFTS_STORED: usize = 256;

const COMPOSER_CHANGE_OVERHEAD_BYTES: u64 = 96;

/// Model reasoning effort option selected in the composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    Low,
    Medium,
    High,
    Max,
}

/// Interaction mode selected in the composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComposerInteractionMode {
    Default,
    Plan,
    Review,
    Steer,
}

/// Active model, effort, and interaction mode attached to a composer draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerModelSelection {
    pub provider_instance_id: String,
    pub model_id: String,
    pub reasoning_effort: Option<ReasoningEffort>,
    pub interaction_mode: ComposerInteractionMode,
}

/// Full composer state for one thread/bot/new-task draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerDraftState {
    pub key: ComposerDraftKey,
    pub draft: ComposerDraft,
    pub attachments: Vec<ComposerAttachmentManifest>,
    pub model_selection: Option<ComposerModelSelection>,
    pub reply_to_message_id: Option<String>,
    pub editing_outbox_entry_id: Option<String>,
}

/// Validated, ready-to-dispatch send payload produced from a composer draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidatedSendPayload {
    pub key: ComposerDraftKey,
    pub text: String,
    pub attachments: Vec<ComposerAttachmentManifest>,
    pub model_selection: Option<ComposerModelSelection>,
    pub reply_to_message_id: Option<String>,
    pub total_attachment_bytes: u64,
    pub validated_at_ms: u64,
}

/// Incremental change emitted by [`ComposerStore`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ComposerChange {
    DraftUpdated { state: ComposerDraftState, rev: u64 },
    DraftCleared { key: ComposerDraftKey, rev: u64 },
}

/// Byte-budgeted change batch returned by [`ComposerStore::drain_changes`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerChangeBatch {
    pub revision: u64,
    pub changes: Vec<ComposerChange>,
    pub has_more: bool,
    pub approx_bytes: u64,
}

/// Pure deterministic store for per-thread composer drafts, attachments, and model selection.
#[derive(Debug, Default)]
pub struct ComposerStore {
    drafts: BTreeMap<ComposerDraftKey, ComposerDraftState>,
    revision: u64,
    changes: VecDeque<ComposerChange>,
}

impl ComposerStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.drafts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.drafts.is_empty()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn pending_changes(&self) -> u64 {
        self.changes.len() as u64
    }

    pub fn get_draft(&self, key: &ComposerDraftKey) -> Option<&ComposerDraftState> {
        self.drafts.get(key)
    }

    /// Check whether `key` can be stored without exceeding [`MAX_DRAFTS_STORED`].
    pub fn can_store_draft(&self, key: &ComposerDraftKey) -> bool {
        self.drafts.contains_key(key) || self.drafts.len() < MAX_DRAFTS_STORED
    }

    /// Create or update draft text for `key`, rejecting NUL bytes and oversized payloads.
    pub fn set_draft_text(
        &mut self,
        key: ComposerDraftKey,
        text: String,
        now_ms: u64,
    ) -> Result<ComposerDraftState, ComposerError> {
        validate_draft_key(&key)?;
        validate_draft_text(&text)?;
        self.ensure_capacity(&key)?;

        let entry = self
            .drafts
            .entry(key.clone())
            .or_insert_with(|| empty_state(key.clone(), now_ms));
        entry.draft.text = text;
        entry.draft.updated_at_ms = now_ms;
        let snapshot = entry.clone();
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }

    /// Stage an attachment manifest on the draft for `key`.
    pub fn add_attachment(
        &mut self,
        key: ComposerDraftKey,
        manifest: ComposerAttachmentManifest,
        now_ms: u64,
    ) -> Result<ComposerDraftState, ComposerError> {
        validate_draft_key(&key)?;
        validate_attachment_manifest(&manifest)?;
        self.ensure_capacity(&key)?;

        let existing_count = self
            .drafts
            .get(&key)
            .map_or(0, |state| state.attachments.len());
        if existing_count >= MAX_ATTACHMENTS_PER_DRAFT {
            return Err(ComposerError::Contract(
                CoreContractError::CapacityExceeded {
                    resource: "draft_attachments".into(),
                    limit: MAX_ATTACHMENTS_PER_DRAFT as u64,
                },
            ));
        }

        if let Some(state) = self.drafts.get(&key) {
            if state
                .attachments
                .iter()
                .any(|item| item.attachment_id == manifest.attachment_id)
            {
                return Err(ComposerError::Contract(CoreContractError::Conflict {
                    reason: format!("duplicate attachment_id `{}`", manifest.attachment_id),
                }));
            }
            let next_total: u64 = state
                .attachments
                .iter()
                .map(|a| a.byte_size)
                .fold(0u64, u64::saturating_add)
                .saturating_add(manifest.byte_size);
            if next_total > MAX_TOTAL_ATTACHMENTS_BYTES {
                return Err(ComposerError::Contract(
                    CoreContractError::CapacityExceeded {
                        resource: "draft_attachment_bytes".into(),
                        limit: MAX_TOTAL_ATTACHMENTS_BYTES,
                    },
                ));
            }
        }

        let entry = self
            .drafts
            .entry(key.clone())
            .or_insert_with(|| empty_state(key.clone(), now_ms));
        entry
            .draft
            .attachment_paths
            .push(manifest.file_path.clone());
        entry.attachments.push(manifest);
        entry.draft.updated_at_ms = now_ms;
        let snapshot = entry.clone();
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }

    /// Remove a staged attachment by `attachment_id`. Returns `true` if removed.
    pub fn remove_attachment(
        &mut self,
        key: &ComposerDraftKey,
        attachment_id: &str,
        now_ms: u64,
    ) -> Result<bool, ComposerError> {
        let Some(state) = self.drafts.get_mut(key) else {
            return Ok(false);
        };
        let before = state.attachments.len();
        state
            .attachments
            .retain(|item| item.attachment_id != attachment_id);
        if state.attachments.len() == before {
            return Ok(false);
        }
        state.draft.attachment_paths = state
            .attachments
            .iter()
            .map(|a| a.file_path.clone())
            .collect();
        state.draft.updated_at_ms = now_ms;
        let snapshot = state.clone();
        self.push_updated(snapshot);
        Ok(true)
    }

    /// Rebase all staged attachment paths for `key` to `current_documents_uri` (iOS container UUID rotation).
    pub fn rebase_draft_attachments(
        &mut self,
        key: &ComposerDraftKey,
        current_documents_uri: &str,
        now_ms: u64,
    ) -> Result<ComposerDraftState, ComposerError> {
        let Some(existing) = self.drafts.get(key) else {
            return Err(ComposerError::Contract(CoreContractError::NotFound {
                entity: "composer_draft".into(),
                id: format!("{}:{}", key.environment_id, key.scope_id),
            }));
        };
        let mut rebased = Vec::with_capacity(existing.attachments.len());
        for attachment in &existing.attachments {
            let next_path =
                rebase_ios_container_attachment_path(&attachment.file_path, current_documents_uri)?;
            let mut cloned = attachment.clone();
            cloned.file_path = next_path;
            rebased.push(cloned);
        }
        let state = self.drafts.get_mut(key).ok_or_else(|| {
            ComposerError::Contract(CoreContractError::NotFound {
                entity: "composer_draft".into(),
                id: format!("{}:{}", key.environment_id, key.scope_id),
            })
        })?;
        state.draft.attachment_paths = rebased.iter().map(|a| a.file_path.clone()).collect();
        state.attachments = rebased;
        state.draft.updated_at_ms = now_ms;
        let snapshot = state.clone();
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }

    /// Set model, reasoning effort, and interaction mode selection for a draft.
    pub fn set_model_selection(
        &mut self,
        key: ComposerDraftKey,
        selection: ComposerModelSelection,
        now_ms: u64,
    ) -> Result<ComposerDraftState, ComposerError> {
        validate_draft_key(&key)?;
        if selection.provider_instance_id.trim().is_empty()
            || selection.provider_instance_id.contains('\0')
        {
            return Err(ComposerError::InvalidDraft {
                field: "provider_instance_id".into(),
                reason: "provider_instance_id must be non-empty without NUL bytes".into(),
            });
        }
        if selection.model_id.trim().is_empty() || selection.model_id.contains('\0') {
            return Err(ComposerError::InvalidDraft {
                field: "model_id".into(),
                reason: "model_id must be non-empty without NUL bytes".into(),
            });
        }
        self.ensure_capacity(&key)?;

        let entry = self
            .drafts
            .entry(key.clone())
            .or_insert_with(|| empty_state(key.clone(), now_ms));
        entry.model_selection = Some(selection);
        entry.draft.updated_at_ms = now_ms;
        let snapshot = entry.clone();
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }

    /// Set or clear the optional reply target and queued-edit linkage on a draft.
    pub fn set_draft_context(
        &mut self,
        key: ComposerDraftKey,
        reply_to_message_id: Option<String>,
        editing_outbox_entry_id: Option<String>,
        now_ms: u64,
    ) -> Result<ComposerDraftState, ComposerError> {
        validate_draft_key(&key)?;
        self.ensure_capacity(&key)?;
        let entry = self
            .drafts
            .entry(key.clone())
            .or_insert_with(|| empty_state(key.clone(), now_ms));
        entry.reply_to_message_id = reply_to_message_id.filter(|s| !s.trim().is_empty());
        entry.editing_outbox_entry_id = editing_outbox_entry_id.filter(|s| !s.trim().is_empty());
        entry.draft.updated_at_ms = now_ms;
        let snapshot = entry.clone();
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }

    /// Validate a draft and build a safe [`ValidatedSendPayload`].
    ///
    /// Rejects empty payloads (blank text AND zero attachments), oversized text, oversized
    /// attachments, or any invalid manifest. Does NOT clear the draft so callers can clear only
    /// after outbox enqueue succeeds.
    pub fn validate_for_send(
        &self,
        key: &ComposerDraftKey,
        now_ms: u64,
    ) -> Result<ValidatedSendPayload, ComposerError> {
        validate_draft_key(key)?;
        let state = self
            .drafts
            .get(key)
            .ok_or_else(|| ComposerError::InvalidDraft {
                field: "text".into(),
                reason: "cannot send an empty draft".into(),
            })?;

        validate_draft_text(&state.draft.text)?;
        let trimmed = state.draft.text.trim();
        if trimmed.is_empty() && state.attachments.is_empty() {
            return Err(ComposerError::InvalidDraft {
                field: "text".into(),
                reason: "message must contain non-whitespace text or at least one attachment"
                    .into(),
            });
        }

        if state.attachments.len() > MAX_ATTACHMENTS_PER_DRAFT {
            return Err(ComposerError::Contract(
                CoreContractError::CapacityExceeded {
                    resource: "draft_attachments".into(),
                    limit: MAX_ATTACHMENTS_PER_DRAFT as u64,
                },
            ));
        }

        let mut total_attachment_bytes = 0u64;
        for attachment in &state.attachments {
            validate_attachment_manifest(attachment)?;
            total_attachment_bytes = total_attachment_bytes.saturating_add(attachment.byte_size);
        }
        if total_attachment_bytes > MAX_TOTAL_ATTACHMENTS_BYTES {
            return Err(ComposerError::Contract(
                CoreContractError::CapacityExceeded {
                    resource: "draft_attachment_bytes".into(),
                    limit: MAX_TOTAL_ATTACHMENTS_BYTES,
                },
            ));
        }

        Ok(ValidatedSendPayload {
            key: state.key.clone(),
            text: trimmed.to_owned(),
            attachments: state.attachments.clone(),
            model_selection: state.model_selection.clone(),
            reply_to_message_id: state.reply_to_message_id.clone(),
            total_attachment_bytes,
            validated_at_ms: now_ms,
        })
    }

    /// Atomically replace the complete draft state for `state.key` (used when hydrating an
    /// outbox edit session or restoring a stashed pre-edit draft).
    pub fn replace_draft_state(
        &mut self,
        mut state: ComposerDraftState,
    ) -> Result<ComposerDraftState, ComposerError> {
        validate_draft_key(&state.key)?;
        validate_draft_text(&state.draft.text)?;
        self.ensure_capacity(&state.key)?;
        for attachment in &state.attachments {
            validate_attachment_manifest(attachment)?;
        }
        state.draft.attachment_paths = state
            .attachments
            .iter()
            .map(|a| a.file_path.clone())
            .collect();
        self.drafts.insert(state.key.clone(), state.clone());
        self.push_updated(state.clone());
        Ok(state)
    }

    /// Clear text, attachments, and reply/edit context after successful send while preserving
    /// the thread's chosen `model_selection` if `preserve_model_selection` is true and a selection
    /// actually exists (avoiding retaining empty shells that consume draft capacity).
    pub fn clear_draft(
        &mut self,
        key: &ComposerDraftKey,
        preserve_model_selection: bool,
        now_ms: u64,
    ) -> bool {
        if preserve_model_selection
            && self
                .drafts
                .get(key)
                .is_some_and(|state| state.model_selection.is_some())
        {
            if let Some(state) = self.drafts.get_mut(key) {
                state.draft = ComposerDraft {
                    text: String::new(),
                    attachment_paths: Vec::new(),
                    updated_at_ms: now_ms,
                };
                state.attachments.clear();
                state.reply_to_message_id = None;
                state.editing_outbox_entry_id = None;
                let snapshot = state.clone();
                self.push_updated(snapshot);
                return true;
            }
            return false;
        }
        if self.drafts.remove(key).is_none() {
            return false;
        }
        let rev = self.next_rev();
        self.changes.push_back(ComposerChange::DraftCleared {
            key: key.clone(),
            rev,
        });
        true
    }

    /// Drain queued composer changes within `byte_budget` (`0` uses [`DEFAULT_DRAIN_BATCH_BYTES`]).
    pub fn drain_changes(&mut self, byte_budget: u64) -> ComposerChangeBatch {
        let budget = if byte_budget == 0 {
            DEFAULT_DRAIN_BATCH_BYTES
        } else {
            byte_budget
        };
        let mut out = Vec::new();
        let mut used = 0u64;

        while let Some(front) = self.changes.front() {
            let cost = estimate_change_bytes(front);
            if !out.is_empty() && used.saturating_add(cost) > budget {
                break;
            }
            if let Some(change) = self.changes.pop_front() {
                used = used.saturating_add(cost);
                out.push(change);
            }
        }

        ComposerChangeBatch {
            revision: self.revision,
            changes: out,
            has_more: !self.changes.is_empty(),
            approx_bytes: used,
        }
    }

    fn ensure_capacity(&self, key: &ComposerDraftKey) -> Result<(), ComposerError> {
        if !self.drafts.contains_key(key) && self.drafts.len() >= MAX_DRAFTS_STORED {
            return Err(ComposerError::Contract(
                CoreContractError::CapacityExceeded {
                    resource: "composer_drafts".into(),
                    limit: MAX_DRAFTS_STORED as u64,
                },
            ));
        }
        Ok(())
    }

    fn next_rev(&mut self) -> u64 {
        self.revision = self.revision.saturating_add(1);
        self.revision
    }

    fn push_updated(&mut self, state: ComposerDraftState) {
        let rev = self.next_rev();
        self.changes
            .push_back(ComposerChange::DraftUpdated { state, rev });
    }
}

fn empty_state(key: ComposerDraftKey, now_ms: u64) -> ComposerDraftState {
    ComposerDraftState {
        key,
        draft: ComposerDraft {
            text: String::new(),
            attachment_paths: Vec::new(),
            updated_at_ms: now_ms,
        },
        attachments: Vec::new(),
        model_selection: None,
        reply_to_message_id: None,
        editing_outbox_entry_id: None,
    }
}

fn validate_draft_key(key: &ComposerDraftKey) -> Result<(), ComposerError> {
    if key.environment_id.trim().is_empty() {
        return Err(ComposerError::InvalidDraft {
            field: "environment_id".into(),
            reason: "environment_id must not be empty".into(),
        });
    }
    if key.scope_id.trim().is_empty() {
        return Err(ComposerError::InvalidDraft {
            field: "scope_id".into(),
            reason: "scope_id must not be empty".into(),
        });
    }
    Ok(())
}

fn validate_draft_text(text: &str) -> Result<(), ComposerError> {
    if text.contains('\0') {
        return Err(ComposerError::InvalidDraft {
            field: "text".into(),
            reason: "draft text must not contain NUL bytes".into(),
        });
    }
    if text.len() > MAX_DRAFT_TEXT_BYTES {
        return Err(ComposerError::InvalidDraft {
            field: "text".into(),
            reason: format!("draft text exceeds maximum size of {MAX_DRAFT_TEXT_BYTES} bytes"),
        });
    }
    Ok(())
}

fn estimate_change_bytes(change: &ComposerChange) -> u64 {
    let payload = match change {
        ComposerChange::DraftUpdated { state, .. } => {
            let attach_bytes: usize = state
                .attachments
                .iter()
                .map(|a| a.attachment_id.len() + a.file_path.len() + a.file_name.len() + 80)
                .sum();
            (state.key.environment_id.len()
                + state.key.scope_id.len()
                + state.draft.text.len()
                + attach_bytes) as u64
        }
        ComposerChange::DraftCleared { key, .. } => {
            (key.environment_id.len() + key.scope_id.len()) as u64
        }
    };
    COMPOSER_CHANGE_OVERHEAD_BYTES.saturating_add(payload)
}
