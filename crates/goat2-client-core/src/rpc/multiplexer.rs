//! Pure deterministic Host WS JSON-RPC multiplexer (`M1-B`).
//!
//! Guarantees:
//! - Monotonic, collision-free request correlation IDs (`rpc-1`, `rpc-2`, ...).
//! - Strict 1:1 `socket_id` fencing per `environment_id` (stale responses and closes are dropped).
//! - Injectable-clock per-request deadlines, explicit cancellation, and close-code `4401` revocation.
//! - Subscription lifecycle (`subscribe`, `unsubscribe`, `remove_scope`) with automatic cleanup on
//!   socket replacement or teardown.

use crate::contracts::{CoreContractError, RpcRequestSpec};
use crate::rpc::codec::{
    DecodedIngressFrame, decode_ingress_frame, encode_request_frame, encode_subscribe_frame,
    encode_unsubscribe_frame, validate_identifier,
};
use crate::rpc::subscriptions::{ActiveSubscription, SubscriptionRegistry};
use crate::rpc::types::{
    RpcAttachedSocket, RpcCloseReport, RpcError, RpcFailedRequest, RpcInboundEvent,
    RpcOutboundFrame, RpcSessionConfig, RpcSessionSnapshot, StreamTopic, WS_CLOSE_REVOKED,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone)]
struct PendingRequest {
    request_id: String,
    environment_id: String,
    socket_id: String,
    method: String,
    deadline_ms: u64,
    timeout_ms: u64,
}

/// Deterministic, I/O-free Host WS JSON-RPC session multiplexer.
#[derive(Debug)]
pub struct RpcMultiplexer {
    config: RpcSessionConfig,
    next_request_seq: u64,
    active_sockets: BTreeMap<String, String>,
    revoked_environments: BTreeSet<String>,
    pending: BTreeMap<String, PendingRequest>,
    subscriptions: SubscriptionRegistry,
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
            active_sockets: BTreeMap::new(),
            revoked_environments: BTreeSet::new(),
            pending: BTreeMap::new(),
            subscriptions: SubscriptionRegistry::new(),
        })
    }

    /// Construct a multiplexer using [`RpcSessionConfig::default`].
    pub fn with_defaults() -> Self {
        Self {
            config: RpcSessionConfig::default(),
            next_request_seq: 0,
            active_sockets: BTreeMap::new(),
            revoked_environments: BTreeSet::new(),
            pending: BTreeMap::new(),
            subscriptions: SubscriptionRegistry::new(),
        }
    }

    pub fn config(&self) -> RpcSessionConfig {
        self.config
    }

    /// Attach `socket_id` as the sole active socket for `environment_id`.
    ///
    /// If another socket was previously attached for the same environment, its pending requests and
    /// subscriptions are immediately fenced and torn down, returning the resulting [`RpcCloseReport`].
    /// Attaching the same `(environment_id, socket_id)` is idempotent (`Ok(None)`).
    pub fn attach_socket(
        &mut self,
        environment_id: &str,
        socket_id: &str,
    ) -> Result<Option<RpcCloseReport>, RpcError> {
        validate_identifier("environment_id", environment_id)?;
        validate_identifier("socket_id", socket_id)?;

        if self.revoked_environments.contains(environment_id) {
            return Err(RpcError::Revoked {
                environment_id: environment_id.to_owned(),
            });
        }

        if let Some(current) = self.active_sockets.get(environment_id) {
            if current == socket_id {
                return Ok(None);
            }
            let prev_socket = current.clone();
            let report = self.teardown_socket_inner(environment_id, &prev_socket, false);
            self.active_sockets
                .insert(environment_id.to_owned(), socket_id.to_owned());
            return Ok(Some(report));
        }

        self.active_sockets
            .insert(environment_id.to_owned(), socket_id.to_owned());
        Ok(None)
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

    /// Allocate a monotonic request ID, register a deadline, and return the encoded JSON-RPC frame.
    pub fn begin_request(
        &mut self,
        spec: &RpcRequestSpec,
        socket_id: &str,
        now_ms: u64,
    ) -> Result<RpcOutboundFrame, RpcError> {
        validate_identifier("environment_id", &spec.environment_id)?;
        validate_identifier("socket_id", socket_id)?;
        validate_identifier("method", &spec.method)?;

        self.ensure_active_socket(&spec.environment_id, socket_id)?;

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
            &request_id,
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
                method: spec.method.clone(),
                deadline_ms,
                timeout_ms,
            },
        );

        Ok(RpcOutboundFrame {
            environment_id: spec.environment_id.clone(),
            socket_id: socket_id.to_owned(),
            request_id: Some(request_id),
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

    /// Register a stream subscription on the active socket and emit its outbound subscribe frame.
    pub fn subscribe(
        &mut self,
        scope_id: &str,
        socket_id: &str,
        topic: StreamTopic,
    ) -> Result<RpcOutboundFrame, RpcError> {
        validate_identifier("environment_id", &topic.environment_id)?;
        validate_identifier("socket_id", socket_id)?;
        validate_identifier("scope_id", scope_id)?;
        self.ensure_active_socket(&topic.environment_id, socket_id)?;

        let sub = self.subscriptions.register(
            socket_id,
            scope_id,
            topic,
            self.config.max_active_subscriptions,
        )?;
        let payload_json = match encode_subscribe_frame(
            &sub.subscription_id,
            &sub.topic.topic,
            sub.topic.cursor.as_deref(),
            self.config.max_frame_bytes,
        ) {
            Ok(encoded) => encoded,
            Err(err) => {
                self.subscriptions.remove(&sub.subscription_id);
                return Err(err);
            }
        };

        Ok(RpcOutboundFrame {
            environment_id: sub.environment_id,
            socket_id: sub.socket_id,
            request_id: None,
            subscription_id: Some(sub.subscription_id),
            payload_json,
        })
    }

    /// Unsubscribe one subscription by ID, returning an outbound unsubscribe frame if its socket is still active.
    pub fn unsubscribe(
        &mut self,
        subscription_id: &str,
    ) -> Result<Option<RpcOutboundFrame>, RpcError> {
        validate_identifier("subscription_id", subscription_id)?;
        let Some(sub) = self.subscriptions.remove(subscription_id) else {
            return Ok(None);
        };
        if !self.is_socket_active(&sub.environment_id, &sub.socket_id) {
            return Ok(None);
        }
        let payload_json =
            encode_unsubscribe_frame(&sub.subscription_id, self.config.max_frame_bytes)?;
        Ok(Some(RpcOutboundFrame {
            environment_id: sub.environment_id,
            socket_id: sub.socket_id,
            request_id: None,
            subscription_id: Some(sub.subscription_id),
            payload_json,
        }))
    }

    /// Remove every subscription belonging to `scope_id` and return outbound unsubscribe frames for active sockets.
    pub fn remove_scope(&mut self, scope_id: &str) -> Result<Vec<RpcOutboundFrame>, RpcError> {
        validate_identifier("scope_id", scope_id)?;
        let removed = self.subscriptions.remove_scope(scope_id);
        let mut frames = Vec::new();
        for sub in removed {
            if self.is_socket_active(&sub.environment_id, &sub.socket_id) {
                let payload_json =
                    encode_unsubscribe_frame(&sub.subscription_id, self.config.max_frame_bytes)?;
                frames.push(RpcOutboundFrame {
                    environment_id: sub.environment_id,
                    socket_id: sub.socket_id,
                    request_id: None,
                    subscription_id: Some(sub.subscription_id),
                    payload_json,
                });
            }
        }
        Ok(frames)
    }

    /// Process one raw inbound WebSocket frame fenced to `(environment_id, socket_id)`.
    pub fn handle_ingress_frame(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        raw_json: &str,
    ) -> Result<RpcInboundEvent, RpcError> {
        validate_identifier("environment_id", environment_id)?;
        validate_identifier("socket_id", socket_id)?;

        // Enforce payload size limit before parsing or routing.
        if raw_json.len() > self.config.max_frame_bytes {
            return Err(RpcError::PayloadTooLarge {
                bytes: raw_json.len() as u64,
                limit: self.config.max_frame_bytes as u64,
            });
        }

        // Strict 1:1 socket fencing: drop stale/detached socket frames immediately.
        if !self.is_socket_active(environment_id, socket_id) {
            return Ok(RpcInboundEvent::IgnoredStaleSocket {
                environment_id: environment_id.to_owned(),
                socket_id: socket_id.to_owned(),
            });
        }

        match decode_ingress_frame(raw_json, self.config.max_frame_bytes)? {
            DecodedIngressFrame::Response(envelope) => {
                let Some(entry) = self.pending.get(&envelope.request_id) else {
                    return Ok(RpcInboundEvent::IgnoredUnknownId {
                        environment_id: environment_id.to_owned(),
                        socket_id: socket_id.to_owned(),
                        id: envelope.request_id,
                    });
                };
                if entry.environment_id != environment_id || entry.socket_id != socket_id {
                    return Ok(RpcInboundEvent::IgnoredStaleSocket {
                        environment_id: environment_id.to_owned(),
                        socket_id: socket_id.to_owned(),
                    });
                }
                let method = entry.method.clone();
                self.pending.remove(&envelope.request_id);
                Ok(RpcInboundEvent::Response {
                    environment_id: environment_id.to_owned(),
                    socket_id: socket_id.to_owned(),
                    method,
                    envelope,
                })
            }
            DecodedIngressFrame::StreamEvent {
                subscription_id,
                cursor,
                payload_json,
            } => {
                let Some(sub) = self.subscriptions.match_and_update_cursor(
                    environment_id,
                    socket_id,
                    &subscription_id,
                    cursor,
                ) else {
                    return Ok(RpcInboundEvent::IgnoredUnknownId {
                        environment_id: environment_id.to_owned(),
                        socket_id: socket_id.to_owned(),
                        id: subscription_id,
                    });
                };
                Ok(RpcInboundEvent::SubscriptionEvent {
                    environment_id: sub.environment_id,
                    socket_id: sub.socket_id,
                    subscription_id: sub.subscription_id,
                    scope_id: sub.scope_id,
                    topic: sub.topic,
                    payload_json,
                })
            }
            DecodedIngressFrame::Notification {
                method,
                params_json,
            } => Ok(RpcInboundEvent::HostNotification {
                environment_id: environment_id.to_owned(),
                socket_id: socket_id.to_owned(),
                method,
                params_json,
            }),
        }
    }

    /// Handle WebSocket teardown for `(environment_id, socket_id)`.
    ///
    /// Stale closes for a non-active `socket_id` are ignored without disturbing the active socket.
    /// Close code `4401` ([`WS_CLOSE_REVOKED`]) latches the environment as revoked.
    pub fn on_socket_closed(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        close_code: Option<u16>,
    ) -> Result<RpcCloseReport, RpcError> {
        validate_identifier("environment_id", environment_id)?;
        validate_identifier("socket_id", socket_id)?;

        if !self.is_socket_active(environment_id, socket_id) {
            return Ok(RpcCloseReport {
                environment_id: environment_id.to_owned(),
                socket_id: socket_id.to_owned(),
                was_active: false,
                revoked: false,
                failed_requests: Vec::new(),
                removed_subscription_ids: Vec::new(),
            });
        }

        let revoked = close_code == Some(WS_CLOSE_REVOKED);
        Ok(self.teardown_socket_inner(environment_id, socket_id, revoked))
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
                .map(|(env, sock)| RpcAttachedSocket {
                    environment_id: env.clone(),
                    socket_id: sock.clone(),
                })
                .collect(),
            pending_request_count: self.pending.len() as u64,
            active_subscription_count: self.subscriptions.len() as u64,
            revoked_environments: self.revoked_environments.iter().cloned().collect(),
        }
    }

    fn is_socket_active(&self, environment_id: &str, socket_id: &str) -> bool {
        self.active_sockets
            .get(environment_id)
            .is_some_and(|active| active == socket_id)
    }

    fn ensure_active_socket(&self, environment_id: &str, socket_id: &str) -> Result<(), RpcError> {
        if self.revoked_environments.contains(environment_id) {
            return Err(RpcError::Revoked {
                environment_id: environment_id.to_owned(),
            });
        }
        if !self.is_socket_active(environment_id, socket_id) {
            return Err(RpcError::SocketNotAttached {
                environment_id: environment_id.to_owned(),
            });
        }
        Ok(())
    }

    fn teardown_socket_inner(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        revoked: bool,
    ) -> RpcCloseReport {
        self.active_sockets.remove(environment_id);
        if revoked {
            self.revoked_environments.insert(environment_id.to_owned());
        }

        let matching_req_ids: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, req)| req.environment_id == environment_id && req.socket_id == socket_id)
            .map(|(id, _)| id.clone())
            .collect();

        let mut failed_requests = Vec::with_capacity(matching_req_ids.len());
        for id in matching_req_ids {
            if let Some(entry) = self.pending.remove(&id) {
                let error = if revoked {
                    RpcError::Revoked {
                        environment_id: entry.environment_id.clone(),
                    }
                } else {
                    RpcError::Cancelled {
                        request_id: entry.request_id.clone(),
                    }
                };
                failed_requests.push(RpcFailedRequest {
                    request_id: entry.request_id,
                    environment_id: entry.environment_id,
                    socket_id: entry.socket_id,
                    method: entry.method,
                    error,
                });
            }
        }

        let removed_subscription_ids = self
            .subscriptions
            .remove_socket(environment_id, socket_id)
            .into_iter()
            .map(|sub| sub.subscription_id)
            .collect();

        RpcCloseReport {
            environment_id: environment_id.to_owned(),
            socket_id: socket_id.to_owned(),
            was_active: true,
            revoked,
            failed_requests,
            removed_subscription_ids,
        }
    }
}
