//! Versioned persistent snapshot export and restart-reconciling import for [`OutboxDeliveryEngine`].

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::{Deserialize, Serialize};

use crate::composer::validate_attachment_path;
use crate::contracts::CoreContractError;
use crate::outbox_delivery::backoff::RetryPolicy;
use crate::outbox_delivery::engine::OutboxDeliveryEngine;
use crate::outbox_delivery::types::{
    OutboxEntry, validate_payload_and_attachments, validate_uploaded_attachment,
    validate_wait_reason,
};
use crate::outbox_delivery::{
    MAX_ACKED_REQUEST_LEDGER, MAX_OUTBOX_ENTRIES, OutboxDeliveryError, OutboxEntryStatus,
    OutboxUncertainCause,
};

/// Current on-disk snapshot schema version for [`OutboxPersistentSnapshot`].
pub const OUTBOX_SNAPSHOT_SCHEMA_VERSION: u32 = 1;

/// One entry in the persisted idempotency acknowledgment ledger.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboxAckedLedgerEntry {
    pub client_request_id: String,
    pub entry_id: String,
    #[serde(default)]
    pub sequence_order: Option<u64>,
}

/// Complete durable state of [`OutboxDeliveryEngine`] serialized across process restarts.
///
/// Ephemeral per-process state (`socket_generations`, transient change-drain queue, and composer
/// edit reservations) is intentionally excluded so a restarted process begins with a clean socket
/// epoch and never leaves entries permanently blocked behind a dead editor or dead socket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboxPersistentSnapshot {
    pub schema_version: u32,
    pub migration_cleanup_complete: bool,
    pub tombstone_floors: BTreeMap<String, u64>,
    pub entries: Vec<OutboxEntry>,
    pub acked_ledger: Vec<OutboxAckedLedgerEntry>,
    pub retired_attempted_request_ids: Vec<String>,
    pub next_sequence: u64,
}

/// Summary of restart reconciliation performed by [`OutboxDeliveryEngine::from_snapshot`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OutboxRestoreReport {
    pub reloaded_entries: usize,
    pub recovered_in_flight: usize,
    pub cleared_edit_reservations: usize,
    /// True when restart reconciliation altered persisted entry state (e.g. `InFlight` -> `RetryScheduled`)
    /// so the caller should persist the reconciled snapshot back to disk.
    pub mutated_on_restore: bool,
}

impl OutboxDeliveryEngine {
    /// Export the engine's durable state in deterministic FIFO order for atomic persistence.
    pub fn to_snapshot(&self) -> OutboxPersistentSnapshot {
        let entries = self.list_entries(None, None);
        let acked_ledger = self
            .acked_order
            .iter()
            .filter_map(|(req_id, entry_id)| {
                let (_, seq) = self.acked_request_ids.get(req_id)?;
                Some(OutboxAckedLedgerEntry {
                    client_request_id: req_id.clone(),
                    entry_id: entry_id.clone(),
                    sequence_order: *seq,
                })
            })
            .collect();
        let retired_attempted_request_ids = self.retired_order.iter().cloned().collect();

        OutboxPersistentSnapshot {
            schema_version: OUTBOX_SNAPSHOT_SCHEMA_VERSION,
            migration_cleanup_complete: self.migration_cleanup_complete,
            tombstone_floors: self.tombstone_floors.clone(),
            entries,
            acked_ledger,
            retired_attempted_request_ids,
            next_sequence: self.next_sequence,
        }
    }

    /// Restore an [`OutboxDeliveryEngine`] from a durable [`OutboxPersistentSnapshot`], enforcing
    /// all structural invariants and reconciling any crash-interrupted `InFlight` or `is_editing`
    /// entries for safe post-restart replay.
    pub fn from_snapshot(
        snapshot: OutboxPersistentSnapshot,
        policy: RetryPolicy,
    ) -> Result<(Self, OutboxRestoreReport), OutboxDeliveryError> {
        policy.validate()?;
        if snapshot.schema_version != OUTBOX_SNAPSHOT_SCHEMA_VERSION {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::InvalidInput {
                    field: "schema_version".into(),
                    reason: format!(
                        "unsupported outbox snapshot schema version {} (expected {OUTBOX_SNAPSHOT_SCHEMA_VERSION})",
                        snapshot.schema_version
                    ),
                },
            ));
        }
        if snapshot.entries.len() > MAX_OUTBOX_ENTRIES {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::CapacityExceeded {
                    resource: "outbox_entries".into(),
                    limit: MAX_OUTBOX_ENTRIES as u64,
                },
            ));
        }
        if snapshot.acked_ledger.len() > MAX_ACKED_REQUEST_LEDGER {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::CapacityExceeded {
                    resource: "outbox_acked_ledger".into(),
                    limit: MAX_ACKED_REQUEST_LEDGER as u64,
                },
            ));
        }
        if snapshot.retired_attempted_request_ids.len() > MAX_ACKED_REQUEST_LEDGER {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::CapacityExceeded {
                    resource: "outbox_retired_request_ids".into(),
                    limit: MAX_ACKED_REQUEST_LEDGER as u64,
                },
            ));
        }

        for env_id in snapshot.tombstone_floors.keys() {
            if env_id.trim().is_empty() {
                return Err(OutboxDeliveryError::Contract(
                    CoreContractError::InvalidInput {
                        field: "tombstone_floors".into(),
                        reason: "environment_id key must not be empty".into(),
                    },
                ));
            }
        }

        let mut acked_order = VecDeque::with_capacity(snapshot.acked_ledger.len());
        let mut acked_request_ids = BTreeMap::new();
        let mut max_seq = snapshot.next_sequence;
        for item in snapshot.acked_ledger {
            if item.client_request_id.trim().is_empty() || item.entry_id.trim().is_empty() {
                return Err(OutboxDeliveryError::Contract(
                    CoreContractError::InvalidInput {
                        field: "acked_ledger".into(),
                        reason: "client_request_id and entry_id must not be empty".into(),
                    },
                ));
            }
            if acked_request_ids.contains_key(&item.client_request_id) {
                return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                    reason: format!(
                        "duplicate client_request_id `{}` in acked_ledger",
                        item.client_request_id
                    ),
                }));
            }
            if let Some(seq) = item.sequence_order {
                max_seq = max_seq.max(seq);
            }
            acked_order.push_back((item.client_request_id.clone(), item.entry_id.clone()));
            acked_request_ids.insert(item.client_request_id, (item.entry_id, item.sequence_order));
        }

        let mut retired_order =
            VecDeque::with_capacity(snapshot.retired_attempted_request_ids.len());
        let mut retired_attempted_request_ids = BTreeSet::new();
        for req_id in snapshot.retired_attempted_request_ids {
            if req_id.trim().is_empty() {
                return Err(OutboxDeliveryError::Contract(
                    CoreContractError::InvalidInput {
                        field: "retired_attempted_request_ids".into(),
                        reason: "client_request_id must not be empty".into(),
                    },
                ));
            }
            if !retired_attempted_request_ids.insert(req_id.clone()) {
                return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                    reason: format!(
                        "duplicate client_request_id `{req_id}` in retired_attempted_request_ids"
                    ),
                }));
            }
            retired_order.push_back(req_id);
        }

        let mut entries = BTreeMap::new();
        let mut request_id_to_entry_id = BTreeMap::new();
        let mut report = OutboxRestoreReport::default();

        for mut entry in snapshot.entries {
            validate_persisted_entry(&entry)?;
            if entries.contains_key(&entry.entry_id) {
                return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                    reason: format!("duplicate entry_id `{}` in outbox snapshot", entry.entry_id),
                }));
            }
            if request_id_to_entry_id.contains_key(&entry.client_request_id)
                || acked_request_ids.contains_key(&entry.client_request_id)
                || retired_attempted_request_ids.contains(&entry.client_request_id)
            {
                return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                    reason: format!(
                        "client_request_id `{}` collides with another active, acked, or retired entry",
                        entry.client_request_id
                    ),
                }));
            }

            if entry.is_editing {
                entry.is_editing = false;
                report.cleared_edit_reservations += 1;
                report.mutated_on_restore = true;
            }

            match entry.status {
                OutboxEntryStatus::InFlight => {
                    entry.in_flight_socket_generation = None;
                    if entry.attempt_count >= policy.max_attempts {
                        entry.status = OutboxEntryStatus::FailedPermanent;
                        entry.next_retry_at_ms = None;
                    } else {
                        entry.status = OutboxEntryStatus::RetryScheduled;
                        entry.next_retry_at_ms = Some(entry.updated_at_ms);
                    }
                    entry.mark_uncertain(OutboxUncertainCause::AppRestarted);
                    report.recovered_in_flight += 1;
                    report.mutated_on_restore = true;
                }
                OutboxEntryStatus::Queued
                | OutboxEntryStatus::RetryScheduled
                | OutboxEntryStatus::FailedPermanent => {
                    if entry.is_delivery_uncertain() && entry.uncertain_cause.is_none() {
                        entry.mark_uncertain(OutboxUncertainCause::ResultUnknown);
                        report.mutated_on_restore = true;
                    }
                    if entry.in_flight_socket_generation.is_some() {
                        entry.in_flight_socket_generation = None;
                        report.mutated_on_restore = true;
                    }
                }
                OutboxEntryStatus::Delivered => {
                    return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                        reason: format!(
                            "active outbox snapshot entry `{}` cannot have status Delivered",
                            entry.entry_id
                        ),
                    }));
                }
            }

            max_seq = max_seq.max(entry.sequence_order);
            request_id_to_entry_id.insert(entry.client_request_id.clone(), entry.entry_id.clone());
            entries.insert(entry.entry_id.clone(), entry);
            report.reloaded_entries += 1;
        }

        let engine = Self::from_restored_parts(
            policy,
            snapshot.migration_cleanup_complete,
            snapshot.tombstone_floors,
            entries,
            request_id_to_entry_id,
            acked_order,
            acked_request_ids,
            retired_order,
            retired_attempted_request_ids,
            max_seq,
        );
        Ok((engine, report))
    }
}

fn validate_persisted_entry(entry: &OutboxEntry) -> Result<(), OutboxDeliveryError> {
    if entry.entry_id.trim().is_empty() {
        return Err(OutboxDeliveryError::Contract(
            CoreContractError::InvalidInput {
                field: "entry_id".into(),
                reason: "entry_id must not be empty".into(),
            },
        ));
    }
    if entry.client_request_id.trim().is_empty() {
        return Err(OutboxDeliveryError::Contract(
            CoreContractError::InvalidInput {
                field: "client_request_id".into(),
                reason: "client_request_id must not be empty".into(),
            },
        ));
    }
    if entry.environment_id.trim().is_empty() {
        return Err(OutboxDeliveryError::Contract(
            CoreContractError::InvalidInput {
                field: "environment_id".into(),
                reason: "environment_id must not be empty".into(),
            },
        ));
    }
    if entry.scope_id.trim().is_empty() {
        return Err(OutboxDeliveryError::Contract(
            CoreContractError::InvalidInput {
                field: "scope_id".into(),
                reason: "scope_id must not be empty".into(),
            },
        ));
    }
    validate_payload_and_attachments(&entry.payload_json, &entry.attachment_paths)?;
    if let Some(ref reason) = entry.wait_reason {
        validate_wait_reason(reason)?;
    }
    let known_paths: BTreeSet<&str> = entry.attachment_paths.iter().map(String::as_str).collect();
    let mut seen_failed = BTreeSet::new();
    for path in &entry.failed_attachment_paths {
        validate_attachment_path(path).map_err(|err| {
            OutboxDeliveryError::Contract(CoreContractError::InvalidInput {
                field: "failed_attachment_paths".into(),
                reason: err.to_string(),
            })
        })?;
        if !known_paths.contains(path.as_str()) {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::InvalidInput {
                    field: "failed_attachment_paths".into(),
                    reason: format!("failed attachment `{path}` is not in attachment_paths"),
                },
            ));
        }
        if !seen_failed.insert(path.as_str()) {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::InvalidInput {
                    field: "failed_attachment_paths".into(),
                    reason: format!("duplicate failed attachment `{path}`"),
                },
            ));
        }
    }
    let mut seen_uploaded = BTreeSet::new();
    for uploaded in &entry.uploaded_attachments {
        validate_uploaded_attachment(uploaded)?;
        if !known_paths.contains(uploaded.local_path.as_str()) {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::InvalidInput {
                    field: "uploaded_attachments".into(),
                    reason: format!(
                        "uploaded attachment `{}` is not in attachment_paths",
                        uploaded.local_path
                    ),
                },
            ));
        }
        if !seen_uploaded.insert(uploaded.local_path.as_str()) {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::InvalidInput {
                    field: "uploaded_attachments".into(),
                    reason: format!("duplicate uploaded attachment `{}`", uploaded.local_path),
                },
            ));
        }
        if seen_failed.contains(uploaded.local_path.as_str()) {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::InvalidInput {
                    field: "uploaded_attachments".into(),
                    reason: format!(
                        "attachment `{}` cannot be both uploaded and failed",
                        uploaded.local_path
                    ),
                },
            ));
        }
    }
    Ok(())
}
