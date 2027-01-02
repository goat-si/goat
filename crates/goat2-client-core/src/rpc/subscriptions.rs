//! Deterministic stream subscription registry with `(environment_id, socket_id, attachment_epoch)` fencing (`M1-B`).

use crate::contracts::CoreContractError;
use crate::rpc::codec::{validate_cursor, validate_identifier};
use crate::rpc::types::{RpcError, StreamTopic};
use std::collections::BTreeMap;

/// Active stream subscription owned by a logical UI/session scope on a specific socket attachment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveSubscription {
    pub subscription_id: String,
    pub environment_id: String,
    pub socket_id: String,
    pub attachment_epoch: u64,
    pub scope_id: String,
    pub topic: StreamTopic,
}

/// Pure, deterministic registry tracking active host WebSocket stream subscriptions.
#[derive(Debug, Default)]
pub struct SubscriptionRegistry {
    next_seq: u64,
    entries: BTreeMap<String, ActiveSubscription>,
}

impl SubscriptionRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Register a new subscription fenced to `(environment_id, socket_id, attachment_epoch)`.
    pub fn register(
        &mut self,
        socket_id: &str,
        attachment_epoch: u64,
        scope_id: &str,
        topic: StreamTopic,
        max_active: usize,
    ) -> Result<ActiveSubscription, RpcError> {
        validate_identifier("environment_id", &topic.environment_id)?;
        validate_identifier("socket_id", socket_id)?;
        validate_identifier("scope_id", scope_id)?;
        validate_identifier("topic", &topic.topic)?;
        validate_cursor(topic.cursor.as_deref())?;

        if self.entries.len() >= max_active {
            return Err(RpcError::Contract(CoreContractError::CapacityExceeded {
                resource: "rpc_subscriptions".into(),
                limit: max_active as u64,
            }));
        }

        let seq = self.next_seq.checked_add(1).ok_or_else(|| {
            RpcError::Contract(CoreContractError::Internal {
                reason: "subscription sequence counter exhausted".into(),
            })
        })?;
        self.next_seq = seq;

        let subscription_id = format!("sub-{seq}");
        let entry = ActiveSubscription {
            subscription_id: subscription_id.clone(),
            environment_id: topic.environment_id.clone(),
            socket_id: socket_id.to_owned(),
            attachment_epoch,
            scope_id: scope_id.to_owned(),
            topic,
        };
        self.entries.insert(subscription_id, entry.clone());
        Ok(entry)
    }

    /// Remove a single subscription by ID, returning the removed record if it existed.
    pub fn remove(&mut self, subscription_id: &str) -> Option<ActiveSubscription> {
        self.entries.remove(subscription_id)
    }

    /// Remove every subscription owned by `scope_id`, returning them in deterministic ID order.
    pub fn remove_scope(&mut self, scope_id: &str) -> Vec<ActiveSubscription> {
        let ids: Vec<String> = self
            .entries
            .iter()
            .filter(|(_, sub)| sub.scope_id == scope_id)
            .map(|(id, _)| id.clone())
            .collect();
        let mut removed = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(sub) = self.entries.remove(&id) {
                removed.push(sub);
            }
        }
        removed
    }

    /// Remove every subscription fenced to `(environment_id, socket_id, attachment_epoch)`.
    pub fn remove_socket(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
    ) -> Vec<ActiveSubscription> {
        let ids: Vec<String> = self
            .entries
            .iter()
            .filter(|(_, sub)| {
                sub.environment_id == environment_id
                    && sub.socket_id == socket_id
                    && sub.attachment_epoch == attachment_epoch
            })
            .map(|(id, _)| id.clone())
            .collect();
        let mut removed = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(sub) = self.entries.remove(&id) {
                removed.push(sub);
            }
        }
        removed
    }

    /// Look up a subscription only if fenced to `(environment_id, socket_id, attachment_epoch)`.
    pub fn match_and_update_cursor(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
        subscription_id: &str,
        new_cursor: Option<String>,
    ) -> Option<ActiveSubscription> {
        let sub = self.entries.get_mut(subscription_id)?;
        if sub.environment_id != environment_id
            || sub.socket_id != socket_id
            || sub.attachment_epoch != attachment_epoch
        {
            return None;
        }
        if let Some(cursor) = new_cursor {
            sub.topic.cursor = Some(preserve_event_log_id_if_omitted(
                sub.topic.cursor.as_deref(),
                cursor,
            ));
        }
        Some(sub.clone())
    }

    /// Clear the active cursor for `subscription_id` on a host-initiated reset (`thread_reset` /
    /// local `cards_reset`) so reconnect never re-sends a rejected cursor.
    pub fn clear_cursor(&mut self, subscription_id: &str) {
        if let Some(sub) = self.entries.get_mut(subscription_id) {
            sub.topic.cursor = None;
        }
    }

    /// Check whether `subscription_id` is currently active on the exact `(environment_id, socket_id, attachment_epoch)`.
    pub fn is_active_on(
        &self,
        subscription_id: &str,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
    ) -> bool {
        self.entries.get(subscription_id).is_some_and(|sub| {
            sub.environment_id == environment_id
                && sub.socket_id == socket_id
                && sub.attachment_epoch == attachment_epoch
        })
    }

    /// Snapshot all active subscriptions owned by `scope_id` in deterministic order.
    pub fn list_for_scope(&self, scope_id: &str) -> Vec<ActiveSubscription> {
        self.entries
            .values()
            .filter(|sub| sub.scope_id == scope_id)
            .cloned()
            .collect()
    }
}

/// Preserve the subscription's existing `eventLogId` when the host omits an unchanged `eventLogId`
/// on a same-boot cursor resume (`thread_caught_up` / `cards_caught_up`).
fn preserve_event_log_id_if_omitted(previous: Option<&str>, next: String) -> String {
    let Some(prev_raw) = previous else {
        return next;
    };
    if next.contains("\"eventLogId\"") || !prev_raw.contains("\"eventLogId\"") {
        return next;
    }
    let (Ok(serde_json::Value::Object(prev_map)), Ok(serde_json::Value::Object(mut next_map))) = (
        serde_json::from_str::<serde_json::Value>(prev_raw),
        serde_json::from_str::<serde_json::Value>(&next),
    ) else {
        return next;
    };
    if let Some(id) = prev_map.get("eventLogId").cloned() {
        next_map.insert("eventLogId".to_owned(), id);
        if let Ok(encoded) = serde_json::to_string(&serde_json::Value::Object(next_map)) {
            return encoded;
        }
    }
    next
}
