//! Live input to the supervised `agent-iphone` daemon over its loopback `/input` WebSocket.
//!
//! The daemon has no UDS `live_input`; taps and 60 Hz live touches go out as
//! `{"deviceId", "controlEpoch", "event"}` text messages on one persistent connection per device,
//! each answered by one JSON reply (`{"ok":false,"code":...}` when refused). Replies carry no id,
//! so a connection is only reused after a clean request/reply pair: while a request is in flight
//! the connection lives in the request's future, and a cancelled request drops (closes) it.
//!
//! An event whose outcome is unknown (write failed, reply lost or cancelled after the write)
//! taints the device: later events are refused until the backend has released HID and taken a
//! fresh observation ([`DaemonInputChannels::clear_taint`]).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_phone::{ActionEffect, LiveInputEvent, PhoneError};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

use super::native_daemon::DaemonWsEndpoint;

/// Bound on one input round trip; past it the outcome is unknown and the connection is dropped.
pub(crate) const INPUT_REPLY_TIMEOUT: Duration = Duration::from_secs(2);
const INPUT_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_REPLY_BYTES: usize = 64 * 1024;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Conn {
    endpoint: DaemonWsEndpoint,
    ws: Ws,
}

/// One serialized `/input` connection per device, plus the devices tainted by an unknown outcome.
#[derive(Default)]
pub(crate) struct DaemonInputChannels {
    conns: std::sync::Mutex<HashMap<String, Arc<Mutex<Option<Conn>>>>>,
    tainted: Arc<std::sync::Mutex<HashSet<String>>>,
    /// Per-device wait_auth fences (see `native_backend_uds::AuthFence`).
    auth_gates: std::sync::Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Devices whose challenge state could not be proven settled, with the daemon generation it
    /// happened in. They refuse waits and mutations until a later generation.
    auth_unknown: AuthUnknown,
    /// Devices with a wait_auth in progress (fence held, detached cleanup included).
    auth_in_flight: Arc<std::sync::Mutex<HashSet<String>>>,
}

/// One wait_auth's hold on a device: serializes waits and refuses agent mutations
/// on the device (the begin may still be applied). Moves into detached cleanup and drops
/// only after the challenge is proven settled or the device is marked unknown.
pub(crate) struct AuthFence {
    _gate: tokio::sync::OwnedMutexGuard<()>,
    in_flight: Arc<std::sync::Mutex<HashSet<String>>>,
    device_id: String,
}

impl Drop for AuthFence {
    fn drop(&mut self) {
        self.in_flight
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.device_id);
    }
}

/// See [`DaemonInputChannels::auth_blocked`].
pub(crate) type AuthUnknown = Arc<std::sync::Mutex<HashMap<String, u64>>>;

/// Marks the device tainted unless disarmed: covers cancellation after the message may have left.
struct InFlight {
    tainted: Arc<std::sync::Mutex<HashSet<String>>>,
    device_id: String,
    armed: bool,
}

impl InFlight {
    fn settle(mut self) {
        self.armed = false;
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        if self.armed {
            self.tainted
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(self.device_id.clone());
        }
    }
}

impl DaemonInputChannels {
    fn slot(&self, device_id: &str) -> Arc<Mutex<Option<Conn>>> {
        self.conns
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(device_id.to_owned())
            .or_default()
            .clone()
    }

    pub(crate) fn auth_unknown(&self) -> AuthUnknown {
        self.auth_unknown.clone()
    }

    /// Whether the device's challenge state is unknown in daemon `generation`; an entry from an
    /// earlier generation is cleared (that process, and anything it could still apply, is gone).
    pub(crate) fn auth_blocked(&self, device_id: &str, generation: u64) -> bool {
        let mut unknown = self.auth_unknown.lock().unwrap_or_else(|p| p.into_inner());
        match unknown.get(device_id) {
            Some(&marked) if marked == generation => true,
            Some(_) => {
                unknown.remove(device_id);
                false
            }
            None => false,
        }
    }

    /// Waits for and takes the device's wait_auth fence.
    pub(crate) async fn auth_fence(&self, device_id: &str) -> AuthFence {
        let gate = self
            .auth_gates
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .entry(device_id.to_owned())
            .or_default()
            .clone();
        let gate = gate.lock_owned().await;
        self.auth_in_flight
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(device_id.to_owned());
        AuthFence {
            _gate: gate,
            in_flight: self.auth_in_flight.clone(),
            device_id: device_id.to_owned(),
        }
    }

    /// A wait_auth holds the device (see [`AuthFence`]).
    pub(crate) fn auth_in_flight(&self, device_id: &str) -> bool {
        self.auth_in_flight
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(device_id)
    }

    /// Drops every open connection (daemon stop or restart).
    pub(crate) fn clear(&self) {
        self.conns.lock().unwrap_or_else(|p| p.into_inner()).clear();
    }

    pub(crate) fn is_tainted(&self, device_id: &str) -> bool {
        self.tainted
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(device_id)
    }

    /// Called only after HID was released and a fresh observation confirmed.
    pub(crate) fn clear_taint(&self, device_id: &str) {
        self.tainted
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(device_id);
    }

    /// Sends one live input event and returns its effect. Refusals are errors (nothing was sent);
    /// an outcome that cannot be known is `ActionEffect::Unknown` and taints the device.
    pub(crate) async fn send(
        &self,
        endpoint: &DaemonWsEndpoint,
        device_id: &str,
        control_epoch: u64,
        event: &LiveInputEvent,
    ) -> Result<ActionEffect, PhoneError> {
        if self.is_tainted(device_id) {
            return Err(PhoneError::TaintedSession {
                call_id: 0,
                reason: "a previous live input had an unknown outcome".into(),
            });
        }
        let slot = self.slot(device_id);
        let mut guard = slot.lock().await;
        // A concurrent request may have tainted the device while this one queued.
        if self.is_tainted(device_id) {
            return Err(PhoneError::TaintedSession {
                call_id: 0,
                reason: "a previous live input had an unknown outcome".into(),
            });
        }
        // Taken out of the slot for the whole request: a cancelled request drops the socket.
        let mut conn = match guard.take() {
            Some(c) if &c.endpoint == endpoint => c,
            _ => Conn {
                endpoint: endpoint.clone(),
                ws: connect(endpoint).await?,
            },
        };
        let message = json!({
            "deviceId": device_id,
            "controlEpoch": control_epoch,
            "event": event,
        })
        .to_string();
        let in_flight = InFlight {
            tainted: self.tainted.clone(),
            device_id: device_id.to_owned(),
            armed: true,
        };
        if conn.ws.send(Message::Text(message.into())).await.is_err() {
            return Ok(ActionEffect::Unknown);
        }
        let reply = tokio::time::timeout(INPUT_REPLY_TIMEOUT, next_reply(&mut conn.ws)).await;
        let Ok(Some(reply)) = reply else {
            return Ok(ActionEffect::Unknown);
        };
        let effect = reply_to_effect(&reply);
        if !matches!(effect, Ok(ActionEffect::Unknown)) {
            in_flight.settle();
            *guard = Some(conn);
        }
        effect
    }
}

async fn connect(endpoint: &DaemonWsEndpoint) -> Result<Ws, PhoneError> {
    let mut req = endpoint
        .input_url()
        .into_client_request()
        .map_err(|_| PhoneError::Transport("invalid agent-iphone input URL".into()))?;
    let auth = format!("Bearer {}", endpoint.token)
        .parse()
        .map_err(|_| PhoneError::Transport("invalid agent-iphone input token".into()))?;
    req.headers_mut()
        .insert(axum::http::header::AUTHORIZATION, auth);
    match tokio::time::timeout(
        INPUT_CONNECT_TIMEOUT,
        tokio_tungstenite::connect_async_with_config(req, None, true),
    )
    .await
    {
        Ok(Ok((ws, _))) => Ok(ws),
        _ => Err(PhoneError::Transport(
            "could not connect to the agent-iphone input channel".into(),
        )),
    }
}

/// Next JSON text reply, skipping control and binary frames; `None` when the socket closed.
async fn next_reply(ws: &mut Ws) -> Option<Value> {
    while let Some(msg) = ws.next().await {
        match msg {
            Ok(Message::Text(t)) if t.len() <= MAX_REPLY_BYTES => {
                return serde_json::from_str(t.as_str()).ok().or(Some(Value::Null));
            }
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => {}
        }
    }
    None
}

/// Maps one `/input` reply. Only an explicit `ok:true` counts as sent.
pub(crate) fn reply_to_effect(reply: &Value) -> Result<ActionEffect, PhoneError> {
    match reply.get("ok").and_then(Value::as_bool) {
        Some(true) => Ok(match reply.get("effect").and_then(Value::as_str) {
            None | Some("done") => ActionEffect::Done,
            Some("not_sent") => ActionEffect::NotSent,
            Some(_) => ActionEffect::Unknown,
        }),
        Some(false) => {
            let code = reply
                .get("code")
                .or_else(|| reply.get("errorCode"))
                .and_then(Value::as_str)
                .unwrap_or("input_refused");
            let message = reply
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or(code)
                .to_owned();
            Err(refusal_to_error(code, message))
        }
        None => Ok(ActionEffect::Unknown),
    }
}

fn refusal_to_error(code: &str, message: String) -> PhoneError {
    match code {
        "device_not_found" => PhoneError::DeviceNotFound(message),
        "invalid_input_message"
        | "invalid_argument"
        | "device_mismatch"
        | "unsupported_binary_input" => PhoneError::InvalidArgument(message),
        "stale_control_epoch" => PhoneError::StaleControlEpoch {
            expected: 0,
            current: 0,
        },
        "tainted_session" => PhoneError::TaintedSession {
            call_id: 0,
            reason: message,
        },
        "policy_denied"
        | "blocked_bundle"
        | "hard_denied_app"
        | "secure_field_requires_fill_secret"
        | "secure_element_blocked"
        | "target_covered"
        | "target_disabled"
        | "control_disabled"
        | "active_call_in_progress"
        | "incoming_call_active" => PhoneError::PolicyDenied {
            code: code.to_owned(),
            reason: message,
        },
        "unimplemented" => PhoneError::Unimplemented(message),
        "control_locked"
        | "control_paused"
        | "device_paused"
        | "emergency_stopped"
        | "missing_control_epoch"
        | "privacy_curtain_active"
        | "wait_auth_pending" => PhoneError::ControlLocked(format!("{code}: {message}")),
        _ => PhoneError::Transport(format!("{code}: {message}")),
    }
}
