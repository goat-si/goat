// Parity-Pair: packages/goat2-client/src/outbox.ts
//! Per-thread FIFO dispatch, socket-generation reconnect reconciliation, ack, and retry transitions
//! for [`OutboxDeliveryEngine`].

use std::collections::BTreeSet;

use crate::contracts::CoreContractError;

use crate::outbox_delivery::engine::OutboxDeliveryEngine;
use crate::outbox_delivery::types::{
    OutboxChange, OutboxEntry, OutboxWaitReason, validate_wait_reason,
};
use crate::outbox_delivery::uncertain::is_unacked_error;
use crate::outbox_delivery::{
    OutboxDeliveryError, OutboxEntryStatus, OutboxUncertainCause, UPLOAD_RETRY_EXHAUSTED_MESSAGE,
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
        let mut stale_in_flight: Vec<(String, u64, OutboxUncertainCause)> = self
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
                        OutboxUncertainCause::ConnectionReplaced,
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
                        OutboxUncertainCause::TimedOut,
                    ));
                }
                None
            })
            .collect();
        stale_in_flight.sort_by_key(|(_, seq, _)| *seq);

        for (entry_id, _, cause) in stale_in_flight {
            self.in_flight_started_at_ms.remove(&entry_id);
            if let Some(entry) = self.entries.get_mut(&entry_id) {
                entry.in_flight_socket_generation = None;
                entry.updated_at_ms = now_ms;
                entry.mark_uncertain(cause);
                if entry.attempt_count >= self.policy.max_attempts {
                    entry.status = OutboxEntryStatus::FailedPermanent;
                    entry.next_retry_at_ms = None;
                } else {
                    entry.status = OutboxEntryStatus::RetryScheduled;
                    entry.next_retry_at_ms = Some(now_ms);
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
                if entry.is_editing || self.blocks_uncertain_dispatch(entry) {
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
                entry.apply_wait_reason(None);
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
                entry.mark_uncertain(OutboxUncertainCause::ConnectionLost);
                if entry.attempt_count >= self.policy.max_attempts {
                    entry.status = OutboxEntryStatus::FailedPermanent;
                    entry.next_retry_at_ms = None;
                } else {
                    entry.status = OutboxEntryStatus::RetryScheduled;
                    entry.next_retry_at_ms = Some(now_ms);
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
        entry.mark_uncertain(OutboxUncertainCause::Cancelled);
        if entry.attempt_count >= policy.max_attempts {
            entry.status = OutboxEntryStatus::FailedPermanent;
            entry.next_retry_at_ms = None;
        } else {
            entry.status = OutboxEntryStatus::RetryScheduled;
            entry.next_retry_at_ms = Some(now_ms);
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
        self.replace_socket(environment_id, new_socket_generation, false, now_ms)
    }

    /// [Self::on_socket_reconnected] for a new socket that took over from one that was still attached. The swap is no failure
    /// of the message, so a send in flight gets its attempt back, until its sends reach twice `max_attempts`: a
    /// message that itself breaks the connection must end. Nothing else changes: the send stays uncertain and keeps
    /// its request id, which the host uses to drop a repeat.
    pub fn on_socket_swapped(
        &mut self,
        environment_id: &str,
        new_socket_generation: u64,
        now_ms: u64,
    ) -> Result<Vec<OutboxEntry>, OutboxDeliveryError> {
        self.replace_socket(environment_id, new_socket_generation, true, now_ms)
    }

    fn replace_socket(
        &mut self,
        environment_id: &str,
        new_socket_generation: u64,
        refund_attempt: bool,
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

        let refund_below = self.policy.max_attempts.saturating_mul(2);
        let mut reconciled = Vec::with_capacity(affected.len());
        for (entry_id, _) in affected {
            self.in_flight_started_at_ms.remove(&entry_id);
            if let Some(entry) = self.entries.get_mut(&entry_id) {
                entry.in_flight_socket_generation = None;
                entry.updated_at_ms = now_ms;
                entry.mark_uncertain(OutboxUncertainCause::ConnectionReplaced);
                if refund_attempt && entry.lifetime_attempts < refund_below {
                    entry.attempt_count = entry.attempt_count.saturating_sub(1);
                }
                if entry.attempt_count >= self.policy.max_attempts {
                    entry.status = OutboxEntryStatus::FailedPermanent;
                    entry.next_retry_at_ms = None;
                } else {
                    entry.status = OutboxEntryStatus::RetryScheduled;
                    entry.next_retry_at_ms = Some(now_ms);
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
                entry.apply_wait_reason(wait_reason);
            }
            None => {
                entry.status = OutboxEntryStatus::FailedPermanent;
                entry.next_retry_at_ms = None;
                entry.apply_wait_reason(match wait_reason {
                    Some(OutboxWaitReason::UploadRetryScheduled) => {
                        Some(OutboxWaitReason::UploadRetryExhausted)
                    }
                    other => other,
                });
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
        entry.apply_wait_reason(match wait_reason {
            Some(OutboxWaitReason::UploadRetryScheduled) => {
                Some(OutboxWaitReason::UploadRetryExhausted)
            }
            other => other,
        });
        let snapshot = entry.clone();
        self.in_flight_started_at_ms.remove(&entry_id);
        self.push_updated(snapshot.clone());
        Ok(snapshot)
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
    if is_unacked_error(trimmed) {
        return Some(OutboxWaitReason::DeliveryUncertain);
    }
    Some(OutboxWaitReason::ServerReason {
        message: trimmed.to_owned(),
    })
}
