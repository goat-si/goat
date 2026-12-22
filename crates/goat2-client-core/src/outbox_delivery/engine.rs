//! Deterministic idempotent outbox delivery engine core (`M1-E`).
//!
//! Handles enqueueing, idempotency deduplication, migration/tombstone guards, and byte-budgeted
//! change draining. Edit/cancel/retry mutations live in `mutations.rs`; dispatch & socket
//! lifecycle methods live in `dispatch.rs`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::contracts::{CoreContractError, DEFAULT_DRAIN_BATCH_BYTES};
use crate::outbox_delivery::backoff::RetryPolicy;
use crate::outbox_delivery::types::{
    OutboxChange, OutboxChangeBatch, OutboxEnqueueOutcome, OutboxEnqueueRequest, OutboxEntry,
    OutboxWaitReason, estimate_change_bytes, validate_enqueue_request,
};
use crate::outbox_delivery::{
    DEFAULT_IN_FLIGHT_TIMEOUT_MS, MAX_ACKED_REQUEST_LEDGER, MAX_OUTBOX_ENTRIES,
    OutboxDeliveryError, OutboxEntryKind, OutboxEntryStatus,
};

/// Pure deterministic outbox delivery state machine.
#[derive(Debug, Clone)]
pub struct OutboxDeliveryEngine {
    pub(crate) policy: RetryPolicy,
    pub(crate) in_flight_timeout_ms: u64,
    pub(crate) migration_cleanup_complete: bool,
    pub(crate) tombstone_floors: BTreeMap<String, u64>,
    pub(crate) socket_generations: BTreeMap<String, u64>,
    pub(crate) in_flight_started_at_ms: BTreeMap<String, u64>,
    pub(crate) entries: BTreeMap<String, OutboxEntry>,
    pub(crate) request_id_to_entry_id: BTreeMap<String, String>,
    pub(crate) acked_order: VecDeque<(String, String)>,
    pub(crate) acked_request_ids: BTreeMap<String, (String, Option<u64>)>,
    pub(crate) retired_order: VecDeque<String>,
    pub(crate) retired_attempted_request_ids: BTreeSet<String>,
    pub(crate) next_sequence: u64,
    revision: u64,
    durable_version: u64,
    pub(crate) changes: VecDeque<OutboxChange>,
    pub(crate) hold_uncertain_messages: bool,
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
            in_flight_timeout_ms: DEFAULT_IN_FLIGHT_TIMEOUT_MS,
            migration_cleanup_complete: true,
            tombstone_floors: BTreeMap::new(),
            socket_generations: BTreeMap::new(),
            in_flight_started_at_ms: BTreeMap::new(),
            entries: BTreeMap::new(),
            request_id_to_entry_id: BTreeMap::new(),
            acked_order: VecDeque::new(),
            acked_request_ids: BTreeMap::new(),
            retired_order: VecDeque::new(),
            retired_attempted_request_ids: BTreeSet::new(),
            next_sequence: 0,
            revision: 0,
            durable_version: 0,
            changes: VecDeque::new(),
            hold_uncertain_messages: false,
        }
    }

    pub fn with_validated_policy(policy: RetryPolicy) -> Result<Self, OutboxDeliveryError> {
        policy.validate()?;
        Ok(Self::new(policy))
    }

    #[allow(clippy::too_many_arguments)] // reason: internal constructor for validated snapshot restoration
    pub(crate) fn from_restored_parts(
        policy: RetryPolicy,
        migration_cleanup_complete: bool,
        tombstone_floors: BTreeMap<String, u64>,
        entries: BTreeMap<String, OutboxEntry>,
        request_id_to_entry_id: BTreeMap<String, String>,
        acked_order: VecDeque<(String, String)>,
        acked_request_ids: BTreeMap<String, (String, Option<u64>)>,
        retired_order: VecDeque<String>,
        retired_attempted_request_ids: BTreeSet<String>,
        next_sequence: u64,
    ) -> Self {
        Self {
            policy,
            in_flight_timeout_ms: DEFAULT_IN_FLIGHT_TIMEOUT_MS,
            migration_cleanup_complete,
            tombstone_floors,
            socket_generations: BTreeMap::new(),
            in_flight_started_at_ms: BTreeMap::new(),
            entries,
            request_id_to_entry_id,
            acked_order,
            acked_request_ids,
            retired_order,
            retired_attempted_request_ids,
            next_sequence,
            revision: 0,
            durable_version: 0,
            changes: VecDeque::new(),
            hold_uncertain_messages: false,
        }
    }

    /// Monotonic counter incremented on every durable state mutation (including ledger evictions
    /// at capacity), used by persistence wrappers to detect dirty snapshots reliably.
    pub fn durable_version(&self) -> u64 {
        self.durable_version
    }

    pub(crate) fn bump_durable_version(&mut self) {
        self.durable_version = self.durable_version.saturating_add(1);
    }

    pub fn acked_count(&self) -> usize {
        self.acked_request_ids.len()
    }

    pub fn retired_count(&self) -> usize {
        self.retired_attempted_request_ids.len()
    }

    pub fn tombstone_floor(&self, environment_id: &str) -> Option<u64> {
        self.tombstone_floors.get(environment_id).copied()
    }

    pub fn policy(&self) -> RetryPolicy {
        self.policy
    }

    pub fn set_policy(&mut self, policy: RetryPolicy) -> Result<(), OutboxDeliveryError> {
        policy.validate()?;
        self.policy = policy;
        Ok(())
    }

    pub fn in_flight_timeout_ms(&self) -> u64 {
        self.in_flight_timeout_ms
    }

    pub fn set_in_flight_timeout_ms(&mut self, timeout_ms: u64) -> Result<(), OutboxDeliveryError> {
        if timeout_ms == 0 {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::InvalidInput {
                    field: "in_flight_timeout_ms".into(),
                    reason: "in_flight_timeout_ms must be > 0".into(),
                },
            ));
        }
        self.in_flight_timeout_ms = timeout_ms;
        Ok(())
    }

    pub fn is_migration_cleanup_complete(&self) -> bool {
        self.migration_cleanup_complete
    }

    pub fn set_migration_cleanup_complete(&mut self, complete: bool) {
        if self.migration_cleanup_complete != complete {
            self.migration_cleanup_complete = complete;
            self.bump_durable_version();
        }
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
        let prev_floor = self.tombstone_floors.get(&environment_id).copied();
        let effective = prev_floor.map_or(floor_epoch, |prev| prev.max(floor_epoch));
        if prev_floor != Some(effective) {
            self.tombstone_floors
                .insert(environment_id.clone(), effective);
            self.bump_durable_version();
        }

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
            self.in_flight_started_at_ms.remove(&entry_id);
            if let Some(entry) = self.entries.get_mut(&entry_id) {
                entry.status = OutboxEntryStatus::FailedPermanent;
                entry.is_editing = false;
                entry.in_flight_socket_generation = None;
                entry.next_retry_at_ms = None;
                entry.updated_at_ms = now_ms;
                let msg = "offline approval rejected by updated tombstone floor".to_owned();
                entry.last_error = Some(msg.clone());
                entry.wait_reason = Some(OutboxWaitReason::Conflict { message: msg });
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

    /// Look up whether `client_request_id` is already known (active or delivered) for idempotency.
    pub fn lookup_idempotent_status(
        &self,
        client_request_id: &str,
    ) -> Option<(String, OutboxEntryStatus)> {
        if let Some((entry_id, _)) = self.acked_request_ids.get(client_request_id) {
            return Some((entry_id.clone(), OutboxEntryStatus::Delivered));
        }
        let existing_id = self.request_id_to_entry_id.get(client_request_id)?;
        let existing = self.entries.get(existing_id)?;
        Some((existing.entry_id.clone(), existing.status))
    }

    /// Return true ONLY if the exact logical entry `(entry_id, client_request_id, sequence_order)`
    /// was delivered and acknowledged (preventing confusion with later entries reusing an ID).
    pub fn is_exact_entry_delivered(
        &self,
        entry_id: &str,
        client_request_id: &str,
        sequence_order: u64,
    ) -> bool {
        self.acked_request_ids
            .get(client_request_id)
            .is_some_and(|(acked_entry_id, acked_seq)| {
                acked_entry_id == entry_id && *acked_seq == Some(sequence_order)
            })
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

        if self.is_tombstone_rejected(
            &request.environment_id,
            request.kind,
            request.tombstone_epoch,
        ) {
            return Err(OutboxDeliveryError::TombstoneRejected {
                environment_id: request.environment_id,
            });
        }

        if let Some((entry_id, status)) = self.lookup_idempotent_status(&request.client_request_id)
        {
            return Ok(OutboxEnqueueOutcome::DuplicateIgnored {
                entry_id,
                client_request_id: request.client_request_id,
                status,
            });
        }

        if self
            .retired_attempted_request_ids
            .contains(&request.client_request_id)
        {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!(
                    "client_request_id `{}` was already attempted and retired; allocate a fresh id",
                    request.client_request_id
                ),
            }));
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
            lifetime_attempts: 0,
            is_editing: false,
            next_retry_at_ms: None,
            in_flight_socket_generation: None,
            last_error: None,
            wait_reason: None,
            uncertain_cause: None,
            uncertain_checking: false,
            failed_attachment_paths: Vec::new(),
            uploaded_attachments: Vec::new(),
            upload_attempt_count: 0,
            lifetime_upload_attempts: 0,
            sequence_order: self.next_sequence,
            tombstone_epoch: request.tombstone_epoch,
        };

        self.request_id_to_entry_id
            .insert(entry.client_request_id.clone(), entry.entry_id.clone());
        self.entries.insert(entry.entry_id.clone(), entry.clone());
        self.push_updated(entry.clone());

        Ok(OutboxEnqueueOutcome::Enqueued {
            entry: Box::new(entry),
        })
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

    pub(crate) fn is_tombstone_rejected(
        &self,
        environment_id: &str,
        kind: OutboxEntryKind,
        tombstone_epoch: Option<u64>,
    ) -> bool {
        kind == OutboxEntryKind::OfflineApproval
            && self
                .tombstone_floors
                .get(environment_id)
                .is_some_and(|&floor| tombstone_epoch.unwrap_or(0) <= floor)
    }

    pub(crate) fn record_acked_id(
        &mut self,
        client_request_id: String,
        entry_id: String,
        sequence_order: Option<u64>,
    ) {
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
        self.acked_request_ids
            .insert(client_request_id, (entry_id, sequence_order));
        self.bump_durable_version();
    }

    pub(crate) fn record_retired_attempted_id(&mut self, client_request_id: String) {
        if !self
            .retired_attempted_request_ids
            .insert(client_request_id.clone())
        {
            return;
        }
        while self.retired_order.len() >= MAX_ACKED_REQUEST_LEDGER {
            if let Some(evicted) = self.retired_order.pop_front() {
                self.retired_attempted_request_ids.remove(&evicted);
            }
        }
        self.retired_order.push_back(client_request_id);
        self.bump_durable_version();
    }

    pub(crate) fn next_rev(&mut self) -> u64 {
        self.revision = self.revision.saturating_add(1);
        self.bump_durable_version();
        self.revision
    }

    pub(crate) fn push_updated(&mut self, entry: OutboxEntry) {
        let rev = self.next_rev();
        self.changes.push_back(OutboxChange::EntryUpdated {
            entry: Box::new(entry),
            rev,
        });
    }
}
