//! Edit reservation, edit-before-send, cancel, manual retry, and failed-entry replacement
//! mutations for [`OutboxDeliveryEngine`].

use std::collections::BTreeSet;

use crate::composer::rebase_ios_container_attachment_path;
use crate::contracts::CoreContractError;
use crate::outbox_delivery::engine::OutboxDeliveryEngine;
use crate::outbox_delivery::types::{
    OutboxChange, OutboxEntry, OutboxWaitReason, validate_payload_and_attachments,
};
use crate::outbox_delivery::{OutboxDeliveryError, OutboxEntryStatus};

impl OutboxDeliveryEngine {
    /// Reserve a queued unsent entry for editing so dispatch skips it until committed or cancelled.
    ///
    /// Enforces exact `(environment_id, scope_id)` ownership and rejects competing reservations
    /// while `is_editing` is already true.
    pub fn begin_editing_entry(
        &mut self,
        entry_id: &str,
        expected_environment_id: &str,
        expected_scope_id: &str,
        now_ms: u64,
    ) -> Result<OutboxEntry, OutboxDeliveryError> {
        let entry =
            self.entries
                .get_mut(entry_id)
                .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                    entry_id: entry_id.to_owned(),
                })?;
        if entry.environment_id != expected_environment_id || entry.scope_id != expected_scope_id {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!(
                    "outbox entry `{entry_id}` belongs to `{}:{}` and cannot be edited from `{expected_environment_id}:{expected_scope_id}`",
                    entry.environment_id, entry.scope_id
                ),
            }));
        }
        if entry.status != OutboxEntryStatus::Queued || entry.lifetime_attempts > 0 {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!(
                    "outbox entry `{entry_id}` can only be reserved for edit while Queued and never dispatched"
                ),
            }));
        }
        if entry.is_editing {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!("outbox entry `{entry_id}` is already reserved for editing"),
            }));
        }
        entry.is_editing = true;
        entry.updated_at_ms = now_ms;
        let snapshot = entry.clone();
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }

    /// Release an active edit reservation on `entry_id` ONLY when the caller proves exact
    /// `(environment_id, scope_id, client_request_id)` ownership.
    pub fn cancel_editing_entry(
        &mut self,
        entry_id: &str,
        expected_environment_id: &str,
        expected_scope_id: &str,
        expected_client_request_id: &str,
        now_ms: u64,
    ) -> Result<OutboxEntry, OutboxDeliveryError> {
        let entry =
            self.entries
                .get_mut(entry_id)
                .ok_or_else(|| OutboxDeliveryError::EntryNotFound {
                    entry_id: entry_id.to_owned(),
                })?;
        if entry.environment_id != expected_environment_id
            || entry.scope_id != expected_scope_id
            || entry.client_request_id != expected_client_request_id
        {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!(
                    "cannot release edit reservation on `{entry_id}`: ownership mismatch"
                ),
            }));
        }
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

    /// Commit an edited payload against a reserved queued entry, verifying exact
    /// `(environment_id, scope_id, client_request_id)` ownership and active reservation.
    #[allow(clippy::too_many_arguments)] // reason: atomic ownership-verified edit commit
    pub fn commit_edit_before_send(
        &mut self,
        entry_id: &str,
        expected_environment_id: &str,
        expected_scope_id: &str,
        expected_client_request_id: &str,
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
        if entry.environment_id != expected_environment_id
            || entry.scope_id != expected_scope_id
            || entry.client_request_id != expected_client_request_id
        {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!(
                    "cannot commit edit on `{entry_id}`: ownership or request-ID mismatch"
                ),
            }));
        }
        if !entry.is_editing
            || entry.status != OutboxEntryStatus::Queued
            || entry.lifetime_attempts > 0
        {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!(
                    "outbox entry `{entry_id}` is not an active unattempted edit reservation"
                ),
            }));
        }
        entry.payload_json = new_payload_json;
        entry.attachment_paths = new_attachment_paths;
        prune_removed_attachment_metadata(entry);
        entry.is_editing = false;
        entry.updated_at_ms = now_ms;
        let snapshot = entry.clone();
        self.push_updated(snapshot.clone());
        Ok(snapshot)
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

    /// Edit an unreserved outbox entry strictly before its first send attempt (`Queued` with
    /// `lifetime_attempts == 0` and `!is_editing`). Reserved entries must commit via
    /// [`Self::commit_edit_before_send`].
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
        if entry.is_editing {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!(
                    "outbox entry `{entry_id}` is reserved by an active editor; commit via the owning edit session"
                ),
            }));
        }
        if entry.status != OutboxEntryStatus::Queued || entry.lifetime_attempts > 0 {
            return Err(OutboxDeliveryError::Contract(CoreContractError::Conflict {
                reason: format!(
                    "outbox entry `{entry_id}` can only be edited while Queued before first send attempt"
                ),
            }));
        }
        entry.payload_json = new_payload_json;
        entry.attachment_paths = new_attachment_paths;
        prune_removed_attachment_metadata(entry);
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
        self.requeue_for_person(entry_id, now_ms)
    }

    /// Queues an entry again, with fresh automatic retries, because the person asked for it.
    pub(crate) fn requeue_for_person(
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
        entry.status = OutboxEntryStatus::Queued;
        entry.attempt_count = 0;
        entry.upload_attempt_count = 0;
        entry.is_editing = false;
        entry.next_retry_at_ms = None;
        entry.last_error = None;
        entry.apply_wait_reason(None);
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
        entry.upload_attempt_count = 0;
        entry.lifetime_upload_attempts = 0;
        entry.is_editing = false;
        entry.next_retry_at_ms = None;
        entry.last_error = None;
        entry.apply_wait_reason(None);
        entry.failed_attachment_paths.clear();
        entry.uploaded_attachments.clear();
        entry.updated_at_ms = now_ms;
        let snapshot = entry.clone();
        self.push_updated(snapshot.clone());
        Ok(snapshot)
    }

    /// Rebase iOS container-UUID paths across all active outbox entries' `attachment_paths`,
    /// `failed_attachment_paths`, `uploaded_attachments`, and serialized `payload_json`
    /// `attachments[].filePath` fields after an app container relaunch.
    pub fn rebase_attachment_paths(
        &mut self,
        current_documents_uri: &str,
        now_ms: u64,
    ) -> Result<u32, OutboxDeliveryError> {
        struct RebasePlan {
            entry_id: String,
            attachment_paths: Vec<String>,
            failed_attachment_paths: Vec<String>,
            uploaded_paths: Vec<String>,
            payload_json: Option<String>,
        }

        let mut plans: Vec<RebasePlan> = Vec::new();

        for (entry_id, entry) in &self.entries {
            if entry.attachment_paths.is_empty()
                && entry.failed_attachment_paths.is_empty()
                && entry.uploaded_attachments.is_empty()
            {
                continue;
            }
            let mut changed = false;

            let mut next_paths = Vec::with_capacity(entry.attachment_paths.len());
            for path in &entry.attachment_paths {
                let rebased = rebase_ios_container_attachment_path(path, current_documents_uri)
                    .map_err(|err| {
                        OutboxDeliveryError::Contract(CoreContractError::InvalidInput {
                            field: "current_documents_uri".into(),
                            reason: err.to_string(),
                        })
                    })?;
                if rebased != *path {
                    changed = true;
                }
                next_paths.push(rebased);
            }

            let mut next_failed = Vec::with_capacity(entry.failed_attachment_paths.len());
            for path in &entry.failed_attachment_paths {
                let rebased = rebase_ios_container_attachment_path(path, current_documents_uri)
                    .map_err(|err| {
                        OutboxDeliveryError::Contract(CoreContractError::InvalidInput {
                            field: "current_documents_uri".into(),
                            reason: err.to_string(),
                        })
                    })?;
                if rebased != *path {
                    changed = true;
                }
                next_failed.push(rebased);
            }

            let mut next_uploaded_paths = Vec::with_capacity(entry.uploaded_attachments.len());
            for uploaded in &entry.uploaded_attachments {
                let rebased = rebase_ios_container_attachment_path(
                    &uploaded.local_path,
                    current_documents_uri,
                )
                .map_err(|err| {
                    OutboxDeliveryError::Contract(CoreContractError::InvalidInput {
                        field: "current_documents_uri".into(),
                        reason: err.to_string(),
                    })
                })?;
                if rebased != uploaded.local_path {
                    changed = true;
                }
                next_uploaded_paths.push(rebased);
            }

            let next_payload_json =
                rebase_payload_json_attachment_paths(&entry.payload_json, current_documents_uri)?;
            if next_payload_json.is_some() {
                changed = true;
            }

            if changed {
                plans.push(RebasePlan {
                    entry_id: entry_id.clone(),
                    attachment_paths: next_paths,
                    failed_attachment_paths: next_failed,
                    uploaded_paths: next_uploaded_paths,
                    payload_json: next_payload_json,
                });
            }
        }

        let mut updated_count = 0u32;
        for plan in plans {
            if let Some(entry) = self.entries.get_mut(&plan.entry_id) {
                entry.attachment_paths = plan.attachment_paths;
                entry.failed_attachment_paths = plan.failed_attachment_paths;
                for (uploaded, rebased_path) in entry
                    .uploaded_attachments
                    .iter_mut()
                    .zip(plan.uploaded_paths)
                {
                    uploaded.local_path = rebased_path;
                }
                if let Some(payload) = plan.payload_json {
                    entry.payload_json = payload;
                }
                entry.updated_at_ms = now_ms;
                let snapshot = entry.clone();
                self.push_updated(snapshot);
                updated_count = updated_count.saturating_add(1);
            }
        }
        Ok(updated_count)
    }
}

fn rebase_payload_json_attachment_paths(
    payload_json: &str,
    current_documents_uri: &str,
) -> Result<Option<String>, OutboxDeliveryError> {
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(payload_json) else {
        return Ok(None);
    };
    let Some(attachments) = value
        .as_object_mut()
        .and_then(|obj| obj.get_mut("attachments"))
        .and_then(|v| v.as_array_mut())
    else {
        return Ok(None);
    };
    let mut payload_changed = false;
    for item in attachments.iter_mut() {
        if let Some(obj) = item.as_object_mut()
            && let Some(path) = obj.get("filePath").and_then(|v| v.as_str())
        {
            let rebased = rebase_ios_container_attachment_path(path, current_documents_uri)
                .map_err(|err| {
                    OutboxDeliveryError::Contract(CoreContractError::InvalidInput {
                        field: "current_documents_uri".into(),
                        reason: err.to_string(),
                    })
                })?;
            if rebased != path {
                obj.insert("filePath".into(), serde_json::Value::String(rebased));
                payload_changed = true;
            }
        }
    }
    if !payload_changed {
        return Ok(None);
    }
    serde_json::to_string(&value).map(Some).map_err(|err| {
        OutboxDeliveryError::Contract(CoreContractError::InvalidJson {
            context: "outbox.rebase.payload_json".into(),
            reason: err.to_string(),
        })
    })
}

fn prune_removed_attachment_metadata(entry: &mut OutboxEntry) {
    let current: BTreeSet<&str> = entry.attachment_paths.iter().map(String::as_str).collect();
    entry
        .failed_attachment_paths
        .retain(|path| current.contains(path.as_str()));
    entry
        .uploaded_attachments
        .retain(|item| current.contains(item.local_path.as_str()));
    if entry.failed_attachment_paths.is_empty()
        && matches!(
            entry.wait_reason,
            Some(OutboxWaitReason::UploadRetryScheduled | OutboxWaitReason::UploadRetryExhausted)
        )
    {
        let uploaded_set: BTreeSet<&str> = entry
            .uploaded_attachments
            .iter()
            .map(|a| a.local_path.as_str())
            .collect();
        if entry
            .attachment_paths
            .iter()
            .all(|path| uploaded_set.contains(path.as_str()))
        {
            entry.wait_reason = None;
            entry.last_error = None;
        }
    }
}
