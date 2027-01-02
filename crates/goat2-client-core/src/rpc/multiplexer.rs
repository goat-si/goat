//! Pure deterministic Host WS RPC multiplexer (`M1-B`).
//!
//! Guarantees:
//! - Native GOAT 2 `ClientFrame`/`HostFrame` wire compatibility (and explicit `JsonRpc2` mode).
//! - Monotonic correlation IDs (`rpc-1`, `rpc-2`, ...) separate from caller `clientRequestId` idempotency.
//! - Strict 1:1 `(environment_id, socket_id, attachment_epoch)` fencing with cross-environment
//!   `socket_id` reverse uniqueness (prevents both duplicate-socket cross-env aliasing and A->B->A reuse).
//! - Injectable-clock per-request deadlines, explicit cancellation, close-code `4401` revocation latch,
//!   and scoped stream subscription cleanup on `unsubscribe`, `remove_scope`, and socket teardown.

use crate::contracts::{CoreContractError, RpcRequestSpec};
use crate::rpc::codec::{
    encode_request_frame, encode_subscribe_frame, encode_unsubscribe_frame, validate_identifier,
};
use crate::rpc::subscriptions::{ActiveSubscription, SubscriptionRegistry};
use crate::rpc::types::{
    RpcAttachOutcome, RpcAttachedSocket, RpcError, RpcFailedRequest, RpcOutboundFrame,
    RpcSessionConfig, RpcSessionSnapshot, StreamTopic,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ActiveAttachment {
    pub(crate) socket_id: String,
    pub(crate) attachment_epoch: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct PendingRequest {
    pub(crate) request_id: String,
    pub(crate) environment_id: String,
    pub(crate) socket_id: String,
    pub(crate) attachment_epoch: u64,
    pub(crate) method: String,
    pub(crate) deadline_ms: u64,
    pub(crate) timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct DesiredSubKey {
    pub(crate) scope_id: String,
    pub(crate) environment_id: String,
    pub(crate) topic: String,
    pub(crate) params_json: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DesiredSubscription {
    pub(crate) order: u64,
    pub(crate) scope_id: String,
    pub(crate) topic: StreamTopic,
    pub(crate) params_json: Option<String>,
    pub(crate) last_subscription_id: String,
}

/// Deterministic, I/O-free Host WS RPC session multiplexer.
#[derive(Debug)]
pub struct RpcMultiplexer {
    pub(crate) config: RpcSessionConfig,
    next_request_seq: u64,
    next_attachment_epoch: u64,
    next_desired_order: u64,
    pub(crate) active_sockets: BTreeMap<String, ActiveAttachment>,
    pub(crate) socket_owners: BTreeMap<String, String>,
    pub(crate) revoked_environments: BTreeSet<String>,
    pub(crate) pending: BTreeMap<String, PendingRequest>,
    pub(crate) subscriptions: SubscriptionRegistry,
    pub(crate) desired_subscriptions: BTreeMap<DesiredSubKey, DesiredSubscription>,
}

impl Default for RpcMultiplexer {
    fn default() -> Self {
        Self::with_defaults()
    }
}

impl RpcMultiplexer {
    /// Construct a multiplexer with validated configuration bounds.
    pub fn new(config: RpcSessionConfig) -> Result<Self, RpcError> {
        config.validate()?;
        Ok(Self {
            config,
            next_request_seq: 0,
            next_attachment_epoch: 0,
            next_desired_order: 0,
            active_sockets: BTreeMap::new(),
            socket_owners: BTreeMap::new(),
            revoked_environments: BTreeSet::new(),
            pending: BTreeMap::new(),
            subscriptions: SubscriptionRegistry::new(),
            desired_subscriptions: BTreeMap::new(),
        })
    }

    /// Construct a multiplexer using [`RpcSessionConfig::default`] (`HostWs` wire protocol).
    pub fn with_defaults() -> Self {
        Self {
            config: RpcSessionConfig::default(),
            next_request_seq: 0,
            next_attachment_epoch: 0,
            next_desired_order: 0,
            active_sockets: BTreeMap::new(),
            socket_owners: BTreeMap::new(),
            revoked_environments: BTreeSet::new(),
            pending: BTreeMap::new(),
            subscriptions: SubscriptionRegistry::new(),
            desired_subscriptions: BTreeMap::new(),
        }
    }

    pub fn config(&self) -> RpcSessionConfig {
        self.config
    }

    /// Attach `socket_id` as the sole active socket for `environment_id`, issuing a fresh monotonic
    /// `attachment_epoch` that fences every subsequent request, subscription, ingress frame, and close.
    pub fn attach_socket(
        &mut self,
        environment_id: &str,
        socket_id: &str,
    ) -> Result<RpcAttachOutcome, RpcError> {
        validate_identifier("environment_id", environment_id)?;
        validate_identifier("socket_id", socket_id)?;

        if self.revoked_environments.contains(environment_id) {
            return Err(RpcError::Revoked {
                environment_id: environment_id.to_owned(),
            });
        }

        if let Some(owner) = self.socket_owners.get(socket_id)
            && owner != environment_id
        {
            return Err(RpcError::Contract(CoreContractError::Conflict {
                reason: "socket_id is already attached to another environment".into(),
            }));
        }

        if let Some(current) = self.active_sockets.get(environment_id)
            && current.socket_id == socket_id
        {
            return Ok(RpcAttachOutcome {
                environment_id: environment_id.to_owned(),
                socket_id: socket_id.to_owned(),
                attachment_epoch: current.attachment_epoch,
                previous_socket: None,
            });
        }

        let next_epoch = self.next_attachment_epoch.checked_add(1).ok_or_else(|| {
            RpcError::Contract(CoreContractError::Internal {
                reason: "socket attachment epoch counter exhausted".into(),
            })
        })?;

        let previous_socket = self
            .active_sockets
            .get(environment_id)
            .cloned()
            .map(|prev| {
                self.teardown_socket_inner(
                    environment_id,
                    &prev.socket_id,
                    prev.attachment_epoch,
                    false,
                )
            });

        self.next_attachment_epoch = next_epoch;
        self.active_sockets.insert(
            environment_id.to_owned(),
            ActiveAttachment {
                socket_id: socket_id.to_owned(),
                attachment_epoch: next_epoch,
            },
        );
        self.socket_owners
            .insert(socket_id.to_owned(), environment_id.to_owned());

        Ok(RpcAttachOutcome {
            environment_id: environment_id.to_owned(),
            socket_id: socket_id.to_owned(),
            attachment_epoch: next_epoch,
            previous_socket,
        })
    }

    /// Clear a prior `4401` revocation latch after explicit re-authentication or re-pairing.
    pub fn clear_revocation(&mut self, environment_id: &str) -> Result<bool, RpcError> {
        validate_identifier("environment_id", environment_id)?;
        Ok(self.revoked_environments.remove(environment_id))
    }

    /// Check whether `environment_id` is currently latched as revoked (`4401`).
    pub fn is_revoked(&self, environment_id: &str) -> bool {
        self.revoked_environments.contains(environment_id)
    }

    /// Allocate a monotonic correlation ID (`reqId`), register its deadline at `now_ms`, and encode
    /// the outbound frame while keeping `client_request_id` (idempotency) separate from correlation.
    pub fn begin_request(
        &mut self,
        spec: &RpcRequestSpec,
        socket_id: &str,
        attachment_epoch: u64,
        client_request_id: Option<&str>,
        now_ms: u64,
    ) -> Result<RpcOutboundFrame, RpcError> {
        validate_identifier("environment_id", &spec.environment_id)?;
        validate_identifier("socket_id", socket_id)?;
        validate_identifier("method", &spec.method)?;

        self.ensure_active_attachment(&spec.environment_id, socket_id, attachment_epoch)?;

        // Reap any already-expired deadlines so stale pending slots never starve active hosts.
        let _ = self.expire_deadlines(now_ms);

        let env_pending = self
            .pending
            .values()
            .filter(|req| req.environment_id == spec.environment_id)
            .count();
        if env_pending >= self.config.max_pending_per_env {
            return Err(RpcError::Contract(CoreContractError::CapacityExceeded {
                resource: "rpc_pending_requests_per_env".into(),
                limit: self.config.max_pending_per_env as u64,
            }));
        }

        if self.pending.len() >= self.config.max_pending_requests {
            return Err(RpcError::Contract(CoreContractError::CapacityExceeded {
                resource: "rpc_pending_requests".into(),
                limit: self.config.max_pending_requests as u64,
            }));
        }

        let timeout_ms = spec.timeout_ms.unwrap_or(self.config.default_timeout_ms);
        if timeout_ms == 0 || timeout_ms > self.config.max_timeout_ms {
            return Err(RpcError::InvalidRequest {
                field: "timeout_ms".into(),
                reason: format!("must be in 1..={}", self.config.max_timeout_ms),
            });
        }

        let next_seq = self.next_request_seq.checked_add(1).ok_or_else(|| {
            RpcError::Contract(CoreContractError::Internal {
                reason: "RPC request sequence counter exhausted".into(),
            })
        })?;
        let request_id = format!("rpc-{next_seq}");

        let payload_json = encode_request_frame(
            self.config.wire_protocol,
            &request_id,
            client_request_id,
            &spec.method,
            &spec.params_json,
            self.config.max_frame_bytes,
        )?;

        self.next_request_seq = next_seq;
        let deadline_ms = now_ms.saturating_add(timeout_ms);
        self.pending.insert(
            request_id.clone(),
            PendingRequest {
                request_id: request_id.clone(),
                environment_id: spec.environment_id.clone(),
                socket_id: socket_id.to_owned(),
                attachment_epoch,
                method: spec.method.clone(),
                deadline_ms,
                timeout_ms,
            },
        );

        Ok(RpcOutboundFrame {
            environment_id: spec.environment_id.clone(),
            socket_id: socket_id.to_owned(),
            attachment_epoch,
            request_id: Some(request_id),
            client_request_id: client_request_id.map(str::to_owned),
            subscription_id: None,
            payload_json,
        })
    }

    /// Cancel an in-flight request by `request_id`.
    pub fn cancel_request(&mut self, request_id: &str) -> Option<RpcFailedRequest> {
        let entry = self.pending.remove(request_id)?;
        Some(RpcFailedRequest {
            request_id: entry.request_id.clone(),
            environment_id: entry.environment_id,
            socket_id: entry.socket_id,
            attachment_epoch: entry.attachment_epoch,
            method: entry.method,
            error: RpcError::Cancelled {
                request_id: entry.request_id,
            },
        })
    }

    /// Fail all pending requests whose deadline has been reached (`now_ms >= deadline_ms`).
    pub fn expire_deadlines(&mut self, now_ms: u64) -> Vec<RpcFailedRequest> {
        let expired_ids: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, req)| now_ms >= req.deadline_ms)
            .map(|(id, _)| id.clone())
            .collect();
        let mut failed = Vec::with_capacity(expired_ids.len());
        for id in expired_ids {
            if let Some(entry) = self.pending.remove(&id) {
                failed.push(RpcFailedRequest {
                    request_id: entry.request_id.clone(),
                    environment_id: entry.environment_id,
                    socket_id: entry.socket_id,
                    attachment_epoch: entry.attachment_epoch,
                    method: entry.method,
                    error: RpcError::Timeout {
                        request_id: entry.request_id,
                        timeout_ms: entry.timeout_ms,
                    },
                });
            }
        }
        failed
    }

    /// Register a stream subscription on the active attachment and emit its outbound subscribe frame.
    pub fn subscribe(
        &mut self,
        scope_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
        topic: StreamTopic,
        params_json: Option<&str>,
    ) -> Result<RpcOutboundFrame, RpcError> {
        validate_identifier("environment_id", &topic.environment_id)?;
        validate_identifier("socket_id", socket_id)?;
        validate_identifier("scope_id", scope_id)?;
        self.ensure_active_attachment(&topic.environment_id, socket_id, attachment_epoch)?;

        let desired_key = DesiredSubKey {
            scope_id: scope_id.to_owned(),
            environment_id: topic.environment_id.clone(),
            topic: topic.topic.clone(),
            params_json: params_json.map(str::to_owned),
        };
        if !self.desired_subscriptions.contains_key(&desired_key)
            && self.desired_subscriptions.len() >= self.config.max_active_subscriptions
        {
            return Err(RpcError::Contract(CoreContractError::CapacityExceeded {
                resource: "rpc_subscriptions".into(),
                limit: self.config.max_active_subscriptions as u64,
            }));
        }

        let sub = self.subscriptions.register(
            socket_id,
            attachment_epoch,
            scope_id,
            topic,
            self.config.max_active_subscriptions,
        )?;
        let payload_json = match encode_subscribe_frame(
            self.config.wire_protocol,
            &sub.subscription_id,
            &sub.topic.topic,
            sub.topic.cursor.as_deref(),
            params_json,
            self.config.max_frame_bytes,
        ) {
            Ok(encoded) => encoded,
            Err(err) => {
                self.subscriptions.remove(&sub.subscription_id);
                return Err(err);
            }
        };

        let order = if let Some(existing) = self.desired_subscriptions.get(&desired_key) {
            existing.order
        } else {
            self.next_desired_order = self.next_desired_order.saturating_add(1);
            self.next_desired_order
        };
        self.desired_subscriptions.insert(
            desired_key,
            DesiredSubscription {
                order,
                scope_id: sub.scope_id.clone(),
                topic: sub.topic.clone(),
                params_json: params_json.map(str::to_owned),
                last_subscription_id: sub.subscription_id.clone(),
            },
        );

        Ok(RpcOutboundFrame {
            environment_id: sub.environment_id,
            socket_id: sub.socket_id,
            attachment_epoch: sub.attachment_epoch,
            request_id: None,
            client_request_id: None,
            subscription_id: Some(sub.subscription_id),
            payload_json,
        })
    }

    /// Replay retained desired stream subscriptions for `environment_id` onto the currently active
    /// `(socket_id, attachment_epoch)` attachment using each subscription's latest cursor.
    ///
    /// Already-active subscriptions on this exact `(environment_id, socket_id, attachment_epoch)`
    /// are skipped so repeated calls are idempotent.
    pub fn replay_subscriptions_for_environment(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
    ) -> Result<Vec<RpcOutboundFrame>, RpcError> {
        validate_identifier("environment_id", environment_id)?;
        validate_identifier("socket_id", socket_id)?;
        self.ensure_active_attachment(environment_id, socket_id, attachment_epoch)?;

        let mut env_keys: Vec<(u64, DesiredSubKey)> = self
            .desired_subscriptions
            .iter()
            .filter(|(k, _)| k.environment_id == environment_id)
            .map(|(k, v)| (v.order, k.clone()))
            .collect();
        env_keys.sort_by(|(ord_a, key_a), (ord_b, key_b)| {
            ord_a.cmp(ord_b).then_with(|| key_a.cmp(key_b))
        });

        let mut frames = Vec::new();
        let mut applied: Vec<(DesiredSubKey, String, String)> = Vec::new();
        for (_, key) in env_keys {
            let Some(desired) = self.desired_subscriptions.get(&key).cloned() else {
                continue;
            };
            if self.subscriptions.is_active_on(
                &desired.last_subscription_id,
                environment_id,
                socket_id,
                attachment_epoch,
            ) {
                continue;
            }

            let sub = match self.subscriptions.register(
                socket_id,
                attachment_epoch,
                &desired.scope_id,
                desired.topic.clone(),
                self.config.max_active_subscriptions,
            ) {
                Ok(sub) => sub,
                Err(err) => {
                    self.rollback_replayed_subscriptions(applied);
                    return Err(err);
                }
            };

            let effective_params = match (&desired.topic.cursor, &desired.params_json) {
                (Some(_), Some(raw)) => strip_cursor_fields_from_params(&desired.topic.topic, raw)
                    .or_else(|| Some(raw.clone())),
                (_, raw) => raw.clone(),
            };

            let payload_json = match encode_subscribe_frame(
                self.config.wire_protocol,
                &sub.subscription_id,
                &sub.topic.topic,
                sub.topic.cursor.as_deref(),
                effective_params.as_deref(),
                self.config.max_frame_bytes,
            ) {
                Ok(encoded) => encoded,
                Err(err) => {
                    self.subscriptions.remove(&sub.subscription_id);
                    self.rollback_replayed_subscriptions(applied);
                    return Err(err);
                }
            };

            let prev_sub_id = desired.last_subscription_id;
            if let Some(entry) = self.desired_subscriptions.get_mut(&key) {
                entry.last_subscription_id = sub.subscription_id.clone();
            }
            applied.push((key, sub.subscription_id.clone(), prev_sub_id));

            frames.push(RpcOutboundFrame {
                environment_id: sub.environment_id,
                socket_id: sub.socket_id,
                attachment_epoch: sub.attachment_epoch,
                request_id: None,
                client_request_id: None,
                subscription_id: Some(sub.subscription_id),
                payload_json,
            });
        }
        Ok(frames)
    }

    fn rollback_replayed_subscriptions(&mut self, applied: Vec<(DesiredSubKey, String, String)>) {
        for (key, new_sub_id, prev_sub_id) in applied.into_iter().rev() {
            self.subscriptions.remove(&new_sub_id);
            if let Some(entry) = self.desired_subscriptions.get_mut(&key) {
                entry.last_subscription_id = prev_sub_id;
            }
        }
    }

    pub(crate) fn update_desired_subscription_cursor(
        &mut self,
        subscription_id: &str,
        new_cursor: String,
    ) {
        for desired in self.desired_subscriptions.values_mut() {
            if desired.last_subscription_id == subscription_id {
                desired.topic.cursor = Some(new_cursor);
                break;
            }
        }
    }

    pub(crate) fn clear_desired_subscription_cursor(&mut self, subscription_id: &str) {
        for desired in self.desired_subscriptions.values_mut() {
            if desired.last_subscription_id == subscription_id {
                desired.topic.cursor = None;
                break;
            }
        }
    }

    /// Unsubscribe one subscription by ID, returning an outbound unsubscribe frame if its attachment is active.
    pub fn unsubscribe(
        &mut self,
        subscription_id: &str,
    ) -> Result<Option<RpcOutboundFrame>, RpcError> {
        validate_identifier("subscription_id", subscription_id)?;
        self.desired_subscriptions
            .retain(|_, desired| desired.last_subscription_id != subscription_id);
        let Some(sub) = self.subscriptions.remove(subscription_id) else {
            return Ok(None);
        };
        if !self.is_attachment_active(&sub.environment_id, &sub.socket_id, sub.attachment_epoch) {
            return Ok(None);
        }
        let payload_json = encode_unsubscribe_frame(
            self.config.wire_protocol,
            &sub.subscription_id,
            self.config.max_frame_bytes,
        )?;
        Ok(Some(RpcOutboundFrame {
            environment_id: sub.environment_id,
            socket_id: sub.socket_id,
            attachment_epoch: sub.attachment_epoch,
            request_id: None,
            client_request_id: None,
            subscription_id: Some(sub.subscription_id),
            payload_json,
        }))
    }

    /// Remove every subscription belonging to `scope_id` and return outbound unsubscribe frames for active sockets.
    pub fn remove_scope(&mut self, scope_id: &str) -> Result<Vec<RpcOutboundFrame>, RpcError> {
        validate_identifier("scope_id", scope_id)?;
        self.desired_subscriptions
            .retain(|key, _| key.scope_id != scope_id);
        let removed = self.subscriptions.remove_scope(scope_id);
        let mut frames = Vec::new();
        for sub in removed {
            if self.is_attachment_active(&sub.environment_id, &sub.socket_id, sub.attachment_epoch)
            {
                let payload_json = encode_unsubscribe_frame(
                    self.config.wire_protocol,
                    &sub.subscription_id,
                    self.config.max_frame_bytes,
                )?;
                frames.push(RpcOutboundFrame {
                    environment_id: sub.environment_id,
                    socket_id: sub.socket_id,
                    attachment_epoch: sub.attachment_epoch,
                    request_id: None,
                    client_request_id: None,
                    subscription_id: Some(sub.subscription_id),
                    payload_json,
                });
            }
        }
        Ok(frames)
    }

    /// Active subscriptions currently owned by `scope_id`.
    pub fn subscriptions_for_scope(&self, scope_id: &str) -> Vec<ActiveSubscription> {
        self.subscriptions.list_for_scope(scope_id)
    }

    /// Deterministic snapshot of attached sockets, counts, and revoked environments.
    pub fn snapshot(&self) -> RpcSessionSnapshot {
        RpcSessionSnapshot {
            attached_sockets: self
                .active_sockets
                .iter()
                .map(|(env, active)| RpcAttachedSocket {
                    environment_id: env.clone(),
                    socket_id: active.socket_id.clone(),
                    attachment_epoch: active.attachment_epoch,
                })
                .collect(),
            pending_request_count: self.pending.len() as u64,
            active_subscription_count: self.subscriptions.len() as u64,
            revoked_environments: self.revoked_environments.iter().cloned().collect(),
        }
    }

    pub fn is_attachment_active(
        &self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
    ) -> bool {
        self.active_sockets
            .get(environment_id)
            .is_some_and(|active| {
                active.socket_id == socket_id && active.attachment_epoch == attachment_epoch
            })
    }

    fn ensure_active_attachment(
        &self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
    ) -> Result<(), RpcError> {
        if self.revoked_environments.contains(environment_id) {
            return Err(RpcError::Revoked {
                environment_id: environment_id.to_owned(),
            });
        }
        if !self.is_attachment_active(environment_id, socket_id, attachment_epoch) {
            return Err(RpcError::SocketNotAttached {
                environment_id: environment_id.to_owned(),
            });
        }
        Ok(())
    }
}

fn strip_cursor_fields_from_params(topic: &str, params_json: &str) -> Option<String> {
    let mut value = serde_json::from_str::<serde_json::Value>(params_json).ok()?;
    let obj = value.as_object_mut()?;
    let removed = match topic {
        "subscribe_cards" | "subscribe_thread" | "subscribe_terminal" => {
            obj.remove("after").is_some()
        }
        _ => obj.remove("cursor").is_some(),
    };
    if !removed {
        return None;
    }
    serde_json::to_string(&value).ok()
}
