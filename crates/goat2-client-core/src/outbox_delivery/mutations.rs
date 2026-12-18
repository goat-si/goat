//! Edit reservation, edit-before-send, cancel, manual retry, and failed-entry replacement
//! mutations for [`OutboxDeliveryEngine`].

use crate::contracts::CoreContractError;
use crate::outbox_delivery::engine::OutboxDeliveryEngine;
use crate::outbox_delivery::types::{OutboxChange, OutboxEntry, validate_payload_and_attachments};
use crate::outbox_delivery::{OutboxDeliveryError, OutboxEntryStatus};

impl OutboxDeliveryEngine {
    /// Reserve a queued unsent entry for editing so dispatch skips it until committed or cancelled.
    pub fn begin_editing_entry(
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
        if entry.status != OutboxEntryStatus::Queued || entry.lifetime_attempts > 0 {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!(
                    "outbox entry `{entry_id}` can only be reserved for edit while Queued and never dispatched"
                ),
            }));
        }
        entry.is_editing = true;
        entry.updated_at_ms = now_ms;
        let snapshot = entry.clone();
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }

    /// Release an active edit reservation on `entry_id` so dispatch may proceed.
    pub fn cancel_editing_entry(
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
        if entry.is_editing {
            entry.is_editing = false;
            entry.updated_at_ms = now_ms;
            let snapshot = entry.clone();
            self.push_updated(snapshot.clone());
            Ok(snapshot)
        } else {
            Ok(entry.clone())
        }
    }

    /// Cancel an entry that is not currently `InFlight`. If the entry was ever dispatched, its
    /// `client_request_id` is retired so it cannot be reused by a different unsent message.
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
        if removed.lifetime_attempts > 0 {
            self.record_retired_attempted_id(removed.client_request_id.clone());
        }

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

    /// Edit an outbox entry strictly before its first send attempt (`Queued` with
    /// `lifetime_attempts == 0`), atomically releasing any edit reservation.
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
        if entry.status != OutboxEntryStatus::Queued || entry.lifetime_attempts > 0 {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!(
                    "outbox entry `{entry_id}` can only be edited while Queued before first send attempt"
                ),
            }));
        }
        entry.payload_json = new_payload_json;
        entry.attachment_paths = new_attachment_paths;
        entry.is_editing = false;
        entry.updated_at_ms = now_ms;
        let snapshot = entry.clone();
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }

    /// Manually retry a `FailedPermanent` entry using the same `client_request_id`.
    /// Preserves `lifetime_attempts` so previously transmitted requests remain immutable, and
    /// re-enforces offline approval tombstone floors.
    pub fn retry_failed_entry(
        &mut self,
        entry_id: &str,
        now_ms: u64,
    ) -> Result<OutboxEntry, OutboxDeliveryError> {
        let (env_id, kind, tombstone_epoch, status) = {
            let entry =
                self.entries
                    .get(entry_id)
                    .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                        entry_id: entry_id.to_owned(),
                    })?;
            (
                entry.environment_id.clone(),
                entry.kind,
                entry.tombstone_epoch,
                entry.status,
            )
        };
        if status != OutboxEntryStatus::FailedPermanent {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!("outbox entry `{entry_id}` is not in FailedPermanent state"),
            }));
        }
        if self.is_tombstone_rejected(&env_id, kind, tombstone_epoch) {
            return Err(OutboxDeliveryError::TombstoneRejected {
                environment_id: env_id,
            });
        }
        let entry =
            self.entries
                .get_mut(entry_id)
                .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                    entry_id: entry_id.to_owned(),
                })?;
        entry.status = OutboxEntryStatus::Queued;
        entry.attempt_count = 0;
        entry.is_editing = false;
        entry.next_retry_at_ms = None;
        entry.last_error = None;
        entry.updated_at_ms = now_ms;
        let snapshot = entry.clone();
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }

    /// Replace a `FailedPermanent` entry's payload with a fresh unused `new_client_request_id`,
    /// fencing the old attempted ID and re-enforcing offline approval tombstone floors.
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
            || self
                .retired_attempted_request_ids
                .contains(&new_client_request_id)
        {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!(
                    "client_request_id `{new_client_request_id}` is already used or retired"
                ),
            }));
        }

        let (old_req_id, old_lifetime_attempts, env_id, kind, tombstone_epoch) = {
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
            (
                entry.client_request_id.clone(),
                entry.lifetime_attempts,
                entry.environment_id.clone(),
                entry.kind,
                entry.tombstone_epoch,
            )
        };

        if self.is_tombstone_rejected(&env_id, kind, tombstone_epoch) {
            return Err(OutboxDeliveryError::TombstoneRejected {
                environment_id: env_id,
            });
        }

        self.request_id_to_entry_id.remove(&old_req_id);
        if old_lifetime_attempts > 0 {
            self.record_retired_attempted_id(old_req_id);
        }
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
        entry.lifetime_attempts = 0;
        entry.is_editing = false;
        entry.next_retry_at_ms = None;
        entry.last_error = None;
        entry.updated_at_ms = now_ms;
        let snapshot = entry.clone();
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }
}
