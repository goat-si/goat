//! Deterministic idempotent outbox delivery engine core (`M1-E`).
//!
//! Handles enqueueing, idempotency deduplication, migration/tombstone guards, cancel,
//! edit-before-send, manual retry/replace, and byte-budgeted change draining. Dispatch & socket
//! lifecycle methods live in `dispatch.rs`.

use std::collections::{BTreeMap, VecDeque};

use crate::contracts::{CoreContractError, DEFAULT_DRAIN_BATCH_BYTES};
use crate::outbox_delivery::backoff::RetryPolicy;
use crate::outbox_delivery::types::{
    OutboxChange, OutboxChangeBatch, OutboxEnqueueOutcome, OutboxEnqueueRequest, OutboxEntry,
    estimate_change_bytes, validate_enqueue_request, validate_payload_and_attachments,
};
use crate::outbox_delivery::{
    MAX_ACKED_REQUEST_LEDGER, MAX_OUTBOX_ENTRIES, OutboxDeliveryError, OutboxEntryKind,
    OutboxEntryStatus,
};

/// Pure deterministic outbox delivery state machine.
#[derive(Debug)]
pub struct OutboxDeliveryEngine {
    pub(crate) policy: RetryPolicy,
    pub(crate) migration_cleanup_complete: bool,
    pub(crate) tombstone_floors: BTreeMap<String, u64>,
    pub(crate) socket_generations: BTreeMap<String, u64>,
    pub(crate) entries: BTreeMap<String, OutboxEntry>,
    pub(crate) request_id_to_entry_id: BTreeMap<String, String>,
    pub(crate) acked_order: VecDeque<(String, String)>,
    pub(crate) acked_request_ids: BTreeMap<String, String>,
    next_sequence: u64,
    revision: u64,
    pub(crate) changes: VecDeque<OutboxChange>,
}

impl Default for OutboxDeliveryEngine {
    fn default() -> Self {
        Self::new(RetryPolicy::default())
    }
}

impl OutboxDeliveryEngine {
    pub fn new(policy: RetryPolicy) -> Self {
        Self {
            policy,
            migration_cleanup_complete: true,
            tombstone_floors: BTreeMap::new(),
            socket_generations: BTreeMap::new(),
            entries: BTreeMap::new(),
            request_id_to_entry_id: BTreeMap::new(),
            acked_order: VecDeque::new(),
            acked_request_ids: BTreeMap::new(),
            next_sequence: 0,
            revision: 0,
            changes: VecDeque::new(),
        }
    }

    pub fn with_validated_policy(policy: RetryPolicy) -> Result<Self, OutboxDeliveryError> {
        policy.validate()?;
        Ok(Self::new(policy))
    }

    pub fn policy(&self) -> RetryPolicy {
        self.policy
    }

    pub fn set_policy(&mut self, policy: RetryPolicy) -> Result<(), OutboxDeliveryError> {
        policy.validate()?;
        self.policy = policy;
        Ok(())
    }

    pub fn is_migration_cleanup_complete(&self) -> bool {
        self.migration_cleanup_complete
    }

    pub fn set_migration_cleanup_complete(&mut self, complete: bool) {
        self.migration_cleanup_complete = complete;
    }

    /// Set the offline approval tombstone floor for `environment_id` and fail any active
    /// offline approvals at or below the floor.
    pub fn set_tombstone_floor(
        &mut self,
        environment_id: impl Into<String>,
        floor_epoch: u64,
        now_ms: u64,
    ) -> u32 {
        let environment_id = environment_id.into();
        let effective = self
            .tombstone_floors
            .get(&environment_id)
            .copied()
            .map_or(floor_epoch, |prev| prev.max(floor_epoch));
        self.tombstone_floors
            .insert(environment_id.clone(), effective);

        let rejected_ids: Vec<String> = self
            .entries
            .values()
            .filter(|entry| {
                entry.environment_id == environment_id
                    && entry.kind == OutboxEntryKind::OfflineApproval
                    && entry.status != OutboxEntryStatus::FailedPermanent
                    && entry.status != OutboxEntryStatus::Delivered
                    && entry.tombstone_epoch.unwrap_or(0) <= effective
            })
            .map(|entry| entry.entry_id.clone())
            .collect();

        let mut rejected_count = 0u32;
        for entry_id in rejected_ids {
            if let Some(entry) = self.entries.get_mut(&entry_id) {
                entry.status = OutboxEntryStatus::FailedPermanent;
                entry.in_flight_socket_generation = None;
                entry.next_retry_at_ms = None;
                entry.updated_at_ms = now_ms;
                entry.last_error =
                    Some("offline approval rejected by updated tombstone floor".into());
                let cloned = entry.clone();
                self.push_updated(cloned);
                rejected_count = rejected_count.saturating_add(1);
            }
        }
        rejected_count
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn pending_changes(&self) -> u64 {
        self.changes.len() as u64
    }

    pub fn get_entry(&self, entry_id: &str) -> Option<&OutboxEntry> {
        self.entries.get(entry_id)
    }

    pub fn get_by_client_request_id(&self, client_request_id: &str) -> Option<&OutboxEntry> {
        let entry_id = self.request_id_to_entry_id.get(client_request_id)?;
        self.entries.get(entry_id)
    }

    /// List active entries in deterministic FIFO `sequence_order`.
    pub fn list_entries(
        &self,
        environment_id: Option<&str>,
        scope_id: Option<&str>,
    ) -> Vec<OutboxEntry> {
        let mut out: Vec<OutboxEntry> = self
            .entries
            .values()
            .filter(|entry| {
                environment_id.is_none_or(|env| entry.environment_id == env)
                    && scope_id.is_none_or(|scope| entry.scope_id == scope)
            })
            .cloned()
            .collect();
        out.sort_by_key(|entry| entry.sequence_order);
        out
    }

    /// Enqueue an outbound entry idempotently by `client_request_id`.
    pub fn enqueue(
        &mut self,
        request: OutboxEnqueueRequest,
        now_ms: u64,
    ) -> Result<OutboxEnqueueOutcome, OutboxDeliveryError> {
        if !self.migration_cleanup_complete {
            return Err(OutboxDeliveryError::MigrationCleanupPending);
        }
        validate_enqueue_request(&request)?;

        if request.kind == OutboxEntryKind::OfflineApproval
            && let Some(&floor) = self.tombstone_floors.get(&request.environment_id)
            && request.tombstone_epoch.unwrap_or(0) <= floor
        {
            return Err(OutboxDeliveryError::TombstoneRejected {
                environment_id: request.environment_id,
            });
        }

        if let Some(entry_id) = self.acked_request_ids.get(&request.client_request_id) {
            return Ok(OutboxEnqueueOutcome::DuplicateIgnored {
                entry_id: entry_id.clone(),
                client_request_id: request.client_request_id,
                status: OutboxEntryStatus::Delivered,
            });
        }

        if let Some(existing_id) = self.request_id_to_entry_id.get(&request.client_request_id)
            && let Some(existing) = self.entries.get(existing_id)
        {
            return Ok(OutboxEnqueueOutcome::DuplicateIgnored {
                entry_id: existing.entry_id.clone(),
                client_request_id: existing.client_request_id.clone(),
                status: existing.status,
            });
        }

        if self.entries.contains_key(&request.entry_id) {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!(
                    "outbox entry_id `{}` already exists with a different client_request_id",
                    request.entry_id
                ),
            }));
        }

        if self.entries.len() >= MAX_OUTBOX_ENTRIES {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::CapacityExceeded {
                    resource: "outbox_entries".into(),
                    limit: MAX_OUTBOX_ENTRIES as u64,
                },
            ));
        }

        self.next_sequence = self.next_sequence.saturating_add(1);
        let entry = OutboxEntry {
            entry_id: request.entry_id.clone(),
            client_request_id: request.client_request_id.clone(),
            environment_id: request.environment_id,
            scope_id: request.scope_id,
            kind: request.kind,
            status: OutboxEntryStatus::Queued,
            payload_json: request.payload_json,
            attachment_paths: request.attachment_paths,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            attempt_count: 0,
            next_retry_at_ms: None,
            in_flight_socket_generation: None,
            last_error: None,
            sequence_order: self.next_sequence,
            tombstone_epoch: request.tombstone_epoch,
        };

        self.request_id_to_entry_id
            .insert(entry.client_request_id.clone(), entry.entry_id.clone());
        self.entries.insert(entry.entry_id.clone(), entry.clone());
        self.push_updated(entry.clone());

        Ok(OutboxEnqueueOutcome::Enqueued { entry })
    }

    /// Cancel an entry that is not currently `InFlight`.
    pub fn cancel_entry(
        &mut self,
        entry_id: &str,
        _now_ms: u64,
    ) -> Result<OutboxEntry, OutboxDeliveryError> {
        let Some(current) = self.entries.get(entry_id) else {
            return Err(OutboxDeliveryError::EntryNotFound {
                entry_id: entry_id.to_owned(),
            });
        };
        if current.status == OutboxEntryStatus::InFlight {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!("cannot cancel in-flight outbox entry `{entry_id}`"),
            }));
        }
        let removed =
            self.entries
                .remove(entry_id)
                .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                    entry_id: entry_id.to_owned(),
                })?;
        self.request_id_to_entry_id
            .remove(&removed.client_request_id);

        let rev = self.next_rev();
        self.changes.push_back(OutboxChange::EntryCancelled {
            entry_id: removed.entry_id.clone(),
            client_request_id: removed.client_request_id.clone(),
            environment_id: removed.environment_id.clone(),
            scope_id: removed.scope_id.clone(),
            rev,
        });
        Ok(removed)
    }

    /// Edit an outbox entry strictly before its first send attempt (`Queued` with `attempt_count == 0`).
    pub fn edit_before_send(
        &mut self,
        entry_id: &str,
        new_payload_json: String,
        new_attachment_paths: Vec<String>,
        now_ms: u64,
    ) -> Result<OutboxEntry, OutboxDeliveryError> {
        validate_payload_and_attachments(&new_payload_json, &new_attachment_paths)?;
        let entry =
            self.entries
                .get_mut(entry_id)
                .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                    entry_id: entry_id.to_owned(),
                })?;
        if entry.status != OutboxEntryStatus::Queued || entry.attempt_count > 0 {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!(
                    "outbox entry `{entry_id}` can only be edited while Queued before first send attempt"
                ),
            }));
        }
        entry.payload_json = new_payload_json;
        entry.attachment_paths = new_attachment_paths;
        entry.updated_at_ms = now_ms;
        let snapshot = entry.clone();
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }

    /// Manually retry a `FailedPermanent` entry using the same `client_request_id`.
    pub fn retry_failed_entry(
        &mut self,
        entry_id: &str,
        now_ms: u64,
    ) -> Result<OutboxEntry, OutboxDeliveryError> {
        let entry =
            self.entries
                .get_mut(entry_id)
                .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                    entry_id: entry_id.to_owned(),
                })?;
        if entry.status != OutboxEntryStatus::FailedPermanent {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!("outbox entry `{entry_id}` is not in FailedPermanent state"),
            }));
        }
        entry.status = OutboxEntryStatus::Queued;
        entry.attempt_count = 0;
        entry.next_retry_at_ms = None;
        entry.last_error = None;
        entry.updated_at_ms = now_ms;
        let snapshot = entry.clone();
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }

    /// Replace a `FailedPermanent` entry's payload with a fresh unused `new_client_request_id`.
    pub fn replace_failed_entry(
        &mut self,
        entry_id: &str,
        new_client_request_id: String,
        new_payload_json: String,
        new_attachment_paths: Vec<String>,
        now_ms: u64,
    ) -> Result<OutboxEntry, OutboxDeliveryError> {
        if new_client_request_id.trim().is_empty() {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::InvalidInput {
                    field: "new_client_request_id".into(),
                    reason: "new_client_request_id must not be empty".into(),
                },
            ));
        }
        validate_payload_and_attachments(&new_payload_json, &new_attachment_paths)?;
        if self.acked_request_ids.contains_key(&new_client_request_id)
            || self
                .request_id_to_entry_id
                .contains_key(&new_client_request_id)
        {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!("client_request_id `{new_client_request_id}` is already in use"),
            }));
        }

        let old_req_id = {
            let entry =
                self.entries
                    .get(entry_id)
                    .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                        entry_id: entry_id.to_owned(),
                    })?;
            if entry.status != OutboxEntryStatus::FailedPermanent {
                return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                    reason: format!("outbox entry `{entry_id}` must be FailedPermanent to replace"),
                }));
            }
            entry.client_request_id.clone()
        };

        self.request_id_to_entry_id.remove(&old_req_id);
        self.request_id_to_entry_id
            .insert(new_client_request_id.clone(), entry_id.to_owned());

        let entry =
            self.entries
                .get_mut(entry_id)
                .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                    entry_id: entry_id.to_owned(),
                })?;
        entry.client_request_id = new_client_request_id;
        entry.payload_json = new_payload_json;
        entry.attachment_paths = new_attachment_paths;
        entry.status = OutboxEntryStatus::Queued;
        entry.attempt_count = 0;
        entry.next_retry_at_ms = None;
        entry.last_error = None;
        entry.updated_at_ms = now_ms;
        let snapshot = entry.clone();
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }

    /// Drain queued outbox changes within `byte_budget` (`0` uses [`DEFAULT_DRAIN_BATCH_BYTES`]).
    pub fn drain_changes(&mut self, byte_budget: u64) -> OutboxChangeBatch {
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

        OutboxChangeBatch {
            revision: self.revision,
            changes: out,
            has_more: !self.changes.is_empty(),
            approx_bytes: used,
        }
    }

    pub(crate) fn record_acked_id(&mut self, client_request_id: String, entry_id: String) {
        if self.acked_request_ids.contains_key(&client_request_id) {
            return;
        }
        while self.acked_order.len() >= MAX_ACKED_REQUEST_LEDGER {
            if let Some((evicted_req_id, _)) = self.acked_order.pop_front() {
                self.acked_request_ids.remove(&evicted_req_id);
            }
        }
        self.acked_order
            .push_back((client_request_id.clone(), entry_id.clone()));
        self.acked_request_ids.insert(client_request_id, entry_id);
    }

    pub(crate) fn next_rev(&mut self) -> u64 {
        self.revision = self.revision.saturating_add(1);
        self.revision
    }

    pub(crate) fn push_updated(&mut self, entry: OutboxEntry) {
        let rev = self.next_rev();
        self.changes
            .push_back(OutboxChange::EntryUpdated { entry, rev });
    }
}
