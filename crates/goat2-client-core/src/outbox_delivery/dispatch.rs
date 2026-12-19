//! Per-thread FIFO dispatch, socket-generation reconnect reconciliation, ack, and retry transitions
//! for [`OutboxDeliveryEngine`].

use std::collections::BTreeSet;

use crate::contracts::CoreContractError;
use crate::outbox_delivery::engine::OutboxDeliveryEngine;
use crate::outbox_delivery::types::{OutboxChange, OutboxEntry};
use crate::outbox_delivery::{OutboxDeliveryError, OutboxEntryStatus};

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
            if let Some(entry) = self.entries.get_mut(&entry_id) {
                entry.status = OutboxEntryStatus::FailedPermanent;
                entry.is_editing = false;
                entry.in_flight_socket_generation = None;
                entry.next_retry_at_ms = None;
                entry.updated_at_ms = now_ms;
                entry.last_error =
                    Some("offline approval rejected by tombstone floor at dispatch".into());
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
                entry.updated_at_ms = now_ms;
                let snapshot = entry.clone();
                self.push_updated(snapshot.clone());
                dispatched.push(snapshot);
            }
        }
        Ok(dispatched)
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
            if let Some(entry) = self.entries.get_mut(&entry_id) {
                entry.in_flight_socket_generation = None;
                entry.updated_at_ms = now_ms;
                if entry.attempt_count >= self.policy.max_attempts {
                    entry.status = OutboxEntryStatus::FailedPermanent;
                    entry.next_retry_at_ms = None;
                    entry.last_error =
                        Some("socket reconnected after max delivery attempts exhausted".into());
                } else {
                    entry.status = OutboxEntryStatus::RetryScheduled;
                    entry.next_retry_at_ms = Some(now_ms);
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
        let Some(mut entry) = self.entries.remove(&entry_id) else {
            return Err(OutboxDeliveryError::EntryNotFound { entry_id });
        };

        entry.status = OutboxEntryStatus::Delivered;
        entry.is_editing = false;
        entry.in_flight_socket_generation = None;
        entry.next_retry_at_ms = None;
        entry.last_error = None;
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
            }
            None => {
                entry.status = OutboxEntryStatus::FailedPermanent;
                entry.next_retry_at_ms = None;
            }
        }
        let snapshot = entry.clone();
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
        let snapshot = entry.clone();
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }

    /// Earliest pending retry deadline across all `RetryScheduled` entries.
    pub fn next_retry_deadline_ms(&self, environment_id: Option<&str>) -> Option<u64> {
        self.entries
            .values()
            .filter(|entry| {
                entry.status == OutboxEntryStatus::RetryScheduled
                    && environment_id.is_none_or(|env| entry.environment_id == env)
            })
            .filter_map(|entry| entry.next_retry_at_ms)
            .min()
    }
}
