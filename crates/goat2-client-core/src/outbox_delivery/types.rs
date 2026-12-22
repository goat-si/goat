//! Owned data types, validation, and byte-cost helpers for [`crate::outbox_delivery`].

use serde::{Deserialize, Serialize};

use crate::composer::validate_attachment_path;
use crate::contracts::CoreContractError;
use crate::outbox_delivery::{
    OutboxDeliveryError, OutboxEntryKind, OutboxEntryStatus, OutboxUncertainCause,
};

const OUTBOX_CHANGE_OVERHEAD_BYTES: u64 = 128;

/// Typed reason an outbox entry is waiting or requires user retry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OutboxWaitReason {
    /// Device or host link is offline / waiting for reconnection.
    Offline,
    /// Temporary attachment upload failure scheduled for automatic retry.
    UploadRetryScheduled,
    /// One or more attachment uploads failed and exhausted automatic retries; user retry replays upload.
    UploadRetryExhausted,
    /// Requested Plan interaction mode is unavailable on `machine`.
    PlanUnavailable { machine: String },
    /// Transport or process interrupted while `InFlight`; delivery outcome is uncertain until reconciled.
    DeliveryUncertain,
    /// Server rejected or deferred the send with a user-facing reason.
    ServerReason { message: String },
    /// Conflict blocked delivery (e.g. stale state or tombstoned approval).
    Conflict { message: String },
}

/// Durable receipt for one attachment path already uploaded to the host, so replay skips re-uploading it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboxUploadedAttachment {
    pub local_path: String,
    pub remote_attachment_id: String,
    pub uploaded_at_ms: u64,
}

/// Request payload to enqueue an outbound item into [`crate::outbox_delivery::OutboxDeliveryEngine`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboxEnqueueRequest {
    pub entry_id: String,
    pub client_request_id: String,
    pub environment_id: String,
    pub scope_id: String,
    pub kind: OutboxEntryKind,
    pub payload_json: String,
    pub attachment_paths: Vec<String>,
    /// Optional monotonic epoch checked against the environment's offline approval tombstone floor.
    pub tombstone_epoch: Option<u64>,
}

/// Active outbox entry tracked by [`crate::outbox_delivery::OutboxDeliveryEngine`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboxEntry {
    pub entry_id: String,
    pub client_request_id: String,
    pub environment_id: String,
    pub scope_id: String,
    pub kind: OutboxEntryKind,
    pub status: OutboxEntryStatus,
    pub payload_json: String,
    pub attachment_paths: Vec<String>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    pub attempt_count: u32,
    /// Total dispatch attempts across the lifetime of this `client_request_id` (never reset by manual retry).
    pub lifetime_attempts: u32,
    /// True while the composer holds an edit reservation on this queued entry (blocks dispatch).
    pub is_editing: bool,
    pub next_retry_at_ms: Option<u64>,
    pub in_flight_socket_generation: Option<u64>,
    pub last_error: Option<String>,
    /// Typed reason the entry is waiting or requires user action (persisted across restarts).
    #[serde(default)]
    pub wait_reason: Option<OutboxWaitReason>,
    /// Why the last send has an unknown outcome. Read it through
    /// [`crate::outbox_delivery::OutboxDeliveryEngine::list_uncertain`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) uncertain_cause: Option<OutboxUncertainCause>,
    /// A Check of the uncertain send is running. Never survives a restart.
    #[serde(skip)]
    pub(crate) uncertain_checking: bool,
    /// Subset of `attachment_paths` that still need upload replay after an upload failure.
    #[serde(default)]
    pub failed_attachment_paths: Vec<String>,
    /// Durable receipts for attachments already uploaded so retry replays only failed attachments.
    #[serde(default)]
    pub uploaded_attachments: Vec<OutboxUploadedAttachment>,
    /// Upload attempts in the current retry cycle (reset on manual retry).
    #[serde(default)]
    pub upload_attempt_count: u32,
    /// Cumulative upload attempts across the lifetime of this `client_request_id`.
    #[serde(default)]
    pub lifetime_upload_attempts: u32,
    pub sequence_order: u64,
    pub tombstone_epoch: Option<u64>,
}

/// Outcome of an idempotent enqueue call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum OutboxEnqueueOutcome {
    Enqueued {
        entry: Box<OutboxEntry>,
    },
    DuplicateIgnored {
        entry_id: String,
        client_request_id: String,
        status: OutboxEntryStatus,
    },
}

/// Incremental change emitted by [`crate::outbox_delivery::OutboxDeliveryEngine`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OutboxChange {
    EntryUpdated {
        entry: Box<OutboxEntry>,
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

/// Byte-budgeted change batch returned by [`crate::outbox_delivery::OutboxDeliveryEngine::drain_changes`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboxChangeBatch {
    pub revision: u64,
    pub changes: Vec<OutboxChange>,
    pub has_more: bool,
    pub approx_bytes: u64,
}

pub(crate) fn validate_enqueue_request(
    request: &OutboxEnqueueRequest,
) -> Result<(), OutboxDeliveryError> {
    if request.entry_id.trim().is_empty() {
        return Err(OutboxDeliveryError::Contract(
            CoreContractError::InvalidInput {
                field: "entry_id".into(),
                reason: "entry_id must not be empty".into(),
            },
        ));
    }
    if request.client_request_id.trim().is_empty() {
        return Err(OutboxDeliveryError::Contract(
            CoreContractError::InvalidInput {
                field: "client_request_id".into(),
                reason: "client_request_id must not be empty".into(),
            },
        ));
    }
    if request.environment_id.trim().is_empty() {
        return Err(OutboxDeliveryError::Contract(
            CoreContractError::InvalidInput {
                field: "environment_id".into(),
                reason: "environment_id must not be empty".into(),
            },
        ));
    }
    if request.scope_id.trim().is_empty() {
        return Err(OutboxDeliveryError::Contract(
            CoreContractError::InvalidInput {
                field: "scope_id".into(),
                reason: "scope_id must not be empty".into(),
            },
        ));
    }
    validate_payload_and_attachments(&request.payload_json, &request.attachment_paths)
}

pub(crate) fn validate_payload_and_attachments(
    payload_json: &str,
    attachment_paths: &[String],
) -> Result<(), OutboxDeliveryError> {
    if payload_json.trim().is_empty() {
        return Err(OutboxDeliveryError::Contract(
            CoreContractError::InvalidJson {
                context: "outbox.payload_json".into(),
                reason: "payload_json must not be empty".into(),
            },
        ));
    }
    serde_json::from_str::<serde_json::Value>(payload_json).map_err(|err| {
        OutboxDeliveryError::Contract(CoreContractError::InvalidJson {
            context: "outbox.payload_json".into(),
            reason: err.to_string(),
        })
    })?;
    for path in attachment_paths {
        validate_attachment_path(path).map_err(|err| {
            OutboxDeliveryError::Contract(CoreContractError::InvalidInput {
                field: "attachment_paths".into(),
                reason: err.to_string(),
            })
        })?;
    }
    Ok(())
}

pub(crate) fn validate_wait_reason(reason: &OutboxWaitReason) -> Result<(), OutboxDeliveryError> {
    match reason {
        OutboxWaitReason::Offline
        | OutboxWaitReason::UploadRetryScheduled
        | OutboxWaitReason::UploadRetryExhausted
        | OutboxWaitReason::DeliveryUncertain => Ok(()),
        OutboxWaitReason::PlanUnavailable { machine } => {
            if machine.trim().is_empty() {
                return Err(OutboxDeliveryError::Contract(
                    CoreContractError::InvalidInput {
                        field: "wait_reason.machine".into(),
                        reason: "machine must not be empty".into(),
                    },
                ));
            }
            Ok(())
        }
        OutboxWaitReason::ServerReason { message } | OutboxWaitReason::Conflict { message } => {
            if message.trim().is_empty() {
                return Err(OutboxDeliveryError::Contract(
                    CoreContractError::InvalidInput {
                        field: "wait_reason.message".into(),
                        reason: "message must not be empty".into(),
                    },
                ));
            }
            Ok(())
        }
    }
}

pub(crate) fn validate_uploaded_attachment(
    attachment: &OutboxUploadedAttachment,
) -> Result<(), OutboxDeliveryError> {
    validate_attachment_path(&attachment.local_path).map_err(|err| {
        OutboxDeliveryError::Contract(CoreContractError::InvalidInput {
            field: "uploaded_attachments.local_path".into(),
            reason: err.to_string(),
        })
    })?;
    if attachment.remote_attachment_id.trim().is_empty() {
        return Err(OutboxDeliveryError::Contract(
            CoreContractError::InvalidInput {
                field: "uploaded_attachments.remote_attachment_id".into(),
                reason: "remote_attachment_id must not be empty".into(),
            },
        ));
    }
    Ok(())
}

pub(crate) fn estimate_change_bytes(change: &OutboxChange) -> u64 {
    let payload = match change {
        OutboxChange::EntryUpdated { entry, .. } => {
            let att: usize = entry.attachment_paths.iter().map(String::len).sum();
            let failed_att: usize = entry.failed_attachment_paths.iter().map(String::len).sum();
            let uploaded_att: usize = entry
                .uploaded_attachments
                .iter()
                .map(|a| a.local_path.len() + a.remote_attachment_id.len() + 16)
                .sum();
            let wait_len = match &entry.wait_reason {
                None => 0,
                Some(
                    OutboxWaitReason::Offline
                    | OutboxWaitReason::UploadRetryScheduled
                    | OutboxWaitReason::UploadRetryExhausted
                    | OutboxWaitReason::DeliveryUncertain,
                ) => 24,
                Some(OutboxWaitReason::PlanUnavailable { machine }) => 24 + machine.len(),
                Some(
                    OutboxWaitReason::ServerReason { message }
                    | OutboxWaitReason::Conflict { message },
                ) => 24 + message.len(),
            };
            let err_len = entry.last_error.as_ref().map_or(0, String::len);
            (entry.entry_id.len()
                + entry.client_request_id.len()
                + entry.environment_id.len()
                + entry.scope_id.len()
                + entry.payload_json.len()
                + att
                + failed_att
                + uploaded_att
                + wait_len
                + err_len) as u64
        }
        OutboxChange::EntryDelivered {
            entry_id,
            client_request_id,
            environment_id,
            scope_id,
            ..
        }
        | OutboxChange::EntryCancelled {
            entry_id,
            client_request_id,
            environment_id,
            scope_id,
            ..
        } => {
            (entry_id.len() + client_request_id.len() + environment_id.len() + scope_id.len())
                as u64
        }
    };
    OUTBOX_CHANGE_OVERHEAD_BYTES.saturating_add(payload)
}
