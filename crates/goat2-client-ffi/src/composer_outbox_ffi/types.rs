//! Flat UniFFI composer DTOs, errors, and wake listener for `composer_outbox_ffi`.

use goat2_client_core::composer::{
    ComposerAttachmentManifest, ComposerChange, ComposerChangeBatch, ComposerDraftKey,
    ComposerDraftState, ComposerError, ComposerInteractionMode, ComposerModelSelection,
    ComposerTriggerKind, ComposerTriggerMatch, MentionPrefix, ReasoningEffort, TokenReplacement,
    ValidatedSendPayload,
};
use goat2_client_core::contracts::CoreContractError;

use crate::composer_outbox_ffi::outbox_types::FfiComposerOutboxWakeSignal;
use crate::listener::ListenerError;

/// Error surface exported across UniFFI for composer operations.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiComposerError {
    #[error("invalid composer draft `{field}`: {reason}")]
    InvalidDraft { field: String, reason: String },
    #[error("staged attachment path rejected: {reason}")]
    InvalidAttachmentPath { reason: String },
    #[error("{entity} `{id}` was not found")]
    NotFound { entity: String, id: String },
    #[error("state conflict: {reason}")]
    Conflict { reason: String },
    #[error("capacity exceeded for {resource} (limit {limit})")]
    CapacityExceeded { resource: String, limit: u64 },
    #[error("composer/outbox engine lock poisoned")]
    Poisoned,
    #[error("internal composer error: {reason}")]
    Internal { reason: String },
}

impl From<ComposerError> for FfiComposerError {
    fn from(err: ComposerError) -> Self {
        match err {
            ComposerError::InvalidDraft { field, reason } => Self::InvalidDraft { field, reason },
            ComposerError::InvalidAttachmentPath { reason } => {
                Self::InvalidAttachmentPath { reason }
            }
            ComposerError::Contract(contract) => match contract {
                CoreContractError::InvalidInput { field, reason } => {
                    Self::InvalidDraft { field, reason }
                }
                CoreContractError::NotFound { entity, id } => Self::NotFound { entity, id },
                CoreContractError::Conflict { reason } => Self::Conflict { reason },
                CoreContractError::CapacityExceeded { resource, limit } => {
                    Self::CapacityExceeded { resource, limit }
                }
                other => Self::Internal {
                    reason: other.to_string(),
                },
            },
        }
    }
}

/// Foreign wake listener implemented by Swift/Kotlin to drain composer and outbox queues.
#[uniffi::export(foreign)]
pub trait ComposerOutboxWakeListener: Send + Sync {
    fn on_composer_outbox_wake(
        &self,
        signal: FfiComposerOutboxWakeSignal,
    ) -> Result<(), ListenerError>;
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiComposerDraftKey {
    pub environment_id: String,
    pub scope_id: String,
}

impl From<ComposerDraftKey> for FfiComposerDraftKey {
    fn from(v: ComposerDraftKey) -> Self {
        Self {
            environment_id: v.environment_id,
            scope_id: v.scope_id,
        }
    }
}

impl From<FfiComposerDraftKey> for ComposerDraftKey {
    fn from(v: FfiComposerDraftKey) -> Self {
        Self {
            environment_id: v.environment_id,
            scope_id: v.scope_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiComposerAttachment {
    pub attachment_id: String,
    pub file_path: String,
    pub file_name: String,
    pub mime_type: String,
    pub byte_size: u64,
    pub sha256_hex: String,
    pub staged_at_ms: u64,
}

impl From<ComposerAttachmentManifest> for FfiComposerAttachment {
    fn from(v: ComposerAttachmentManifest) -> Self {
        Self {
            attachment_id: v.attachment_id,
            file_path: v.file_path,
            file_name: v.file_name,
            mime_type: v.mime_type,
            byte_size: v.byte_size,
            sha256_hex: v.sha256_hex,
            staged_at_ms: v.staged_at_ms,
        }
    }
}

impl From<FfiComposerAttachment> for ComposerAttachmentManifest {
    fn from(v: FfiComposerAttachment) -> Self {
        Self {
            attachment_id: v.attachment_id,
            file_path: v.file_path,
            file_name: v.file_name,
            mime_type: v.mime_type,
            byte_size: v.byte_size,
            sha256_hex: v.sha256_hex,
            staged_at_ms: v.staged_at_ms,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiReasoningEffort {
    Low,
    Medium,
    High,
    Max,
}

impl From<ReasoningEffort> for FfiReasoningEffort {
    fn from(v: ReasoningEffort) -> Self {
        match v {
            ReasoningEffort::Low => Self::Low,
            ReasoningEffort::Medium => Self::Medium,
            ReasoningEffort::High => Self::High,
            ReasoningEffort::Max => Self::Max,
        }
    }
}

impl From<FfiReasoningEffort> for ReasoningEffort {
    fn from(v: FfiReasoningEffort) -> Self {
        match v {
            FfiReasoningEffort::Low => Self::Low,
            FfiReasoningEffort::Medium => Self::Medium,
            FfiReasoningEffort::High => Self::High,
            FfiReasoningEffort::Max => Self::Max,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiComposerInteractionMode {
    Default,
    Plan,
    Review,
    Steer,
}

impl From<ComposerInteractionMode> for FfiComposerInteractionMode {
    fn from(v: ComposerInteractionMode) -> Self {
        match v {
            ComposerInteractionMode::Default => Self::Default,
            ComposerInteractionMode::Plan => Self::Plan,
            ComposerInteractionMode::Review => Self::Review,
            ComposerInteractionMode::Steer => Self::Steer,
        }
    }
}

impl From<FfiComposerInteractionMode> for ComposerInteractionMode {
    fn from(v: FfiComposerInteractionMode) -> Self {
        match v {
            FfiComposerInteractionMode::Default => Self::Default,
            FfiComposerInteractionMode::Plan => Self::Plan,
            FfiComposerInteractionMode::Review => Self::Review,
            FfiComposerInteractionMode::Steer => Self::Steer,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiComposerModelSelection {
    pub provider_instance_id: String,
    pub model_id: String,
    pub reasoning_effort: Option<FfiReasoningEffort>,
    pub interaction_mode: FfiComposerInteractionMode,
}

impl From<ComposerModelSelection> for FfiComposerModelSelection {
    fn from(v: ComposerModelSelection) -> Self {
        Self {
            provider_instance_id: v.provider_instance_id,
            model_id: v.model_id,
            reasoning_effort: v.reasoning_effort.map(Into::into),
            interaction_mode: v.interaction_mode.into(),
        }
    }
}

impl From<FfiComposerModelSelection> for ComposerModelSelection {
    fn from(v: FfiComposerModelSelection) -> Self {
        Self {
            provider_instance_id: v.provider_instance_id,
            model_id: v.model_id,
            reasoning_effort: v.reasoning_effort.map(Into::into),
            interaction_mode: v.interaction_mode.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiComposerDraftState {
    pub key: FfiComposerDraftKey,
    pub text: String,
    pub attachment_paths: Vec<String>,
    pub updated_at_ms: u64,
    pub attachments: Vec<FfiComposerAttachment>,
    pub model_selection: Option<FfiComposerModelSelection>,
    pub reply_to_message_id: Option<String>,
    pub editing_outbox_entry_id: Option<String>,
    /// Monotonic edit reservation token present while this draft is editing a queued outbox entry.
    pub edit_session_id: Option<u64>,
}

impl From<ComposerDraftState> for FfiComposerDraftState {
    fn from(v: ComposerDraftState) -> Self {
        Self {
            key: v.key.into(),
            text: v.draft.text,
            attachment_paths: v.draft.attachment_paths,
            updated_at_ms: v.draft.updated_at_ms,
            attachments: v.attachments.into_iter().map(Into::into).collect(),
            model_selection: v.model_selection.map(Into::into),
            reply_to_message_id: v.reply_to_message_id,
            editing_outbox_entry_id: v.editing_outbox_entry_id,
            edit_session_id: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiComposerTriggerKind {
    Mention,
    SlashCommand,
    Skill,
}

impl From<ComposerTriggerKind> for FfiComposerTriggerKind {
    fn from(v: ComposerTriggerKind) -> Self {
        match v {
            ComposerTriggerKind::Mention => Self::Mention,
            ComposerTriggerKind::SlashCommand => Self::SlashCommand,
            ComposerTriggerKind::Skill => Self::Skill,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMentionPrefix {
    Capability,
    Skill,
    App,
    File,
    Thread,
}

impl From<MentionPrefix> for FfiMentionPrefix {
    fn from(v: MentionPrefix) -> Self {
        match v {
            MentionPrefix::Capability => Self::Capability,
            MentionPrefix::Skill => Self::Skill,
            MentionPrefix::App => Self::App,
            MentionPrefix::File => Self::File,
            MentionPrefix::Thread => Self::Thread,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiComposerTriggerMatch {
    pub kind: FfiComposerTriggerKind,
    pub query: String,
    pub raw_query: String,
    pub prefix: Option<FfiMentionPrefix>,
    pub range_start_utf8: u32,
    pub range_end_utf8: u32,
    pub range_start_utf16: u32,
    pub range_end_utf16: u32,
}

impl From<ComposerTriggerMatch> for FfiComposerTriggerMatch {
    fn from(v: ComposerTriggerMatch) -> Self {
        Self {
            kind: v.kind.into(),
            query: v.query,
            raw_query: v.raw_query,
            prefix: v.prefix.map(Into::into),
            range_start_utf8: v.range_start_utf8,
            range_end_utf8: v.range_end_utf8,
            range_start_utf16: v.range_start_utf16,
            range_end_utf16: v.range_end_utf16,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTokenReplacement {
    pub text: String,
    pub cursor_utf16: u32,
}

impl From<TokenReplacement> for FfiTokenReplacement {
    fn from(v: TokenReplacement) -> Self {
        Self {
            text: v.text,
            cursor_utf16: v.cursor_utf16,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiValidatedSendPayload {
    pub key: FfiComposerDraftKey,
    pub text: String,
    pub attachments: Vec<FfiComposerAttachment>,
    pub model_selection: Option<FfiComposerModelSelection>,
    pub reply_to_message_id: Option<String>,
    pub total_attachment_bytes: u64,
    pub validated_at_ms: u64,
}

impl From<ValidatedSendPayload> for FfiValidatedSendPayload {
    fn from(v: ValidatedSendPayload) -> Self {
        Self {
            key: v.key.into(),
            text: v.text,
            attachments: v.attachments.into_iter().map(Into::into).collect(),
            model_selection: v.model_selection.map(Into::into),
            reply_to_message_id: v.reply_to_message_id,
            total_attachment_bytes: v.total_attachment_bytes,
            validated_at_ms: v.validated_at_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiComposerChange {
    DraftUpdated {
        state: FfiComposerDraftState,
        rev: u64,
    },
    DraftCleared {
        key: FfiComposerDraftKey,
        rev: u64,
    },
}

impl From<ComposerChange> for FfiComposerChange {
    fn from(v: ComposerChange) -> Self {
        match v {
            ComposerChange::DraftUpdated { state, rev } => Self::DraftUpdated {
                state: state.into(),
                rev,
            },
            ComposerChange::DraftCleared { key, rev } => Self::DraftCleared {
                key: key.into(),
                rev,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiComposerChangeBatch {
    pub revision: u64,
    pub changes: Vec<FfiComposerChange>,
    pub has_more: bool,
    pub approx_bytes: u64,
}

impl From<ComposerChangeBatch> for FfiComposerChangeBatch {
    fn from(v: ComposerChangeBatch) -> Self {
        Self {
            revision: v.revision,
            changes: v.changes.into_iter().map(Into::into).collect(),
            has_more: v.has_more,
            approx_bytes: v.approx_bytes,
        }
    }
}
