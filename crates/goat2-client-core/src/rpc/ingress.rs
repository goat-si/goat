//! Ingress routing and socket-teardown methods for [`crate::rpc::RpcMultiplexer`] (`M1-B`).

use crate::rpc::codec::{
    DecodedIngressFrame, decode_ingress_frame, expected_host_ws_reply_type, validate_identifier,
};
use crate::rpc::multiplexer::RpcMultiplexer;
use crate::rpc::types::{
    RpcCloseReport, RpcError, RpcFailedRequest, RpcInboundEvent, RpcWireProtocol, WS_CLOSE_REVOKED,
};

/// The refusal reason of a node that no longer lists this device (Pen `session.go` `RefusedUnlisted`).
const REFUSAL_UNLISTED: &str = "unlisted";

impl RpcMultiplexer {
    /// Process one raw inbound WebSocket frame fenced to `(environment_id, socket_id, attachment_epoch)`.
    pub fn handle_ingress_frame(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
        raw_json: &str,
    ) -> Result<RpcInboundEvent, RpcError> {
        validate_identifier("environment_id", environment_id)?;
        validate_identifier("socket_id", socket_id)?;

        if raw_json.len() > self.config.max_frame_bytes {
            return Err(RpcError::PayloadTooLarge {
                bytes: raw_json.len() as u64,
                limit: self.config.max_frame_bytes as u64,
            });
        }

        if !self.is_attachment_active(environment_id, socket_id, attachment_epoch) {
            return Ok(RpcInboundEvent::IgnoredStaleSocket {
                environment_id: environment_id.to_owned(),
                socket_id: socket_id.to_owned(),
                attachment_epoch,
            });
        }

        match decode_ingress_frame(
            self.config.wire_protocol,
            raw_json,
            self.config.max_frame_bytes,
        )? {
            DecodedIngressFrame::Response {
                frame_type,
                envelope,
            } => {
                let Some(entry) = self.pending.get(&envelope.request_id) else {
                    return Ok(RpcInboundEvent::IgnoredUnknownId {
                        environment_id: environment_id.to_owned(),
                        socket_id: socket_id.to_owned(),
                        attachment_epoch,
                        id: envelope.request_id,
                    });
                };
                if entry.environment_id != environment_id
                    || entry.socket_id != socket_id
                    || entry.attachment_epoch != attachment_epoch
                {
                    return Ok(RpcInboundEvent::IgnoredStaleSocket {
                        environment_id: environment_id.to_owned(),
                        socket_id: socket_id.to_owned(),
                        attachment_epoch,
                    });
                }
                if self.config.wire_protocol == RpcWireProtocol::HostWs
                    && let Some(ref ft) = frame_type
                    && ft != "command_result"
                    && ft != "error"
                    && expected_host_ws_reply_type(&entry.method) != Some(ft.as_str())
                {
                    self.pending.remove(&envelope.request_id);
                    return Err(RpcError::MalformedFrame {
                        reason: "unexpected HostWs reply type for pending request".into(),
                    });
                }
                let method = entry.method.clone();
                self.pending.remove(&envelope.request_id);
                Ok(RpcInboundEvent::Response {
                    environment_id: environment_id.to_owned(),
                    socket_id: socket_id.to_owned(),
                    attachment_epoch,
                    method,
                    envelope,
                })
            }
            DecodedIngressFrame::Progress {
                request_id,
                frame_type,
                payload_json,
            } => {
                let Some(entry) = self.pending.get(&request_id) else {
                    return Ok(RpcInboundEvent::IgnoredUnknownId {
                        environment_id: environment_id.to_owned(),
                        socket_id: socket_id.to_owned(),
                        attachment_epoch,
                        id: request_id,
                    });
                };
                if entry.environment_id != environment_id
                    || entry.socket_id != socket_id
                    || entry.attachment_epoch != attachment_epoch
                {
                    return Ok(RpcInboundEvent::IgnoredStaleSocket {
                        environment_id: environment_id.to_owned(),
                        socket_id: socket_id.to_owned(),
                        attachment_epoch,
                    });
                }
                // Non-terminal progress: keep pending request active until terminal command_result/error.
                Ok(RpcInboundEvent::RequestProgress {
                    environment_id: environment_id.to_owned(),
                    socket_id: socket_id.to_owned(),
                    attachment_epoch,
                    request_id,
                    method: entry.method.clone(),
                    frame_type,
                    payload_json,
                })
            }
            DecodedIngressFrame::StreamEvent {
                subscription_id,
                frame_type,
                cursor,
                payload_json,
            } => {
                let is_full_reset = frame_type == "thread_reset"
                    || (frame_type == "cards_reset" && !payload_json.contains("\"machine\""));
                let Some(mut sub) = self.subscriptions.match_and_update_cursor(
                    environment_id,
                    socket_id,
                    attachment_epoch,
                    &subscription_id,
                    cursor.clone(),
                ) else {
                    return Ok(RpcInboundEvent::IgnoredUnknownId {
                        environment_id: environment_id.to_owned(),
                        socket_id: socket_id.to_owned(),
                        attachment_epoch,
                        id: subscription_id,
                    });
                };
                if is_full_reset {
                    self.subscriptions.clear_cursor(&sub.subscription_id);
                    self.clear_desired_subscription_cursor(&sub.subscription_id);
                    sub.topic.cursor = None;
                } else if cursor.is_some()
                    && let Some(merged_cursor) = sub.topic.cursor.clone()
                {
                    self.update_desired_subscription_cursor(&sub.subscription_id, merged_cursor);
                }
                Ok(RpcInboundEvent::SubscriptionEvent {
                    environment_id: sub.environment_id,
                    socket_id: sub.socket_id,
                    attachment_epoch: sub.attachment_epoch,
                    subscription_id: sub.subscription_id,
                    scope_id: sub.scope_id,
                    frame_type,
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
                attachment_epoch,
                method,
                params_json,
            }),
        }
    }

    /// Handle WebSocket teardown for `(environment_id, socket_id, attachment_epoch)`.
    ///
    /// Stale closes (including A->B->A reuse with an older `attachment_epoch`) are ignored without
    /// disturbing or revoking the replacement socket.
    pub fn on_socket_closed(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
        close_code: Option<u16>,
    ) -> Result<RpcCloseReport, RpcError> {
        self.on_socket_closed_with_refusal(
            environment_id,
            socket_id,
            attachment_epoch,
            close_code,
            None,
        )
    }

    /// [Self::on_socket_closed] with the node's authenticated refusal reason, when it gave one.
    ///
    /// Only a `4401` close refused as [REFUSAL_UNLISTED] latches revocation: the machine no longer
    /// lists this device. A plain `4401` and `"unregistered"` mean GOAT there quit, restarts or
    /// updates, so the next socket must still attach (Pen `session.go` `RefusedUnregistered`).
    pub fn on_socket_closed_with_refusal(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
        close_code: Option<u16>,
        refusal_reason: Option<&str>,
    ) -> Result<RpcCloseReport, RpcError> {
        validate_identifier("environment_id", environment_id)?;
        validate_identifier("socket_id", socket_id)?;

        if !self.is_attachment_active(environment_id, socket_id, attachment_epoch) {
            return Ok(RpcCloseReport {
                environment_id: environment_id.to_owned(),
                socket_id: socket_id.to_owned(),
                attachment_epoch,
                was_active: false,
                revoked: false,
                failed_requests: Vec::new(),
                removed_subscription_ids: Vec::new(),
            });
        }

        let revoked =
            close_code == Some(WS_CLOSE_REVOKED) && refusal_reason == Some(REFUSAL_UNLISTED);
        Ok(self.teardown_socket_inner(environment_id, socket_id, attachment_epoch, revoked))
    }

    pub(crate) fn teardown_socket_inner(
        &mut self,
        environment_id: &str,
        socket_id: &str,
        attachment_epoch: u64,
        revoked: bool,
    ) -> RpcCloseReport {
        self.active_sockets.remove(environment_id);
        if self
            .socket_owners
            .get(socket_id)
            .is_some_and(|owner| owner == environment_id)
        {
            self.socket_owners.remove(socket_id);
        }
        if revoked {
            self.revoked_environments.insert(environment_id.to_owned());
        }

        let matching_req_ids: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, req)| {
                req.environment_id == environment_id
                    && req.socket_id == socket_id
                    && req.attachment_epoch == attachment_epoch
            })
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
                    attachment_epoch: entry.attachment_epoch,
                    method: entry.method,
                    error,
                });
            }
        }

        let removed_subscription_ids = self
            .subscriptions
            .remove_socket(environment_id, socket_id, attachment_epoch)
            .into_iter()
            .map(|sub| sub.subscription_id)
            .collect();

        RpcCloseReport {
            environment_id: environment_id.to_owned(),
            socket_id: socket_id.to_owned(),
            attachment_epoch,
            was_active: true,
            revoked,
            failed_requests,
            removed_subscription_ids,
        }
    }
}

#[cfg(test)]
#[path = "tests_revocation.rs"]
mod tests_revocation;
