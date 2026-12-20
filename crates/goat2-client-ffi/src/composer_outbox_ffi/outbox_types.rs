//! Flat UniFFI outbox DTOs, errors, and wake signals for `composer_outbox_ffi`.

use goat2_client_core::composer::ComposerError;
use goat2_client_core::contracts::CoreContractError;
use goat2_client_core::outbox_delivery::{
    OutboxChange, OutboxChangeBatch, OutboxDeliveryError, OutboxEnqueueOutcome,
    OutboxEnqueueRequest, OutboxEntry, OutboxEntryKind, OutboxEntryStatus,
    OutboxUploadedAttachment, OutboxWaitReason, RetryPolicy,
};

/// Error surface exported across UniFFI for outbox delivery and atomic draft-submission calls.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiOutboxError {
    #[error("outbox entry `{entry_id}` was not found")]
    EntryNotFound { entry_id: String },
    #[error("outbox dispatch blocked until cutover migration cleanup completes")]
    MigrationCleanupPending,
    #[error("offline approval tombstone floor rejected replay for `{environment_id}`")]
    TombstoneRejected { environment_id: String },
    #[error("invalid input for `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error("invalid JSON in {context}: {reason}")]
    InvalidJson { context: String, reason: String },
    #[error("state conflict: {reason}")]
    Conflict { reason: String },
    #[error("capacity exceeded for {resource} (limit {limit})")]
    CapacityExceeded { resource: String, limit: u64 },
    #[error("composer/outbox engine lock poisoned")]
    Poisoned,
    #[error("outbox persistence error: {reason}")]
    Persistence { reason: String },
    #[error("internal outbox error: {reason}")]
    Internal { reason: String },
}

impl From<OutboxDeliveryError> for FfiOutboxError {
    fn from(err: OutboxDeliveryError) -> Self {
        match err {
            OutboxDeliveryError::EntryNotFound { entry_id } => Self::EntryNotFound { entry_id },
            OutboxDeliveryError::MigrationCleanupPending => Self::MigrationCleanupPending,
            OutboxDeliveryError::TombstoneRejected { environment_id } => {
                Self::TombstoneRejected { environment_id }
            }
            OutboxDeliveryError::Contract(contract) => match contract {
                CoreContractError::InvalidInput { field, reason } => {
                    Self::InvalidInput { field, reason }
                }
                CoreContractError::InvalidJson { context, reason } => {
                    Self::InvalidJson { context, reason }
                }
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

impl From<ComposerError> for FfiOutboxError {
    fn from(err: ComposerError) -> Self {
        match err {
            ComposerError::InvalidDraft { field, reason } => Self::InvalidInput { field, reason },
            ComposerError::InvalidAttachmentPath { reason } => Self::InvalidInput {
                field: "attachment_paths".into(),
                reason,
            },
            ComposerError::Contract(contract) => match contract {
                CoreContractError::InvalidInput { field, reason } => {
                    Self::InvalidInput { field, reason }
                }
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

/// One-shot wake signal emitted to Swift/Kotlin when composer or outbox queues have pending changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiComposerOutboxWakeSignal {
    pub composer_revision: u64,
    pub composer_pending_changes: u64,
    pub outbox_revision: u64,
    pub outbox_pending_changes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiOutboxEntryKind {
    ThreadMessage,
    BotMessage,
    TriageAction,
    OfflineApproval,
}

impl From<OutboxEntryKind> for FfiOutboxEntryKind {
    fn from(v: OutboxEntryKind) -> Self {
        match v {
            OutboxEntryKind::ThreadMessage => Self::ThreadMessage,
            OutboxEntryKind::BotMessage => Self::BotMessage,
            OutboxEntryKind::TriageAction => Self::TriageAction,
            OutboxEntryKind::OfflineApproval => Self::OfflineApproval,
        }
    }
}

impl From<FfiOutboxEntryKind> for OutboxEntryKind {
    fn from(v: FfiOutboxEntryKind) -> Self {
        match v {
            FfiOutboxEntryKind::ThreadMessage => Self::ThreadMessage,
            FfiOutboxEntryKind::BotMessage => Self::BotMessage,
            FfiOutboxEntryKind::TriageAction => Self::TriageAction,
            FfiOutboxEntryKind::OfflineApproval => Self::OfflineApproval,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiOutboxEntryStatus {
    Queued,
    InFlight,
    RetryScheduled,
    FailedPermanent,
    Delivered,
}

impl From<OutboxEntryStatus> for FfiOutboxEntryStatus {
    fn from(v: OutboxEntryStatus) -> Self {
        match v {
            OutboxEntryStatus::Queued => Self::Queued,
            OutboxEntryStatus::InFlight => Self::InFlight,
            OutboxEntryStatus::RetryScheduled => Self::RetryScheduled,
            OutboxEntryStatus::FailedPermanent => Self::FailedPermanent,
            OutboxEntryStatus::Delivered => Self::Delivered,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiOutboxRetryPolicy {
    pub base_delay_ms: u64,
    pub max_delay_ms: u64,
    pub max_attempts: u32,
    pub jitter_basis_points: u16,
}

impl From<RetryPolicy> for FfiOutboxRetryPolicy {
    fn from(v: RetryPolicy) -> Self {
        Self {
            base_delay_ms: v.base_delay_ms,
            max_delay_ms: v.max_delay_ms,
            max_attempts: v.max_attempts,
            jitter_basis_points: v.jitter_basis_points,
        }
    }
}

impl From<FfiOutboxRetryPolicy> for RetryPolicy {
    fn from(v: FfiOutboxRetryPolicy) -> Self {
        Self {
            base_delay_ms: v.base_delay_ms,
            max_delay_ms: v.max_delay_ms,
            max_attempts: v.max_attempts,
            jitter_basis_points: v.jitter_basis_points,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOutboxEnqueueRequest {
    pub entry_id: String,
    pub client_request_id: String,
    pub environment_id: String,
    pub scope_id: String,
    pub kind: FfiOutboxEntryKind,
    pub payload_json: String,
    pub attachment_paths: Vec<String>,
    pub tombstone_epoch: Option<u64>,
}

impl From<FfiOutboxEnqueueRequest> for OutboxEnqueueRequest {
    fn from(v: FfiOutboxEnqueueRequest) -> Self {
        Self {
            entry_id: v.entry_id,
            client_request_id: v.client_request_id,
            environment_id: v.environment_id,
            scope_id: v.scope_id,
            kind: v.kind.into(),
            payload_json: v.payload_json,
            attachment_paths: v.attachment_paths,
            tombstone_epoch: v.tombstone_epoch,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiOutboxWaitReason {
    Offline,
    UploadRetryScheduled,
    UploadRetryExhausted,
    PlanUnavailable { machine: String },
    DeliveryUncertain,
    ServerReason { message: String },
    Conflict { message: String },
}

impl From<OutboxWaitReason> for FfiOutboxWaitReason {
    fn from(v: OutboxWaitReason) -> Self {
        match v {
            OutboxWaitReason::Offline => Self::Offline,
            OutboxWaitReason::UploadRetryScheduled => Self::UploadRetryScheduled,
            OutboxWaitReason::UploadRetryExhausted => Self::UploadRetryExhausted,
            OutboxWaitReason::PlanUnavailable { machine } => Self::PlanUnavailable { machine },
            OutboxWaitReason::DeliveryUncertain => Self::DeliveryUncertain,
            OutboxWaitReason::ServerReason { message } => Self::ServerReason { message },
            OutboxWaitReason::Conflict { message } => Self::Conflict { message },
        }
    }
}

impl From<FfiOutboxWaitReason> for OutboxWaitReason {
    fn from(v: FfiOutboxWaitReason) -> Self {
        match v {
            FfiOutboxWaitReason::Offline => Self::Offline,
            FfiOutboxWaitReason::UploadRetryScheduled => Self::UploadRetryScheduled,
            FfiOutboxWaitReason::UploadRetryExhausted => Self::UploadRetryExhausted,
            FfiOutboxWaitReason::PlanUnavailable { machine } => Self::PlanUnavailable { machine },
            FfiOutboxWaitReason::DeliveryUncertain => Self::DeliveryUncertain,
            FfiOutboxWaitReason::ServerReason { message } => Self::ServerReason { message },
            FfiOutboxWaitReason::Conflict { message } => Self::Conflict { message },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOutboxUploadedAttachment {
    pub local_path: String,
    pub remote_attachment_id: String,
    pub uploaded_at_ms: u64,
}

impl From<OutboxUploadedAttachment> for FfiOutboxUploadedAttachment {
    fn from(v: OutboxUploadedAttachment) -> Self {
        Self {
            local_path: v.local_path,
            remote_attachment_id: v.remote_attachment_id,
            uploaded_at_ms: v.uploaded_at_ms,
        }
    }
}

impl From<FfiOutboxUploadedAttachment> for OutboxUploadedAttachment {
    fn from(v: FfiOutboxUploadedAttachment) -> Self {
        Self {
            local_path: v.local_path,
            remote_attachment_id: v.remote_attachment_id,
            uploaded_at_ms: v.uploaded_at_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOutboxEntry {
    pub entry_id: String,
    pub client_request_id: String,
    pub environment_id: String,
    pub scope_id: String,
    pub kind: FfiOutboxEntryKind,
    pub status: FfiOutboxEntryStatus,
    pub payload_json: String,
    pub attachment_paths: Vec<String>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    pub attempt_count: u32,
    pub lifetime_attempts: u32,
    pub is_editing: bool,
    pub next_retry_at_ms: Option<u64>,
    pub in_flight_socket_generation: Option<u64>,
    pub last_error: Option<String>,
    pub wait_reason: Option<FfiOutboxWaitReason>,
    pub failed_attachment_paths: Vec<String>,
    pub uploaded_attachments: Vec<FfiOutboxUploadedAttachment>,
    pub upload_attempt_count: u32,
    pub lifetime_upload_attempts: u32,
    pub sequence_order: u64,
    pub tombstone_epoch: Option<u64>,
}

impl From<OutboxEntry> for FfiOutboxEntry {
    fn from(v: OutboxEntry) -> Self {
        Self {
            entry_id: v.entry_id,
            client_request_id: v.client_request_id,
            environment_id: v.environment_id,
            scope_id: v.scope_id,
            kind: v.kind.into(),
            status: v.status.into(),
            payload_json: v.payload_json,
            attachment_paths: v.attachment_paths,
            created_at_ms: v.created_at_ms,
            updated_at_ms: v.updated_at_ms,
            attempt_count: v.attempt_count,
            lifetime_attempts: v.lifetime_attempts,
            is_editing: v.is_editing,
            next_retry_at_ms: v.next_retry_at_ms,
            in_flight_socket_generation: v.in_flight_socket_generation,
            last_error: v.last_error,
            wait_reason: v.wait_reason.map(Into::into),
            failed_attachment_paths: v.failed_attachment_paths,
            uploaded_attachments: v.uploaded_attachments.into_iter().map(Into::into).collect(),
            upload_attempt_count: v.upload_attempt_count,
            lifetime_upload_attempts: v.lifetime_upload_attempts,
            sequence_order: v.sequence_order,
            tombstone_epoch: v.tombstone_epoch,
        }
    }
}

#[allow(clippy::large_enum_variant)] // reason: UniFFI enum variants cannot hold Box<T> across FFI
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiOutboxEnqueueOutcome {
    Enqueued {
        entry: FfiOutboxEntry,
    },
    DuplicateIgnored {
        entry_id: String,
        client_request_id: String,
        status: FfiOutboxEntryStatus,
    },
}

impl From<OutboxEnqueueOutcome> for FfiOutboxEnqueueOutcome {
    fn from(v: OutboxEnqueueOutcome) -> Self {
        match v {
            OutboxEnqueueOutcome::Enqueued { entry } => Self::Enqueued {
                entry: (*entry).into(),
            },
            OutboxEnqueueOutcome::DuplicateIgnored {
                entry_id,
                client_request_id,
                status,
            } => Self::DuplicateIgnored {
                entry_id,
                client_request_id,
                status: status.into(),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSubmitDraftOutcome {
    pub enqueue_outcome: FfiOutboxEnqueueOutcome,
    pub draft_cleared: bool,
}

#[allow(clippy::large_enum_variant)] // reason: UniFFI enum variants cannot hold Box<T> across FFI
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiOutboxChange {
    EntryUpdated {
        entry: FfiOutboxEntry,
        rev: u64,
    },
    EntryDelivered {
        entry_id: String,
        client_request_id: String,
        environment_id: String,
        scope_id: String,
        rev: u64,
    },
    EntryCancelled {
        entry_id: String,
        client_request_id: String,
        environment_id: String,
        scope_id: String,
        rev: u64,
    },
}

impl From<OutboxChange> for FfiOutboxChange {
    fn from(v: OutboxChange) -> Self {
        match v {
            OutboxChange::EntryUpdated { entry, rev } => Self::EntryUpdated {
                entry: (*entry).into(),
                rev,
            },
            OutboxChange::EntryDelivered {
                entry_id,
                client_request_id,
                environment_id,
                scope_id,
                rev,
            } => Self::EntryDelivered {
                entry_id,
                client_request_id,
                environment_id,
                scope_id,
                rev,
            },
            OutboxChange::EntryCancelled {
                entry_id,
                client_request_id,
                environment_id,
                scope_id,
                rev,
            } => Self::EntryCancelled {
                entry_id,
                client_request_id,
                environment_id,
                scope_id,
                rev,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOutboxChangeBatch {
    pub revision: u64,
    pub changes: Vec<FfiOutboxChange>,
    pub has_more: bool,
    pub approx_bytes: u64,
}

impl From<OutboxChangeBatch> for FfiOutboxChangeBatch {
    fn from(v: OutboxChangeBatch) -> Self {
        Self {
            revision: v.revision,
            changes: v.changes.into_iter().map(Into::into).collect(),
            has_more: v.has_more,
            approx_bytes: v.approx_bytes,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiComposerOutboxHandleStats {
    pub listener_failures: u64,
    pub draft_count: u32,
    pub outbox_entry_count: u32,
    pub composer_pending_changes: u64,
    pub outbox_pending_changes: u64,
}
