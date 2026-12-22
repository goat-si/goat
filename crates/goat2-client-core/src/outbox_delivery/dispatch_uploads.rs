//! Attachment upload transitions, wait-reason updates, and retry deadline queries for
//! [`OutboxDeliveryEngine`].

use std::collections::{BTreeMap, BTreeSet};

use crate::composer::validate_attachment_path;
use crate::contracts::CoreContractError;
use crate::outbox_delivery::engine::OutboxDeliveryEngine;
use crate::outbox_delivery::types::{
    OutboxEntry, OutboxUploadedAttachment, OutboxWaitReason, validate_uploaded_attachment,
    validate_wait_reason,
};
use crate::outbox_delivery::{
    OutboxDeliveryError, OutboxEntryStatus, UPLOAD_RETRY_EXHAUSTED_MESSAGE,
};

impl OutboxDeliveryEngine {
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
                    if self.blocks_uncertain_dispatch(entry) {
                        // Late news of a send that already left. The person decides what is next.
                        return Ok(entry.clone());
                    }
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
    ///
    /// An uncertain message that is held for the person or being checked keeps its reason: only
    /// Check, Resend and Discard end that, never another reason.
    pub fn set_wait_reason(
        &mut self,
        entry_id: &str,
        wait_reason: Option<OutboxWaitReason>,
        now_ms: u64,
    ) -> Result<OutboxEntry, OutboxDeliveryError> {
        if let Some(ref reason) = wait_reason {
            validate_wait_reason(reason)?;
        }
        if let Some(entry) = self.entries.get(entry_id)
            && self.blocks_uncertain_dispatch(entry)
        {
            return Ok(entry.clone());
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
        entry.apply_wait_reason(wait_reason);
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
            .filter(|entry| {
                !entry.is_editing
                    && entry.status == OutboxEntryStatus::RetryScheduled
                    && !self.blocks_uncertain_dispatch(entry)
            })
            .filter_map(|entry| entry.next_retry_at_ms)
            .min()
    }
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
