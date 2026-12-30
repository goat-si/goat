//! Per-socket `terminal_ws.binary/1` (`T1`) negotiation state, combined `transport_negotiate`
//! framing, atomic grant validation, and fail-closed inbound `T1` demultiplexing (`#6884`).

use std::collections::HashSet;
use std::sync::atomic::Ordering;

use goat2_client_core::domains::terminal::{
    TERMINAL_WS_BINARY_CAP, decode_terminal_output, is_terminal_binary_frame,
};
use goat2_contracts::{
    CLIENT_PING_CAP, CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP, CLIENT_WS_ZSTD_DICT_PREFIX,
};
use goat2_mobile_transport::capability::{
    CODEC_SCHEMA_BINARY_V1, FLOW_CREDIT_WINDOW_V1, MAX_OFFER_TOKENS,
};
use goat2_mobile_transport::pen::client::{
    InboundBinaryOutcome, InboundBinaryProcessor, MAX_WS_FRAME_BYTES, OutboundWsFrame,
    SocketNegotiationState, ZstdGrantMode,
};
use goat2_mobile_transport::pen::wire::close_code;
use serde_json::{Value, json};

use super::manager::guard_ffi;
use super::{PenTransportError, PenTransportManager};

const MAX_REQ_ID_BYTES: usize = 128;

/// Per-socket state tracking `terminal_ws.binary/1` alongside [`SocketNegotiationState`].
///
/// Lock order invariant: ALWAYS lock `slot.negotiation` BEFORE `slot.terminal_binary`.
#[derive(Debug, Default)]
pub(super) struct TerminalBinaryNegotiation {
    /// Outstanding combined/T1-including offer reqId owned by this module.
    offered_req_id: Option<String>,
    /// Outstanding non-T1 offer reqId sent directly through `SocketNegotiationState`.
    external_offer_req_id: Option<String>,
    offered_terminal_binary: bool,
    offered_zstd: bool,
    offered_zstd_dict: bool,
    offered_schema_binary: bool,
    offered_client_ping: bool,
    /// Latched once any matched `transport_negotiated` reply settles this socket's negotiation.
    settled: bool,
    granted: bool,
    client_ping_granted: bool,
    /// An offer with `client_ws.zstd/1` left this socket, whichever path sent it. Stays set after the reply.
    has_offered_zstd: bool,
}

impl TerminalBinaryNegotiation {
    pub(super) fn has_offered_or_granted(&self) -> bool {
        self.offered_req_id.is_some()
            || self.external_offer_req_id.is_some()
            || self.settled
            || self.granted
    }

    pub(super) fn is_granted(&self) -> bool {
        self.granted
    }

    pub(super) fn is_client_ping_granted(&self) -> bool {
        self.client_ping_granted
    }

    pub(super) fn record_zstd_offer(&mut self) {
        self.has_offered_zstd = true;
    }

    pub(super) fn has_offered_zstd(&self) -> bool {
        self.has_offered_zstd
    }

    /// Whether the host answered the offer of this socket.
    pub(super) fn is_settled(&self) -> bool {
        self.settled
    }

    pub(super) fn record_external_offer(&mut self, req_id: String) {
        self.external_offer_req_id = Some(req_id);
    }

    pub(super) fn withdraw_offer(&mut self, req_id: &str) {
        self.has_offered_zstd = false;
        if self.offered_req_id.as_deref() == Some(req_id) {
            self.offered_req_id = None;
            self.offered_terminal_binary = false;
            self.offered_zstd = false;
            self.offered_zstd_dict = false;
            self.offered_schema_binary = false;
            self.offered_client_ping = false;
        }
        if self.external_offer_req_id.as_deref() == Some(req_id) {
            self.external_offer_req_id = None;
        }
    }
}

/// Records one combined (or T1-only) `transport_negotiate` offer atomically across
/// `SocketNegotiationState` and `TerminalBinaryNegotiation`, returning the JSON text frame.
pub(super) fn record_transport_capabilities_offer(
    neg: &mut SocketNegotiationState,
    term: &mut TerminalBinaryNegotiation,
    req_id: String,
    include_zstd: bool,
    include_schema_binary: bool,
    include_terminal_binary: bool,
    include_client_ping: bool,
) -> Result<String, PenTransportError> {
    if req_id.is_empty() || req_id.len() > MAX_REQ_ID_BYTES {
        return Err(PenTransportError::InvalidArgument {
            reason: format!("offer reqId must be 1..={MAX_REQ_ID_BYTES} bytes"),
        });
    }
    if !include_zstd && !include_schema_binary && !include_terminal_binary && !include_client_ping {
        return Err(PenTransportError::InvalidArgument {
            reason: "at least one transport capability must be offered".into(),
        });
    }
    if term.has_offered_or_granted()
        || neg.schema_binary_granted()
        || neg.zstd_mode() != ZstdGrantMode::Off
    {
        return Err(PenTransportError::InvalidArgument {
            reason: "transport already offered".into(),
        });
    }

    let base_frame = if include_zstd {
        Some(
            neg.record_zstd_offer(req_id.clone(), include_schema_binary)
                .map_err(|e| PenTransportError::InvalidArgument {
                    reason: e.to_string(),
                })?,
        )
    } else if include_schema_binary {
        Some(
            neg.record_schema_binary_offer(req_id.clone())
                .map_err(|e| PenTransportError::InvalidArgument {
                    reason: e.to_string(),
                })?,
        )
    } else {
        None
    };

    let mut switches = Vec::new();
    if include_terminal_binary {
        switches.push(TERMINAL_WS_BINARY_CAP);
    }
    if include_client_ping {
        switches.push(CLIENT_PING_CAP);
    }
    let frame = match base_frame {
        Some(raw) if !switches.is_empty() => {
            let mut val: Value = serde_json::from_str(&raw).map_err(|e| {
                neg.withdraw_offer(&req_id);
                PenTransportError::Internal {
                    reason: format!("invalid transport_negotiate frame: {e}"),
                }
            })?;
            if let Some(arr) = val.get_mut("offer").and_then(Value::as_array_mut) {
                arr.extend(switches.iter().map(|cap| json!(cap)));
            }
            val.to_string()
        }
        Some(raw) => raw,
        None => json!({
            "type": "transport_negotiate",
            "reqId": req_id,
            "offer": switches,
        })
        .to_string(),
    };

    if include_terminal_binary || include_client_ping {
        term.offered_req_id = Some(req_id);
        term.offered_terminal_binary = include_terminal_binary;
        term.offered_client_ping = include_client_ping;
        term.offered_zstd = include_zstd;
        term.offered_zstd_dict = include_zstd;
        term.offered_schema_binary = include_schema_binary;
    } else {
        term.record_external_offer(req_id);
    }
    if include_zstd {
        term.record_zstd_offer();
    }
    Ok(frame)
}

/// Synchronously observes an inbound `transport_negotiated` JSON text frame BEFORE reading the
/// next WebSocket frame, validating combined `Z1`/`SchemaBinary`/`terminal_ws.binary/1` grants
/// atomically and enforcing mutual exclusion between SchemaBinary and `terminal_ws.binary/1`.
pub(super) fn observe_socket_text_grant(
    neg: &mut SocketNegotiationState,
    term: &mut TerminalBinaryNegotiation,
    text: &str,
) {
    let Some(expected_req_id) = term.offered_req_id.clone() else {
        if let Some(ext_req_id) = term.external_offer_req_id.clone()
            && text.contains("transport_negotiated")
            && let Ok(val) = serde_json::from_str::<Value>(text)
            && val.get("type").and_then(Value::as_str) == Some("transport_negotiated")
            && val.get("reqId").and_then(Value::as_str) == Some(ext_req_id.as_str())
        {
            term.external_offer_req_id = None;
            term.settled = true;
        }
        neg.observe_text_grant(text);
        return;
    };
    if !text.contains("transport_negotiated") {
        return;
    }
    #[derive(serde::Deserialize)]
    struct Reply {
        #[serde(rename = "type")]
        msg_type: String,
        #[serde(rename = "reqId")]
        req_id: String,
        #[serde(default)]
        granted: Vec<String>,
        #[serde(default)]
        error: Option<String>,
        #[serde(default, rename = "dictMismatch")]
        dict_mismatch: bool,
    }
    let Ok(reply) = serde_json::from_str::<Reply>(text) else {
        // An answer to this offer that nobody can read grants nothing, and no other one follows.
        let is_answer = serde_json::from_str::<Value>(text).is_ok_and(|reply| {
            reply["type"] == "transport_negotiated" && reply["reqId"] == expected_req_id.as_str()
        });
        if is_answer {
            let has_offered_zstd = term.has_offered_zstd;
            term.withdraw_offer(&expected_req_id);
            term.has_offered_zstd = has_offered_zstd;
            term.settled = true;
            *neg = SocketNegotiationState::default();
        }
        return;
    };
    if reply.msg_type != "transport_negotiated" || reply.req_id != expected_req_id {
        return;
    }

    // Consume pending offer slot and latch `settled = true` so no second offer can ever be sent
    // on this socket after a matched host `transport_negotiated` reply.
    let offered_terminal = term.offered_terminal_binary;
    let offered_zstd = term.offered_zstd;
    let offered_zstd_dict = term.offered_zstd_dict;
    let offered_sb = term.offered_schema_binary;
    let offered_ping = term.offered_client_ping;
    term.offered_req_id = None;
    term.offered_terminal_binary = false;
    term.offered_zstd = false;
    term.offered_zstd_dict = false;
    term.offered_schema_binary = false;
    term.offered_client_ping = false;
    term.settled = true;

    if reply.error.is_some() {
        *neg = SocketNegotiationState::default();
        return;
    }

    // Enforce token count ceiling and reject duplicate or unoffered tokens atomically.
    if reply.granted.len() > MAX_OFFER_TOKENS {
        *neg = SocketNegotiationState::default();
        return;
    }
    let mut offered_set = HashSet::<&str>::new();
    if offered_terminal {
        offered_set.insert(TERMINAL_WS_BINARY_CAP);
    }
    if offered_zstd {
        offered_set.insert(CLIENT_WS_ZSTD_CAP);
    }
    if offered_zstd_dict {
        offered_set.insert(CLIENT_WS_ZSTD_DICT_CAP);
    }
    if offered_sb {
        offered_set.insert(CODEC_SCHEMA_BINARY_V1);
        offered_set.insert(FLOW_CREDIT_WINDOW_V1);
    }
    if offered_ping {
        offered_set.insert(CLIENT_PING_CAP);
    }
    let mut seen_tokens = HashSet::<&str>::with_capacity(reply.granted.len());
    for token in &reply.granted {
        if !offered_set.contains(token.as_str()) || !seen_tokens.insert(token.as_str()) {
            *neg = SocketNegotiationState::default();
            return;
        }
    }

    let granted_terminal = seen_tokens.contains(TERMINAL_WS_BINARY_CAP);
    let granted_sb_codec = seen_tokens.contains(CODEC_SCHEMA_BINARY_V1);
    let granted_sb_flow = seen_tokens.contains(FLOW_CREDIT_WINDOW_V1);
    // Reject half-SchemaBinary pairs atomically so T1 never partially activates on a malformed grant.
    if granted_sb_codec != granted_sb_flow {
        *neg = SocketNegotiationState::default();
        return;
    }
    let granted_sb_pair = granted_sb_codec && granted_sb_flow;

    // Host invariant (`transport_negotiation.rs:172`): SchemaBinary S2 framing and T1 binary PTY
    // framing are mutually exclusive. Fail closed atomically if a host grants both.
    if granted_terminal && granted_sb_pair {
        *neg = SocketNegotiationState::default();
        return;
    }

    // Validate zstd + dict consistency atomically before activating terminal_ws.binary/1 so a
    // malformed combined grant never partially activates T1.
    let granted_zstd = seen_tokens.contains(CLIENT_WS_ZSTD_CAP);
    let dict_tokens: Vec<&str> = reply
        .granted
        .iter()
        .map(String::as_str)
        .filter(|t| t.starts_with(CLIENT_WS_ZSTD_DICT_PREFIX))
        .collect();
    if !dict_tokens.is_empty() && !granted_zstd {
        *neg = SocketNegotiationState::default();
        return;
    }
    let has_unexpected_dict = dict_tokens.len() != 1 || dict_tokens[0] != CLIENT_WS_ZSTD_DICT_CAP;
    if !reply.dict_mismatch && granted_zstd && !dict_tokens.is_empty() && has_unexpected_dict {
        *neg = SocketNegotiationState::default();
        return;
    }

    // Strip `terminal_ws.binary/1` and `client-ping/1` when forwarding to `SocketNegotiationState` (which does not
    // know them), while keeping the original text intact for listeners.
    if offered_zstd || offered_sb {
        let filtered_granted: Vec<&str> = reply
            .granted
            .iter()
            .map(String::as_str)
            .filter(|t| ![TERMINAL_WS_BINARY_CAP, CLIENT_PING_CAP].contains(t))
            .collect();
        let filtered_reply = json!({
            "type": "transport_negotiated",
            "reqId": expected_req_id,
            "granted": filtered_granted,
            "dictMismatch": reply.dict_mismatch,
        })
        .to_string();
        neg.observe_text_grant(&filtered_reply);
    }

    if granted_terminal && !neg.schema_binary_granted() {
        term.granted = true;
    }
    term.client_ping_granted = seen_tokens.contains(CLIENT_PING_CAP);
}

/// Demultiplexes an inbound WebSocket binary frame across speech PCM16, `/ws/device-stream`
/// image/control packets, `T1` (`terminal_ws.binary/1`), `Z1` (`client_ws.zstd/1`), and `GSB1`
/// (SchemaBinary) with strict fail-closed close codes.
pub(super) fn decode_inbound_binary_frame(
    neg: &mut SocketNegotiationState,
    term: &TerminalBinaryNegotiation,
    socket_id: &str,
    is_speech: bool,
    is_device_stream: bool,
    payload: &[u8],
    processor: &dyn InboundBinaryProcessor,
) -> (InboundBinaryOutcome, Option<Vec<u8>>) {
    if is_speech {
        return neg.decode_inbound_binary(socket_id, true, payload, processor);
    }
    if is_device_stream {
        return (
            super::device_stream_binary::decode_device_stream_inbound_binary(payload),
            None,
        );
    }
    if is_terminal_binary_frame(payload) {
        if !term.is_granted() {
            return (
                InboundBinaryOutcome::Reject {
                    close_code: close_code::UNSUPPORTED_DATA,
                    reason: "terminal_ws.binary/1 was not negotiated on this socket".into(),
                },
                None,
            );
        }
        return match decode_terminal_output(payload) {
            Ok(_) => (
                InboundBinaryOutcome::PassThroughBinary(payload.to_vec()),
                None,
            ),
            Err(err) => (
                InboundBinaryOutcome::Reject {
                    close_code: err.ws_close_code(),
                    reason: err.to_string(),
                },
                None,
            ),
        };
    }

    let (outcome, ack) = neg.decode_inbound_binary(socket_id, false, payload, processor);
    if term.is_granted()
        && !payload.starts_with(b"Z1")
        && !payload.starts_with(b"GSB1")
        && matches!(
            outcome,
            InboundBinaryOutcome::Reject {
                close_code: close_code::UNSUPPORTED_DATA,
                ..
            }
        )
    {
        return (
            InboundBinaryOutcome::Reject {
                close_code: 1002,
                reason: "unknown binary frame magic".into(),
            },
            None,
        );
    }
    (outcome, ack)
}

impl PenTransportManager {
    pub(super) fn offer_transport_capabilities_inner(
        &self,
        socket_id: String,
        req_id: String,
        include_zstd: bool,
        include_schema_binary: bool,
        include_terminal_binary: bool,
        include_client_ping: bool,
    ) -> Result<(), PenTransportError> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            if include_zstd
                && !self
                    .inner
                    .binary_processor
                    .as_ref()
                    .is_some_and(|p| p.supports_zstd())
            {
                return Err(PenTransportError::NotNegotiated {
                    reason: "zstd binary processor is not installed".into(),
                });
            }
            let slot = self.lookup_active_slot(&socket_id)?;
            if slot.is_speech || slot.is_device_stream {
                return Err(PenTransportError::InvalidArgument {
                    reason:
                        "transport negotiation is not supported on speech or device-stream sockets"
                            .into(),
                });
            }
            let frame = {
                let mut neg = slot.negotiation.lock().unwrap_or_else(|e| e.into_inner());
                let mut term = slot
                    .terminal_binary
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                record_transport_capabilities_offer(
                    &mut neg,
                    &mut term,
                    req_id.clone(),
                    include_zstd,
                    include_schema_binary,
                    include_terminal_binary,
                    include_client_ping,
                )?
            };
            if let Err(e) = slot.outbound.try_push(OutboundWsFrame::Text(frame)) {
                let mut neg = slot.negotiation.lock().unwrap_or_else(|e| e.into_inner());
                let mut term = slot
                    .terminal_binary
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                // Reset `neg` cleanly on QueueFull rollback (since zero prior offers/grants existed)
                // so `record_schema_binary_offer`'s `offered_caps` can never leak into a later offer.
                *neg = SocketNegotiationState::default();
                term.withdraw_offer(&req_id);
                return Err(PenTransportError::QueueFull {
                    reason: e.to_string(),
                });
            }
            self.inner.total_frames_out.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
    }

    pub(super) fn is_terminal_binary_granted_inner(&self, socket_id: String) -> bool {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let Ok(slot) = self.lookup_active_slot(&socket_id) else {
                return Ok(false);
            };
            Ok(slot
                .terminal_binary
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_granted())
        })
        .unwrap_or(false)
    }

    pub(super) fn send_terminal_input_inner(
        &self,
        socket_id: String,
        terminal_id: String,
        data: String,
        thread_id: Option<String>,
        machine_node_id: Option<String>,
        machine_name: Option<String>,
    ) -> Result<(), PenTransportError> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            let slot = self.lookup_active_slot(&socket_id)?;
            if slot.is_speech || slot.is_device_stream {
                return Err(PenTransportError::InvalidArgument {
                    reason: "terminal_input is not supported on speech or device-stream sockets"
                        .into(),
                });
            }
            if let Some(work) = slot.inbound.work() {
                work.touched();
            }
            let frame = super::pen_encode_terminal_input_frame(
                terminal_id,
                data,
                thread_id,
                machine_node_id,
                machine_name,
            )?;
            if frame.len() > MAX_WS_FRAME_BYTES {
                return Err(PenTransportError::InvalidArgument {
                    reason: format!("terminal_input exceeds {MAX_WS_FRAME_BYTES} bytes"),
                });
            }
            slot.outbound
                .try_push(OutboundWsFrame::Text(frame))
                .map_err(|e| PenTransportError::QueueFull {
                    reason: e.to_string(),
                })?;
            self.inner.total_frames_out.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })
    }

    #[cfg(test)]
    pub(super) fn insert_test_active_slot_with_listener(
        &self,
        socket_id: &str,
        is_speech: bool,
        listener: std::sync::Arc<dyn super::PenSocketListener>,
    ) -> std::sync::Arc<super::manager::SocketSlot> {
        use std::sync::atomic::AtomicBool;
        use std::sync::{Arc, Mutex};
        use tokio::sync::{Notify, watch};

        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (redial_tx, redial_rx) = watch::channel(false);
        let slot = Arc::new(super::manager::SocketSlot {
            socket_id: socket_id.to_owned(),
            generation: 1,
            is_speech,
            is_device_stream: false,
            listener,
            phase: Mutex::new(super::manager::SlotPhase::Active),
            path_kind: Mutex::new(super::PenPathKind::Direct),
            callback_gate: Mutex::new(super::callback_dispatch::CallbackOrderGate::default()),
            closed: AtomicBool::new(false),
            cancel: Arc::new(Notify::new()),
            canceled_flag: Arc::new(AtomicBool::new(false)),
            cancel_tx,
            cancel_rx,
            outbound: Arc::new(goat2_mobile_transport::pen::client::BoundedOutboundQueue::new()),
            outbound_write_lock: Mutex::new(()),
            negotiation: Arc::new(Mutex::new(SocketNegotiationState::default())),
            terminal_binary: Mutex::new(TerminalBinaryNegotiation::default()),
            inbound: Arc::default(),
            relay: Mutex::new(None),
            redial_tx,
            redial_rx,
            terminal: Mutex::new(None),
        });
        let mut st = self.inner.state.lock().expect("manager state lock");
        st.slots.insert(socket_id.to_owned(), Arc::clone(&slot));
        st.active_sockets += 1;
        slot
    }

    #[cfg(test)]
    pub(super) fn debug_inner(&self) -> std::sync::Arc<super::manager::ManagerInner> {
        std::sync::Arc::clone(&self.inner)
    }

    #[cfg(test)]
    pub(crate) fn drain_test_outbound_text(&self, socket_id: &str) -> Vec<String> {
        use futures_util::FutureExt as _;
        let slot = self
            .lookup_active_slot(socket_id)
            .expect("test active slot");
        let count = slot.outbound.queued_frames();
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            if let Some(Some(OutboundWsFrame::Text(t))) = slot.outbound.pop().now_or_never() {
                out.push(t);
            }
        }
        out
    }
}
