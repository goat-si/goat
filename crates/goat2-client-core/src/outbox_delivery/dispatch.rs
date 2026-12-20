//! Per-thread FIFO dispatch, socket-generation reconnect reconciliation, ack, and retry transitions
//! for [`OutboxDeliveryEngine`].

use std::collections::{BTreeMap, BTreeSet};

use crate::composer::validate_attachment_path;
use crate::contracts::CoreContractError;
use crate::outbox_delivery::engine::OutboxDeliveryEngine;
use crate::outbox_delivery::types::{
    OutboxChange, OutboxEntry, OutboxUploadedAttachment, OutboxWaitReason,
    validate_uploaded_attachment, validate_wait_reason,
};
use crate::outbox_delivery::{
    OutboxDeliveryError, OutboxEntryStatus, UPLOAD_RETRY_EXHAUSTED_MESSAGE,
};

impl OutboxDeliveryEngine {
    /// Select ready head-of-line entries for `environment_id` under strict per-thread FIFO
    /// ordering and transition them to `InFlight` stamped with `socket_generation`.
    ///
    /// Skips entries reserved for editing (`is_editing`) and fails any offline approvals that
    /// violate the environment's tombstone floor as defense-in-depth.
    pub fn take_ready_for_dispatch(
        &mut self,
        environment_id: &str,
        socket_generation: u64,
        now_ms: u64,
        max_entries: usize,
    ) -> Result<Vec<OutboxEntry>, OutboxDeliveryError> {
        if !self.migration_cleanup_complete {
            return Err(OutboxDeliveryError::MigrationCleanupPending);
        }
        if environment_id.trim().is_empty() {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::InvalidInput {
                    field: "environment_id".into(),
                    reason: "environment_id must not be empty".into(),
                },
            ));
        }
        if socket_generation == 0 {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::InvalidInput {
                    field: "socket_generation".into(),
                    reason: "socket_generation must be > 0".into(),
                },
            ));
        }
        if max_entries == 0 {
            return Ok(Vec::new());
        }

        if let Some(&known_gen) = self.socket_generations.get(environment_id)
            && socket_generation < known_gen
        {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!(
                    "stale socket_generation {socket_generation} < current {known_gen}"
                ),
            }));
        }
        self.socket_generations
            .insert(environment_id.to_owned(), socket_generation);

        // Reconcile older-generation and lease-expired (`in_flight_timeout_ms`) `InFlight` entries
        // for this environment before head-of-line selection so wedged sends recover automatically.
        let mut stale_in_flight: Vec<(String, u64, &'static str)> = self
            .entries
            .values()
            .filter_map(|entry| {
                if entry.environment_id != environment_id
                    || entry.status != OutboxEntryStatus::InFlight
                {
                    return None;
                }
                if entry
                    .in_flight_socket_generation
                    .is_none_or(|generation| generation < socket_generation)
                {
                    return Some((
                        entry.entry_id.clone(),
                        entry.sequence_order,
                        "socket generation advanced before delivery ack",
                    ));
                }
                let started_at = self
                    .in_flight_started_at_ms
                    .get(&entry.entry_id)
                    .copied()
                    .unwrap_or(entry.updated_at_ms);
                if now_ms.saturating_sub(started_at) >= self.in_flight_timeout_ms {
                    return Some((
                        entry.entry_id.clone(),
                        entry.sequence_order,
                        "in-flight delivery lease expired before ack",
                    ));
                }
                None
            })
            .collect();
        stale_in_flight.sort_by_key(|(_, seq, _)| *seq);

        for (entry_id, _, reason_msg) in stale_in_flight {
            self.in_flight_started_at_ms.remove(&entry_id);
            if let Some(entry) = self.entries.get_mut(&entry_id) {
                entry.in_flight_socket_generation = None;
                entry.updated_at_ms = now_ms;
                entry.wait_reason = Some(OutboxWaitReason::DeliveryUncertain);
                if entry.attempt_count >= self.policy.max_attempts {
                    entry.status = OutboxEntryStatus::FailedPermanent;
                    entry.next_retry_at_ms = None;
                    entry.last_error = Some(format!(
                        "{reason_msg} after max delivery attempts exhausted"
                    ));
                } else {
                    entry.status = OutboxEntryStatus::RetryScheduled;
                    entry.next_retry_at_ms = Some(now_ms);
                    entry.last_error = Some(reason_msg.into());
                }
                let snapshot = entry.clone();
                self.push_updated(snapshot);
            }
        }

        let mut ordered: Vec<(String, u64, String)> = self
            .entries
            .values()
            .filter(|e| e.environment_id == environment_id)
            .map(|e| (e.entry_id.clone(), e.sequence_order, e.scope_id.clone()))
            .collect();
        ordered.sort_by_key(|(_, seq, _)| *seq);

        let mut seen_scopes: BTreeSet<String> = BTreeSet::new();
        let mut selected_ids: Vec<String> = Vec::new();
        let mut tombstoned_ids: Vec<String> = Vec::new();
        for (entry_id, _, scope_id) in ordered {
            if !seen_scopes.insert(scope_id) {
                continue;
            }
            if let Some(entry) = self.entries.get(&entry_id) {
                if self.is_tombstone_rejected(
                    &entry.environment_id,
                    entry.kind,
                    entry.tombstone_epoch,
                ) {
                    if entry.status != OutboxEntryStatus::FailedPermanent {
                        tombstoned_ids.push(entry_id);
                    }
                    continue;
                }
                if entry.is_editing {
                    continue;
                }
                let is_ready = match entry.status {
                    OutboxEntryStatus::Queued => true,
                    OutboxEntryStatus::RetryScheduled => {
                        entry.next_retry_at_ms.is_none_or(|at| at <= now_ms)
                    }
                    OutboxEntryStatus::InFlight
                    | OutboxEntryStatus::FailedPermanent
                    | OutboxEntryStatus::Delivered => false,
                };
                if is_ready {
                    selected_ids.push(entry_id);
                    if selected_ids.len() >= max_entries {
                        break;
                    }
                }
            }
        }

        for entry_id in tombstoned_ids {
            self.in_flight_started_at_ms.remove(&entry_id);
            if let Some(entry) = self.entries.get_mut(&entry_id) {
                entry.status = OutboxEntryStatus::FailedPermanent;
                entry.is_editing = false;
                entry.in_flight_socket_generation = None;
                entry.next_retry_at_ms = None;
                entry.updated_at_ms = now_ms;
                let msg = "offline approval rejected by tombstone floor at dispatch".to_owned();
                entry.last_error = Some(msg.clone());
                entry.wait_reason = Some(OutboxWaitReason::Conflict { message: msg });
                let snapshot = entry.clone();
                self.push_updated(snapshot);
            }
        }

        let mut dispatched = Vec::with_capacity(selected_ids.len());
        for entry_id in selected_ids {
            if let Some(entry) = self.entries.get_mut(&entry_id) {
                entry.status = OutboxEntryStatus::InFlight;
                entry.attempt_count = entry.attempt_count.saturating_add(1);
                entry.lifetime_attempts = entry.lifetime_attempts.saturating_add(1);
                entry.in_flight_socket_generation = Some(socket_generation);
                entry.next_retry_at_ms = None;
                entry.wait_reason = None;
                entry.updated_at_ms = now_ms;
                self.in_flight_started_at_ms.insert(entry_id, now_ms);
                let snapshot = entry.clone();
                self.push_updated(snapshot.clone());
                dispatched.push(snapshot);
            }
        }
        Ok(dispatched)
    }

    /// Reconcile in-flight entries when `environment_id`'s socket disconnects on `socket_generation`,
    /// moving `InFlight` entries from `<= socket_generation` to `RetryScheduled` (or
    /// `FailedPermanent` if `max_attempts` was already exhausted).
    ///
    /// Stale disconnect callbacks (`socket_generation < current_known_gen`) are safely ignored
    /// without regressing `socket_generations` or disturbing newer-generation in-flight entries.
    pub fn on_socket_disconnected(
        &mut self,
        environment_id: &str,
        socket_generation: u64,
        now_ms: u64,
    ) -> Result<Vec<OutboxEntry>, OutboxDeliveryError> {
        if environment_id.trim().is_empty() {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::InvalidInput {
                    field: "environment_id".into(),
                    reason: "environment_id must not be empty".into(),
                },
            ));
        }
        if socket_generation == 0 {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::InvalidInput {
                    field: "socket_generation".into(),
                    reason: "socket_generation must be > 0".into(),
                },
            ));
        }
        if let Some(&prev_gen) = self.socket_generations.get(environment_id)
            && socket_generation < prev_gen
        {
            return Ok(Vec::new());
        }
        self.socket_generations
            .insert(environment_id.to_owned(), socket_generation);

        let mut affected: Vec<(String, u64)> = self
            .entries
            .values()
            .filter(|entry| {
                entry.environment_id == environment_id
                    && entry.status == OutboxEntryStatus::InFlight
                    && entry
                        .in_flight_socket_generation
                        .is_none_or(|generation| generation <= socket_generation)
            })
            .map(|entry| (entry.entry_id.clone(), entry.sequence_order))
            .collect();
        affected.sort_by_key(|(_, seq)| *seq);

        let mut reconciled = Vec::with_capacity(affected.len());
        for (entry_id, _) in affected {
            self.in_flight_started_at_ms.remove(&entry_id);
            if let Some(entry) = self.entries.get_mut(&entry_id) {
                entry.in_flight_socket_generation = None;
                entry.updated_at_ms = now_ms;
                entry.wait_reason = Some(OutboxWaitReason::DeliveryUncertain);
                if entry.attempt_count >= self.policy.max_attempts {
                    entry.status = OutboxEntryStatus::FailedPermanent;
                    entry.next_retry_at_ms = None;
                    entry.last_error =
                        Some("socket disconnected after max delivery attempts exhausted".into());
                } else {
                    entry.status = OutboxEntryStatus::RetryScheduled;
                    entry.next_retry_at_ms = Some(now_ms);
                    entry.last_error = Some("socket disconnected before delivery ack".into());
                }
                let snapshot = entry.clone();
                self.push_updated(snapshot.clone());
                reconciled.push(snapshot);
            }
        }
        Ok(reconciled)
    }

    /// Requeue an `InFlight` entry on `socket_generation` whose in-flight RPC/send was locally
    /// cancelled, moving it to `RetryScheduled` (ready at `now_ms`) with
    /// [`OutboxWaitReason::DeliveryUncertain`], or `FailedPermanent` if `max_attempts` is exhausted.
    ///
    /// Stale calls (entry no longer `InFlight`, mismatched `socket_generation`, or generation older
    /// than the environment's active generation) are ignored idempotently and return the current entry.
    pub fn requeue_cancelled_in_flight(
        &mut self,
        client_request_id: &str,
        socket_generation: u64,
        now_ms: u64,
    ) -> Result<OutboxEntry, OutboxDeliveryError> {
        let entry_id = self
            .request_id_to_entry_id
            .get(client_request_id)
            .cloned()
            .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                entry_id: client_request_id.to_owned(),
            })?;
        let policy = self.policy;
        let active_gen = self
            .entries
            .get(&entry_id)
            .and_then(|e| self.socket_generations.get(&e.environment_id).copied());
        let entry =
            self.entries
                .get_mut(&entry_id)
                .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                    entry_id: entry_id.clone(),
                })?;

        if entry.status != OutboxEntryStatus::InFlight
            || entry.in_flight_socket_generation != Some(socket_generation)
            || active_gen.is_some_and(|current| socket_generation < current)
        {
            return Ok(entry.clone());
        }

        entry.in_flight_socket_generation = None;
        entry.updated_at_ms = now_ms;
        entry.wait_reason = Some(OutboxWaitReason::DeliveryUncertain);
        if entry.attempt_count >= policy.max_attempts {
            entry.status = OutboxEntryStatus::FailedPermanent;
            entry.next_retry_at_ms = None;
            entry.last_error =
                Some("in-flight delivery cancelled after max delivery attempts exhausted".into());
        } else {
            entry.status = OutboxEntryStatus::RetryScheduled;
            entry.next_retry_at_ms = Some(now_ms);
            entry.last_error = Some("in-flight delivery cancelled before ack".into());
        }
        let snapshot = entry.clone();
        self.in_flight_started_at_ms.remove(&entry_id);
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }

    /// Reconcile in-flight entries when `environment_id` reconnects on `new_socket_generation`.
    pub fn on_socket_reconnected(
        &mut self,
        environment_id: &str,
        new_socket_generation: u64,
        now_ms: u64,
    ) -> Result<Vec<OutboxEntry>, OutboxDeliveryError> {
        if environment_id.trim().is_empty() {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::InvalidInput {
                    field: "environment_id".into(),
                    reason: "environment_id must not be empty".into(),
                },
            ));
        }
        if new_socket_generation == 0 {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::InvalidInput {
                    field: "new_socket_generation".into(),
                    reason: "new_socket_generation must be > 0".into(),
                },
            ));
        }
        if let Some(&prev_gen) = self.socket_generations.get(environment_id)
            && new_socket_generation < prev_gen
        {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!(
                    "socket generation regressed from {prev_gen} to {new_socket_generation}"
                ),
            }));
        }
        self.socket_generations
            .insert(environment_id.to_owned(), new_socket_generation);

        let mut affected: Vec<(String, u64)> = self
            .entries
            .values()
            .filter(|entry| {
                entry.environment_id == environment_id
                    && entry.status == OutboxEntryStatus::InFlight
                    && entry
                        .in_flight_socket_generation
                        .is_some_and(|generation| generation < new_socket_generation)
            })
            .map(|entry| (entry.entry_id.clone(), entry.sequence_order))
            .collect();
        affected.sort_by_key(|(_, seq)| *seq);

        let mut reconciled = Vec::with_capacity(affected.len());
        for (entry_id, _) in affected {
            self.in_flight_started_at_ms.remove(&entry_id);
            if let Some(entry) = self.entries.get_mut(&entry_id) {
                entry.in_flight_socket_generation = None;
                entry.updated_at_ms = now_ms;
                if entry.attempt_count >= self.policy.max_attempts {
                    entry.status = OutboxEntryStatus::FailedPermanent;
                    entry.next_retry_at_ms = None;
                    entry.wait_reason = Some(OutboxWaitReason::DeliveryUncertain);
                    entry.last_error =
                        Some("socket reconnected after max delivery attempts exhausted".into());
                } else {
                    entry.status = OutboxEntryStatus::RetryScheduled;
                    entry.next_retry_at_ms = Some(now_ms);
                    entry.wait_reason = Some(OutboxWaitReason::DeliveryUncertain);
                    entry.last_error = Some("socket reconnected before delivery ack".into());
                }
                let snapshot = entry.clone();
                self.push_updated(snapshot.clone());
                reconciled.push(snapshot);
            }
        }
        Ok(reconciled)
    }

    /// Acknowledge confirmed delivery for `client_request_id` (idempotent on duplicate ACKs and
    /// safely absorbs late ACKs for retired attempted requests, while rejecting ACKs for active
    /// entries that have never been dispatched).
    pub fn ack_delivered(
        &mut self,
        client_request_id: &str,
        now_ms: u64,
    ) -> Result<Option<OutboxEntry>, OutboxDeliveryError> {
        if self.acked_request_ids.contains_key(client_request_id) {
            return Ok(None);
        }
        if self
            .retired_attempted_request_ids
            .contains(client_request_id)
        {
            self.record_acked_id(client_request_id.to_owned(), "retired".into(), None);
            return Ok(None);
        }
        let Some(entry_id) = self.request_id_to_entry_id.get(client_request_id).cloned() else {
            return Err(OutboxDeliveryError::EntryNotFound {
                entry_id: client_request_id.to_owned(),
            });
        };
        let lifetime_attempts = self
            .entries
            .get(&entry_id)
            .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                entry_id: entry_id.clone(),
            })?
            .lifetime_attempts;
        if lifetime_attempts == 0 {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!(
                    "cannot acknowledge outbox entry `{entry_id}` before it has ever been dispatched"
                ),
            }));
        }

        self.request_id_to_entry_id.remove(client_request_id);
        self.in_flight_started_at_ms.remove(&entry_id);
        let Some(mut entry) = self.entries.remove(&entry_id) else {
            return Err(OutboxDeliveryError::EntryNotFound { entry_id });
        };

        entry.status = OutboxEntryStatus::Delivered;
        entry.is_editing = false;
        entry.in_flight_socket_generation = None;
        entry.next_retry_at_ms = None;
        entry.last_error = None;
        entry.wait_reason = None;
        entry.failed_attachment_paths.clear();
        entry.updated_at_ms = now_ms;

        self.record_acked_id(
            entry.client_request_id.clone(),
            entry.entry_id.clone(),
            Some(entry.sequence_order),
        );
        let rev = self.next_rev();
        self.changes.push_back(OutboxChange::EntryDelivered {
            entry_id: entry.entry_id.clone(),
            client_request_id: entry.client_request_id.clone(),
            environment_id: entry.environment_id.clone(),
            scope_id: entry.scope_id.clone(),
            rev,
        });
        Ok(Some(entry))
    }

    /// Record a transient error for an `InFlight` attempt on `socket_generation`.
    pub fn record_transient_failure(
        &mut self,
        client_request_id: &str,
        socket_generation: u64,
        error: String,
        now_ms: u64,
    ) -> Result<OutboxEntry, OutboxDeliveryError> {
        let inferred = infer_wait_reason_from_error(&error, false);
        self.record_transient_failure_with_reason(
            client_request_id,
            socket_generation,
            error,
            inferred,
            now_ms,
        )
    }

    /// Record a transient error with an explicit typed [`OutboxWaitReason`] for an `InFlight`
    /// attempt on `socket_generation`.
    pub fn record_transient_failure_with_reason(
        &mut self,
        client_request_id: &str,
        socket_generation: u64,
        error: String,
        wait_reason: Option<OutboxWaitReason>,
        now_ms: u64,
    ) -> Result<OutboxEntry, OutboxDeliveryError> {
        if let Some(ref reason) = wait_reason {
            validate_wait_reason(reason)?;
        }
        let entry_id = self
            .request_id_to_entry_id
            .get(client_request_id)
            .cloned()
            .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                entry_id: client_request_id.to_owned(),
            })?;
        let policy = self.policy;
        let active_gen = self
            .entries
            .get(&entry_id)
            .and_then(|e| self.socket_generations.get(&e.environment_id).copied());
        let entry =
            self.entries
                .get_mut(&entry_id)
                .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                    entry_id: entry_id.clone(),
                })?;

        if entry.status != OutboxEntryStatus::InFlight
            || entry.in_flight_socket_generation != Some(socket_generation)
            || active_gen.is_some_and(|current| socket_generation < current)
        {
            return Ok(entry.clone());
        }

        entry.in_flight_socket_generation = None;
        entry.updated_at_ms = now_ms;
        entry.last_error = Some(error);

        match policy.next_retry_at_ms(entry.attempt_count, now_ms, &entry.client_request_id) {
            Some(retry_at) => {
                entry.status = OutboxEntryStatus::RetryScheduled;
                entry.next_retry_at_ms = Some(retry_at);
                entry.wait_reason = wait_reason;
            }
            None => {
                entry.status = OutboxEntryStatus::FailedPermanent;
                entry.next_retry_at_ms = None;
                entry.wait_reason = match wait_reason {
                    Some(OutboxWaitReason::UploadRetryScheduled) => {
                        Some(OutboxWaitReason::UploadRetryExhausted)
                    }
                    other => other,
                };
            }
        }
        let snapshot = entry.clone();
        self.in_flight_started_at_ms.remove(&entry_id);
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }

    /// Record a permanent rejection for an `InFlight` attempt on `socket_generation`.
    pub fn record_permanent_failure(
        &mut self,
        client_request_id: &str,
        socket_generation: u64,
        error: String,
        now_ms: u64,
    ) -> Result<OutboxEntry, OutboxDeliveryError> {
        let inferred = infer_wait_reason_from_error(&error, true);
        self.record_permanent_failure_with_reason(
            client_request_id,
            socket_generation,
            error,
            inferred,
            now_ms,
        )
    }

    /// Record a permanent rejection with an explicit typed [`OutboxWaitReason`] for an `InFlight`
    /// attempt on `socket_generation`.
    pub fn record_permanent_failure_with_reason(
        &mut self,
        client_request_id: &str,
        socket_generation: u64,
        error: String,
        wait_reason: Option<OutboxWaitReason>,
        now_ms: u64,
    ) -> Result<OutboxEntry, OutboxDeliveryError> {
        if let Some(ref reason) = wait_reason {
            validate_wait_reason(reason)?;
        }
        let entry_id = self
            .request_id_to_entry_id
            .get(client_request_id)
            .cloned()
            .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                entry_id: client_request_id.to_owned(),
            })?;
        let active_gen = self
            .entries
            .get(&entry_id)
            .and_then(|e| self.socket_generations.get(&e.environment_id).copied());
        let entry =
            self.entries
                .get_mut(&entry_id)
                .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                    entry_id: entry_id.clone(),
                })?;

        if entry.status != OutboxEntryStatus::InFlight
            || entry.in_flight_socket_generation != Some(socket_generation)
            || active_gen.is_some_and(|current| socket_generation < current)
        {
            return Ok(entry.clone());
        }

        entry.status = OutboxEntryStatus::FailedPermanent;
        entry.in_flight_socket_generation = None;
        entry.next_retry_at_ms = None;
        entry.updated_at_ms = now_ms;
        entry.last_error = Some(error);
        entry.wait_reason = match wait_reason {
            Some(OutboxWaitReason::UploadRetryScheduled) => {
                Some(OutboxWaitReason::UploadRetryExhausted)
            }
            other => other,
        };
        let snapshot = entry.clone();
        self.in_flight_started_at_ms.remove(&entry_id);
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }

    /// Record a failed attachment upload attempt and persist partial upload receipts so subsequent
    /// retries (including across process restarts) only replay the failed attachment paths.
    #[allow(clippy::too_many_arguments)] // reason: atomic fenced upload failure + partial receipt capture
    pub fn record_attachment_upload_failure(
        &mut self,
        client_request_id: &str,
        socket_generation: Option<u64>,
        failed_attachment_paths: Vec<String>,
        uploaded_attachments: Vec<OutboxUploadedAttachment>,
        error: String,
        permanent: bool,
        now_ms: u64,
    ) -> Result<OutboxEntry, OutboxDeliveryError> {
        let entry_id = self
            .request_id_to_entry_id
            .get(client_request_id)
            .cloned()
            .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                entry_id: client_request_id.to_owned(),
            })?;
        let policy = self.policy;
        let active_gen = self
            .entries
            .get(&entry_id)
            .and_then(|e| self.socket_generations.get(&e.environment_id).copied());

        // Validate attachment inputs and state fencing before mutating.
        {
            let entry =
                self.entries
                    .get(&entry_id)
                    .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                        entry_id: entry_id.clone(),
                    })?;

            match (entry.status, socket_generation) {
                (OutboxEntryStatus::InFlight, None) => {
                    return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                        reason: format!(
                            "in-flight outbox entry `{entry_id}` requires socket_generation for upload failure"
                        ),
                    }));
                }
                (OutboxEntryStatus::InFlight, Some(generation)) => {
                    if entry.in_flight_socket_generation != Some(generation)
                        || active_gen.is_some_and(|current| generation < current)
                    {
                        return Ok(entry.clone());
                    }
                }
                (OutboxEntryStatus::Queued | OutboxEntryStatus::RetryScheduled, Some(_)) => {
                    // Stale in-flight worker reporting after entry already left InFlight.
                    return Ok(entry.clone());
                }
                (OutboxEntryStatus::Queued | OutboxEntryStatus::RetryScheduled, None) => {
                    if entry.is_editing {
                        return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                            reason: format!(
                                "outbox entry `{entry_id}` is reserved for editing; cannot record upload failure"
                            ),
                        }));
                    }
                }
                (OutboxEntryStatus::FailedPermanent | OutboxEntryStatus::Delivered, Some(_)) => {
                    return Ok(entry.clone());
                }
                (OutboxEntryStatus::FailedPermanent | OutboxEntryStatus::Delivered, None) => {
                    return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                        reason: format!(
                            "outbox entry `{entry_id}` is already in terminal state {:?}",
                            entry.status
                        ),
                    }));
                }
            }

            if entry.attachment_paths.is_empty() {
                return Err(OutboxDeliveryError::Contract(
                    CoreContractError::InvalidInput {
                        field: "attachment_paths".into(),
                        reason: format!("outbox entry `{entry_id}` has no attachments"),
                    },
                ));
            }

            let known: BTreeSet<&str> = entry.attachment_paths.iter().map(String::as_str).collect();
            let mut batch_uploaded = BTreeSet::new();
            for uploaded in &uploaded_attachments {
                validate_uploaded_attachment(uploaded)?;
                if !known.contains(uploaded.local_path.as_str()) {
                    return Err(OutboxDeliveryError::Contract(
                        CoreContractError::InvalidInput {
                            field: "uploaded_attachments".into(),
                            reason: format!(
                                "uploaded attachment `{}` is not registered on entry `{entry_id}`",
                                uploaded.local_path
                            ),
                        },
                    ));
                }
                batch_uploaded.insert(uploaded.local_path.as_str());
            }
            for path in &failed_attachment_paths {
                validate_attachment_path(path).map_err(|err| {
                    OutboxDeliveryError::Contract(CoreContractError::InvalidInput {
                        field: "failed_attachment_paths".into(),
                        reason: err.to_string(),
                    })
                })?;
                if !known.contains(path.as_str()) {
                    return Err(OutboxDeliveryError::Contract(
                        CoreContractError::InvalidInput {
                            field: "failed_attachment_paths".into(),
                            reason: format!(
                                "failed attachment `{path}` is not registered on entry `{entry_id}`"
                            ),
                        },
                    ));
                }
                if batch_uploaded.contains(path.as_str()) {
                    return Err(OutboxDeliveryError::Contract(
                        CoreContractError::InvalidInput {
                            field: "failed_attachment_paths".into(),
                            reason: format!(
                                "attachment `{path}` cannot be both uploaded and failed in the same call"
                            ),
                        },
                    ));
                }
            }
        }

        let entry =
            self.entries
                .get_mut(&entry_id)
                .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                    entry_id: entry_id.clone(),
                })?;

        let mut uploaded_set: BTreeSet<String> = entry
            .uploaded_attachments
            .iter()
            .map(|a| a.local_path.clone())
            .collect();
        for item in &uploaded_attachments {
            uploaded_set.insert(item.local_path.clone());
        }

        let next_failed: Vec<String> = if failed_attachment_paths.is_empty() {
            entry
                .attachment_paths
                .iter()
                .filter(|path| !uploaded_set.contains(*path))
                .cloned()
                .collect()
        } else {
            // Preserve previously-failed un-uploaded attachments alongside newly-failed paths
            // so partial retries never silently drop remaining un-uploaded attachments.
            let mut seen = BTreeSet::new();
            let mut out = Vec::new();
            for path in entry
                .failed_attachment_paths
                .iter()
                .cloned()
                .chain(failed_attachment_paths)
            {
                if !uploaded_set.contains(&path) && seen.insert(path.clone()) {
                    out.push(path);
                }
            }
            out
        };

        if next_failed.is_empty() {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::InvalidInput {
                    field: "failed_attachment_paths".into(),
                    reason: "all entry attachments are already marked uploaded".into(),
                },
            ));
        }

        merge_uploaded_attachments(&mut entry.uploaded_attachments, uploaded_attachments);
        entry.failed_attachment_paths = next_failed;
        entry.in_flight_socket_generation = None;
        entry.updated_at_ms = now_ms;
        entry.upload_attempt_count = entry.upload_attempt_count.saturating_add(1);
        entry.lifetime_upload_attempts = entry.lifetime_upload_attempts.saturating_add(1);
        let effective_error = if error.trim().is_empty() {
            UPLOAD_RETRY_EXHAUSTED_MESSAGE.to_owned()
        } else {
            error
        };
        entry.last_error = Some(effective_error);

        if permanent {
            entry.status = OutboxEntryStatus::FailedPermanent;
            entry.next_retry_at_ms = None;
            entry.wait_reason = Some(OutboxWaitReason::UploadRetryExhausted);
        } else {
            match policy.next_retry_at_ms(
                entry.upload_attempt_count,
                now_ms,
                &entry.client_request_id,
            ) {
                Some(retry_at) => {
                    entry.status = OutboxEntryStatus::RetryScheduled;
                    entry.next_retry_at_ms = Some(retry_at);
                    entry.wait_reason = Some(OutboxWaitReason::UploadRetryScheduled);
                }
                None => {
                    entry.status = OutboxEntryStatus::FailedPermanent;
                    entry.next_retry_at_ms = None;
                    entry.wait_reason = Some(OutboxWaitReason::UploadRetryExhausted);
                }
            }
        }

        let snapshot = entry.clone();
        self.in_flight_started_at_ms.remove(&entry_id);
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }

    /// Record durable upload receipts for one or more attachments on `entry_id`, removing them
    /// from `failed_attachment_paths` and clearing upload wait reasons once all failed uploads finish.
    pub fn record_attachment_upload_succeeded(
        &mut self,
        entry_id: &str,
        uploaded_attachments: Vec<OutboxUploadedAttachment>,
        now_ms: u64,
    ) -> Result<OutboxEntry, OutboxDeliveryError> {
        if uploaded_attachments.is_empty() {
            return Err(OutboxDeliveryError::Contract(
                CoreContractError::InvalidInput {
                    field: "uploaded_attachments".into(),
                    reason: "uploaded_attachments must not be empty".into(),
                },
            ));
        }
        let entry =
            self.entries
                .get_mut(entry_id)
                .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                    entry_id: entry_id.to_owned(),
                })?;
        if entry.status == OutboxEntryStatus::Delivered {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!("outbox entry `{entry_id}` is already delivered"),
            }));
        }

        let known: BTreeSet<&str> = entry.attachment_paths.iter().map(String::as_str).collect();
        for uploaded in &uploaded_attachments {
            validate_uploaded_attachment(uploaded)?;
            if !known.contains(uploaded.local_path.as_str()) {
                return Err(OutboxDeliveryError::Contract(
                    CoreContractError::InvalidInput {
                        field: "uploaded_attachments".into(),
                        reason: format!(
                            "uploaded attachment `{}` is not registered on entry `{entry_id}`",
                            uploaded.local_path
                        ),
                    },
                ));
            }
        }

        merge_uploaded_attachments(&mut entry.uploaded_attachments, uploaded_attachments);
        let uploaded_set: BTreeSet<&str> = entry
            .uploaded_attachments
            .iter()
            .map(|a| a.local_path.as_str())
            .collect();
        entry
            .failed_attachment_paths
            .retain(|path| !uploaded_set.contains(path.as_str()));

        let all_attachments_uploaded = entry
            .attachment_paths
            .iter()
            .all(|path| uploaded_set.contains(path.as_str()));

        if entry.status != OutboxEntryStatus::FailedPermanent
            && entry.failed_attachment_paths.is_empty()
            && all_attachments_uploaded
            && matches!(
                entry.wait_reason,
                Some(
                    OutboxWaitReason::UploadRetryScheduled | OutboxWaitReason::UploadRetryExhausted
                )
            )
        {
            entry.wait_reason = None;
            entry.last_error = None;
        }
        entry.updated_at_ms = now_ms;
        let snapshot = entry.clone();
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }

    /// Explicitly set or clear the typed [`OutboxWaitReason`] on an active outbox entry
    /// (for example `Offline`, `PlanUnavailable`, or `ServerReason`).
    pub fn set_wait_reason(
        &mut self,
        entry_id: &str,
        wait_reason: Option<OutboxWaitReason>,
        now_ms: u64,
    ) -> Result<OutboxEntry, OutboxDeliveryError> {
        if let Some(ref reason) = wait_reason {
            validate_wait_reason(reason)?;
        }
        let entry =
            self.entries
                .get_mut(entry_id)
                .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                    entry_id: entry_id.to_owned(),
                })?;
        if entry.status == OutboxEntryStatus::Delivered {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!("cannot set wait_reason on delivered entry `{entry_id}`"),
            }));
        }
        if entry.wait_reason == wait_reason {
            return Ok(entry.clone());
        }
        entry.wait_reason = wait_reason;
        entry.updated_at_ms = now_ms;
        let snapshot = entry.clone();
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }

    /// Earliest pending retry deadline across head-of-line non-`is_editing` `RetryScheduled`
    /// entries per `(environment_id, scope_id)` FIFO queue.
    pub fn next_retry_deadline_ms(&self, environment_id: Option<&str>) -> Option<u64> {
        let mut heads: BTreeMap<(&str, &str), &OutboxEntry> = BTreeMap::new();
        for entry in self.entries.values() {
            if environment_id.is_some_and(|env| entry.environment_id != env) {
                continue;
            }
            let key = (entry.environment_id.as_str(), entry.scope_id.as_str());
            match heads.get(&key) {
                Some(existing) if existing.sequence_order <= entry.sequence_order => {}
                _ => {
                    heads.insert(key, entry);
                }
            }
        }
        heads
            .into_values()
            .filter(|entry| !entry.is_editing && entry.status == OutboxEntryStatus::RetryScheduled)
            .filter_map(|entry| entry.next_retry_at_ms)
            .min()
    }
}

fn infer_wait_reason_from_error(error: &str, permanent: bool) -> Option<OutboxWaitReason> {
    let trimmed = error.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed == UPLOAD_RETRY_EXHAUSTED_MESSAGE {
        return Some(if permanent {
            OutboxWaitReason::UploadRetryExhausted
        } else {
            OutboxWaitReason::UploadRetryScheduled
        });
    }
    Some(OutboxWaitReason::ServerReason {
        message: trimmed.to_owned(),
    })
}

fn merge_uploaded_attachments(
    target: &mut Vec<OutboxUploadedAttachment>,
    incoming: Vec<OutboxUploadedAttachment>,
) {
    for item in incoming {
        if let Some(existing) = target.iter_mut().find(|e| e.local_path == item.local_path) {
            *existing = item;
        } else {
            target.push(item);
        }
    }
}
