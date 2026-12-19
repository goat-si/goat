//! The Socket Mode socket of a [Sidecar] (`apps/engine-helper/src/slack/socketBridge.ts`):
//! `apps.connections.open`, the WebSocket, `hello` / `disconnect` handling, reconnect with
//! backoff (and Retry-After), and the envelopes: `events_api` messages are ACKed only after the
//! host committed them (no ACK on failure or timeout, so Slack redelivers), agent signals and
//! `interactive` clicks are ACKed first, everything is deduplicated by envelope and event id.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

use super::agent_routing::{InteractionDecision, route_slack_interaction};
use super::error::SlackError;
use super::rate_limit::{MAX_RETRY_AFTER_MS, parse_retry_after_ms};
use super::redact::redact_slack_tokens;
use super::routing::{RoutingDecision, route_slack_event};
use super::sidecar::{ActiveSocket, Phase, Sidecar, now_iso, until_stopped};
use super::web_api::connections_open;

/// Bound for `apps.connections.open` and the WebSocket handshake.
const OPEN_TIMEOUT: Duration = Duration::from_secs(15);
/// `apps.connections.open` errors after which reconnecting cannot help.
const NON_RETRYABLE_OPEN_ERRORS: [&str; 5] = [
    "invalid_auth",
    "token_revoked",
    "account_inactive",
    "not_allowed_token_type",
    "missing_scope",
];

/// Why a socket's read loop ended.
enum SocketEnd {
    /// Stopped, lease lost or halted (`link_disabled`): no reconnect.
    Stopped,
    /// Slack asked for a refresh: reconnect at once.
    Refresh,
    /// The socket closed or failed: reconnect after backoff, with this reason.
    Closed(String),
}

impl Sidecar {
    /// `start`: opens the Socket Mode URL now (a failure is the caller's error) and runs the
    /// socket on its own task.
    pub async fn start(self: &Arc<Self>) -> Result<(), SlackError> {
        self.check_lease_expiry();
        match self.lock().phase {
            Phase::LeaseLost => {
                return Err(SlackError::fence(
                    "Cannot start Slack sidecar after lease loss",
                ));
            }
            Phase::Stopped => return Err(SlackError::shutdown("Sidecar is stopped")),
            _ => {}
        }
        if !self.can_continue() {
            return Ok(());
        }
        self.set_connecting();
        let url = self.open_url().await?;
        if self.can_continue() {
            tokio::spawn(self.clone().supervise(url));
        }
        Ok(())
    }

    async fn open_url(&self) -> Result<String, SlackError> {
        let mut stopped = self.stopped.subscribe();
        tokio::select! {
            opened = tokio::time::timeout(OPEN_TIMEOUT, connections_open(&self.http, &self.app_token)) => {
                opened.unwrap_or_else(|_| Err(SlackError::api(
                    "apps.connections.open",
                    "network_error",
                    "apps.connections.open timed out",
                    None,
                )))
            }
            () = until_stopped(&mut stopped) => {
                Err(SlackError::shutdown(&self.stop_reason().unwrap_or_default()))
            }
        }
    }

    /// Connects, reads, and reconnects until the connection stops, loses its lease or halts.
    async fn supervise(self: Arc<Self>, first_url: String) {
        let mut next_url = Some(first_url);
        loop {
            if !self.can_continue() {
                return;
            }
            let url = match next_url.take() {
                Some(url) => url,
                None => {
                    self.set_connecting();
                    match self.open_url().await {
                        Ok(url) => url,
                        Err(error) => {
                            let Some(min) = self.reconnect_failed(&error) else {
                                return;
                            };
                            if !self.schedule_reconnect(min).await {
                                return;
                            }
                            continue;
                        }
                    }
                }
            };
            if !self.can_continue() {
                return;
            }
            let end = match self.dial(&url).await {
                Some(Ok(socket)) => self.run_socket(socket).await,
                Some(Err(message)) => {
                    if self.is_lease_active() {
                        self.lock().last_error = Some(message.clone());
                        self.emit_error("websocket_error", &message, true);
                    }
                    SocketEnd::Closed("code_1006".into())
                }
                None => return,
            };
            match end {
                SocketEnd::Stopped => return,
                SocketEnd::Refresh => {}
                SocketEnd::Closed(reason) => {
                    if !self.can_continue() {
                        return;
                    }
                    self.lock().disconnected_reason = Some(reason);
                    if !self.schedule_reconnect(None).await {
                        return;
                    }
                }
            }
        }
    }

    /// The WebSocket handshake; `None` when the connection stopped meanwhile.
    async fn dial(
        &self,
        url: &str,
    ) -> Option<
        Result<
            tokio_tungstenite::WebSocketStream<
                tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
            >,
            String,
        >,
    > {
        let target = self.http.route(url, true);
        let mut stopped = self.stopped.subscribe();
        tokio::select! {
            dialed = tokio::time::timeout(OPEN_TIMEOUT, tokio_tungstenite::connect_async(target)) => {
                Some(match dialed {
                    Ok(Ok((socket, _))) => Ok(socket),
                    Ok(Err(err)) => Err(redact_slack_tokens(&err.to_string())),
                    Err(_) => Err("the Socket Mode handshake timed out".into()),
                })
            }
            () = until_stopped(&mut stopped) => None,
        }
    }

    /// `reconnectNow`'s failure path: reports the error; `None` stops for good, `Some(min)`
    /// reconnects after at least `min` ms.
    fn reconnect_failed(&self, error: &SlackError) -> Option<Option<u64>> {
        if self.check_lease_expiry() || !self.is_lease_active() {
            return None;
        }
        let message = error.redacted();
        self.lock().last_error = Some(message.clone());
        let non_retryable = error
            .slack_error()
            .is_some_and(|code| NON_RETRYABLE_OPEN_ERRORS.contains(&code));
        let code = match error {
            SlackError::Api { slack_error, .. } => slack_error.clone(),
            SlackError::RateLimited { .. } => "ratelimited".into(),
            _ => "reconnect_failed".into(),
        };
        self.emit_error(&code, &message, !non_retryable);
        if non_retryable {
            self.lock().phase = Phase::Error;
            self.emit_status();
            return None;
        }
        let min = match error {
            SlackError::RateLimited {
                retry_after_ms: Some(ms),
                ..
            } => Some((*ms).min(MAX_RETRY_AFTER_MS)),
            SlackError::RateLimited {
                retry_after_header, ..
            } => Some(parse_retry_after_ms(retry_after_header.as_deref(), 1_000)),
            _ => None,
        };
        Some(min)
    }

    /// `scheduleReconnect`: waits out the backoff; false when the connection stopped.
    async fn schedule_reconnect(&self, min_delay_ms: Option<u64>) -> bool {
        if !self.can_continue() {
            return false;
        }
        let attempt = {
            let mut state = self.lock();
            state.reconnect_attempt += 1;
            state.phase = Phase::Reconnecting;
            state.reconnect_attempt
        };
        self.emit_status();
        let backoff = self.reconnect.delay_ms(attempt);
        let delay = min_delay_ms.map_or(backoff, |min| backoff.max(min));
        let mut stopped = self.stopped.subscribe();
        tokio::select! {
            () = tokio::time::sleep(Duration::from_millis(delay)) => self.can_continue(),
            () = until_stopped(&mut stopped) => false,
        }
    }

    async fn run_socket(
        self: &Arc<Self>,
        socket: tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
    ) -> SocketEnd {
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
        let generation = {
            let mut state = self.lock();
            let generation = state.next_generation;
            state.next_generation += 1;
            state.socket = Some(ActiveSocket { generation });
            generation
        };
        let (mut sink, mut stream) = socket.split();
        let mut stopped = self.stopped.subscribe();
        let (end, close_reason) = loop {
            tokio::select! {
                () = until_stopped(&mut stopped) => {
                    break (SocketEnd::Stopped, Some(self.stop_reason().unwrap_or_default()));
                }
                Some(frame) = out_rx.recv() => {
                    if let Err(err) = sink.send(Message::Text(frame.into())).await {
                        self.emit_error("ack_send_failed", &err.to_string(), true);
                    }
                }
                frame = stream.next() => match frame {
                    Some(Ok(Message::Text(text))) => {
                        if let Some(end) = self.on_frame(generation, &out_tx, text.as_str()) {
                            break end;
                        }
                    }
                    Some(Ok(Message::Binary(bytes))) => {
                        if let Ok(text) = std::str::from_utf8(&bytes)
                            && let Some(end) = self.on_frame(generation, &out_tx, text)
                        {
                            break end;
                        }
                    }
                    Some(Ok(Message::Close(frame))) => {
                        let reason = frame.map_or_else(
                            || "code_1005".to_owned(),
                            |f| if f.reason.is_empty() {
                                format!("code_{}", u16::from(f.code))
                            } else {
                                redact_slack_tokens(f.reason.as_str())
                            },
                        );
                        break (SocketEnd::Closed(reason), None);
                    }
                    Some(Ok(_)) => {}
                    Some(Err(err)) => {
                        if self.is_lease_active() {
                            let message = redact_slack_tokens(&err.to_string());
                            self.lock().last_error = Some(message.clone());
                            self.emit_error("websocket_error", &message, true);
                        }
                        break (SocketEnd::Closed("code_1006".into()), None);
                    }
                    None => break (SocketEnd::Closed("code_1006".into()), None),
                },
            }
        };
        {
            let mut state = self.lock();
            if state
                .socket
                .as_ref()
                .is_some_and(|s| s.generation == generation)
            {
                state.socket = None;
            }
        }
        if let Some(reason) = close_reason {
            // Close frame reasons are at most 123 bytes.
            let mut reason = reason;
            while reason.len() > 123 {
                reason.pop();
            }
            let frame = CloseFrame {
                code: CloseCode::Normal,
                reason: reason.into(),
            };
            let _ = sink.send(Message::Close(Some(frame))).await;
        }
        end
    }

    /// One frame from Slack; `Some` when the socket must end (with a close frame reason).
    fn on_frame(
        self: &Arc<Self>,
        generation: u64,
        out: &mpsc::UnboundedSender<String>,
        raw: &str,
    ) -> Option<(SocketEnd, Option<String>)> {
        if self.check_lease_expiry() || !self.is_lease_active() {
            return None;
        }
        let Ok(parsed) = serde_json::from_str::<Value>(raw) else {
            self.emit_error(
                "invalid_envelope_json",
                "Received non-JSON Socket Mode frame",
                true,
            );
            return None;
        };
        let envelope = parsed.as_object()?;
        let kind = envelope.get("type").and_then(Value::as_str)?;
        let envelope_id = envelope
            .get("envelope_id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
        match kind {
            "hello" => {
                self.on_hello(envelope);
                None
            }
            "disconnect" => self.on_disconnect(envelope),
            "events_api" => {
                let payload = envelope.get("payload").cloned().unwrap_or(Value::Null);
                tokio::spawn(self.clone().on_events_api(
                    generation,
                    out.clone(),
                    payload,
                    envelope_id,
                ));
                None
            }
            "interactive" => {
                let payload = envelope.get("payload").cloned().unwrap_or(Value::Null);
                self.on_interactive(generation, out, &payload, envelope_id);
                None
            }
            _ => {
                if let Some(id) = envelope_id {
                    self.record_and_ack(generation, out, &id);
                }
                None
            }
        }
    }

    fn on_hello(&self, envelope: &Map<String, Value>) {
        {
            let mut state = self.lock();
            if let Some(time) = envelope
                .get("connection_info")
                .and_then(|info| info.get("approximate_connection_time"))
                .and_then(Value::as_number)
                .filter(|n| n.as_f64().is_some_and(|v| v.is_finite() && v >= 0.0))
            {
                state.approximate_connection_time = Some(time.clone());
            }
            state.phase = Phase::Connected;
            state.reconnect_attempt = 0;
            state.last_error = None;
            state.disconnected_reason = None;
            state.last_connected_at = Some(now_iso());
        }
        self.emit_status();
    }

    fn on_disconnect(&self, envelope: &Map<String, Value>) -> Option<(SocketEnd, Option<String>)> {
        let reason = envelope
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let safe = redact_slack_tokens(reason);
        let link_disabled = reason == "link_disabled";
        self.emit(json!({
            "type": "disconnect_notice",
            "connectionId": self.connection_id,
            "reason": safe,
            "reconnecting": !link_disabled,
        }));
        if link_disabled {
            {
                let mut state = self.lock();
                state.phase = Phase::Error;
                state.last_error = Some("link_disabled".into());
                state.disconnected_reason = Some(safe);
            }
            self.emit_error(
                "link_disabled",
                "Slack Socket Mode link was disabled; halting reconnect",
                false,
            );
            self.emit_status();
            return Some((SocketEnd::Stopped, Some("link_disabled".into())));
        }
        {
            let mut state = self.lock();
            state.phase = Phase::Reconnecting;
            state.disconnected_reason = Some(safe.clone());
            state.reconnect_attempt = 0;
        }
        self.emit_status();
        Some((SocketEnd::Refresh, Some(safe)))
    }

    /// Sends an ACK on the socket that delivered the envelope, while it is still the active one.
    fn send_ack(&self, generation: u64, out: &mpsc::UnboundedSender<String>, envelope_id: &str) {
        if self.check_lease_expiry() || !self.is_lease_active() {
            return;
        }
        let current = self
            .lock()
            .socket
            .as_ref()
            .is_some_and(|s| s.generation == generation);
        if current {
            // A closed socket drops the frame (the helper skipped sockets that were not OPEN).
            let _ = out.send(json!({ "envelope_id": envelope_id }).to_string());
        }
    }

    fn record_and_ack(
        &self,
        generation: u64,
        out: &mpsc::UnboundedSender<String>,
        envelope_id: &str,
    ) -> bool {
        let duplicate = {
            let max = self.max_dedup;
            self.lock().seen_envelopes.record(envelope_id, max)
        };
        self.send_ack(generation, out, envelope_id);
        duplicate
    }

    fn on_interactive(
        &self,
        generation: u64,
        out: &mpsc::UnboundedSender<String>,
        payload: &Value,
        envelope_id: Option<String>,
    ) {
        let Some(id) = envelope_id else {
            return;
        };
        let duplicate = self.record_and_ack(generation, out, &id);
        if duplicate || !self.emit_agent_events {
            return;
        }
        let (team_id, allow_external) = {
            let state = self.lock();
            (
                state.routing.team_id.clone(),
                state.routing.allow_external_users,
            )
        };
        if let InteractionDecision::Interaction(notice) =
            route_slack_interaction(payload, &team_id, allow_external)
        {
            let mut event = serde_json::to_value(notice).unwrap_or(Value::Null);
            if let Some(fields) = event.as_object_mut() {
                fields.insert("type".into(), json!("interaction"));
                fields.insert("connectionId".into(), json!(self.connection_id));
                fields.insert("leaseSeq".into(), json!(self.lease_seq()));
                fields.insert("envelopeId".into(), json!(id));
                self.emit(event);
            }
        }
    }

    fn scoped(&self, kind: &str, notice: Value) -> Value {
        let mut event = notice;
        if let Some(fields) = event.as_object_mut() {
            fields.insert("type".into(), json!(kind));
            fields.insert("connectionId".into(), json!(self.connection_id));
            fields.insert("leaseSeq".into(), json!(self.lease_seq()));
        }
        event
    }

    fn inbound_envelope(&self, mut envelope: Value, envelope_id: Option<&str>) -> Value {
        if let Some(fields) = envelope.as_object_mut() {
            fields.insert("connectionId".into(), json!(self.connection_id));
            fields.insert("leaseSeq".into(), json!(self.lease_seq()));
            fields.insert("envelopeId".into(), json!(envelope_id.unwrap_or_default()));
            fields.insert("receivedAt".into(), json!(now_iso()));
        }
        envelope
    }

    async fn on_events_api(
        self: Arc<Self>,
        generation: u64,
        out: mpsc::UnboundedSender<String>,
        payload: Value,
        envelope_id: Option<String>,
    ) {
        if self.check_lease_expiry() || !self.is_lease_active() {
            return;
        }
        // Check, route and claim under one lock (the helper does all of it before its first
        // await): a duplicate delivered meanwhile sees the claim and waits for redelivery.
        let (decision, already_seen) = {
            let mut state = self.lock();
            if let Some(id) = &envelope_id {
                if state.seen_envelopes.contains(id) {
                    (None, true)
                } else if state.in_flight.contains(id) {
                    return;
                } else {
                    let decision = route_slack_event(&payload, &state.routing, &state.tracked);
                    if matches!(
                        decision,
                        RoutingDecision::Route(_)
                            | RoutingDecision::AppEventOnly(_)
                            | RoutingDecision::ReactionAdded(_)
                            | RoutingDecision::Revocation { .. }
                    ) {
                        state.in_flight.insert(id.clone());
                    }
                    (Some(decision), false)
                }
            } else {
                (
                    Some(route_slack_event(&payload, &state.routing, &state.tracked)),
                    false,
                )
            }
        };
        let Some(decision) = decision else {
            if already_seen && let Some(id) = &envelope_id {
                self.send_ack(generation, &out, id);
            }
            return;
        };
        let signal = match &decision {
            RoutingDecision::Ignore(_) => {
                if let Some(id) = &envelope_id
                    && !self.check_lease_expiry()
                    && self.is_lease_active()
                {
                    self.record_and_ack(generation, &out, id);
                }
                return;
            }
            RoutingDecision::AgentSessionStopped(notice) => Some((
                "agent_session_stopped",
                notice.event_id.clone(),
                serde_json::to_value(notice).unwrap_or(Value::Null),
            )),
            RoutingDecision::SurfaceOpened(notice) => Some((
                "surface_opened",
                notice.event_id.clone(),
                serde_json::to_value(notice).unwrap_or(Value::Null),
            )),
            _ => None,
        };
        if let Some((kind, event_id, notice)) = signal {
            // ACK first: a signal, not a message; Slack retries reuse the event_id.
            if let Some(id) = &envelope_id {
                self.record_and_ack(generation, &out, id);
            }
            let seen = {
                let max = self.max_dedup;
                self.lock().seen_events.record(&event_id, max)
            };
            if !seen && self.emit_agent_events {
                self.emit(self.scoped(kind, notice));
            }
            return;
        }
        let claim = InFlight {
            sidecar: &self,
            envelope_id: envelope_id.as_deref(),
        };
        let handed = self
            .hand_off_decision(decision, envelope_id.as_deref())
            .await;
        if let Err(message) = handed {
            drop(claim);
            // No ACK and no dedup record: Slack redelivers.
            if self.is_lease_active() {
                self.emit_error("inbound_handoff_failed", &message, true);
            }
            return;
        }
        let active = !self.check_lease_expiry() && self.is_lease_active();
        let Some(id) = claim.settle(active) else {
            return;
        };
        if active {
            self.send_ack(generation, &out, id);
        }
    }

    /// Hands a message (or a revocation) to the host within the ACK window.
    async fn hand_off_decision(
        &self,
        decision: RoutingDecision,
        envelope_id: Option<&str>,
    ) -> Result<(), String> {
        let work = async {
            match decision {
                RoutingDecision::Revocation { kind, event_time } => {
                    let mut event = json!({
                        "type": "revocation",
                        "connectionId": self.connection_id,
                        "kind": kind,
                    });
                    if let Some(time) = event_time {
                        event["eventTime"] = Value::Number(time);
                    }
                    self.emit(event);
                    Ok(())
                }
                RoutingDecision::Route(routed) => {
                    let envelope = serde_json::to_value(&routed).map_err(|e| e.to_string())?;
                    self.hooks
                        .hand_off(self.inbound_envelope(envelope, envelope_id))
                        .await
                }
                RoutingDecision::AppEventOnly(routed) => {
                    let mut envelope = serde_json::to_value(&routed).map_err(|e| e.to_string())?;
                    envelope["appEventKind"] = json!("message");
                    self.hooks
                        .hand_off(self.inbound_envelope(envelope, envelope_id))
                        .await
                }
                RoutingDecision::ReactionAdded(reaction) => {
                    let envelope = json!({
                        "appEventKind": "reaction_added",
                        "surface": "reaction",
                        "isDirectMessage": false,
                        "text": format!(":{}:", reaction.reaction),
                        "reaction": reaction.reaction,
                        "itemChannel": reaction.channel_id,
                        "itemTs": reaction.item_ts,
                        "dedup": {
                            "teamId": reaction.team_id,
                            "channelId": reaction.channel_id,
                            "userId": reaction.user_id,
                            "messageTs": reaction.item_ts,
                            "conversationKey": format!(
                                "{}:{}:{}",
                                reaction.team_id, reaction.channel_id, reaction.item_ts
                            ),
                        },
                    });
                    self.hooks
                        .hand_off(self.inbound_envelope(envelope, envelope_id))
                        .await
                }
                _ => Ok(()),
            }
        };
        let mut stopped = self.stopped.subscribe();
        let timeout_ms = self.ack_timeout.as_millis();
        tokio::select! {
            done = work => done,
            () = tokio::time::sleep(self.ack_timeout) => {
                Err(format!("Slack inbound handoff timed out after {timeout_ms}ms"))
            }
            () = until_stopped(&mut stopped) => {
                let reason = self.lock().disconnected_reason.clone().unwrap_or_else(|| "lease_lost".into());
                Err(SlackError::shutdown(&reason).redacted())
            }
        }
    }
}

/// An envelope claimed for a host handoff: released on failure or cancellation, or turned into a
/// dedup record in the same lock once the host committed it (no window for a second handoff).
struct InFlight<'a> {
    sidecar: &'a Sidecar,
    envelope_id: Option<&'a str>,
}

impl<'a> InFlight<'a> {
    /// Releases the claim; records the envelope as seen when `commit`. Returns the envelope id.
    fn settle(mut self, commit: bool) -> Option<&'a str> {
        let id = self.envelope_id.take()?;
        let max = self.sidecar.max_dedup;
        let mut state = self.sidecar.lock();
        state.in_flight.remove(id);
        if commit {
            state.seen_envelopes.record(id, max);
        }
        Some(id)
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.envelope_id.take() {
            self.sidecar.lock().in_flight.remove(id);
        }
    }
}
