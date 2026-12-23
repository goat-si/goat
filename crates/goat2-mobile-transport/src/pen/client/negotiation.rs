//! Per-socket binary negotiation state: SchemaBinary `GSB1` offers and grants, S2 acks and the
//! Stage 1 `Z1` zstd grant.

use crate::capability::{
    CODEC_SCHEMA_BINARY_V1, Capabilities, FLOW_CREDIT_WINDOW_V1, accept_grant,
};
use crate::flow::AckTracker as S2AckTracker;
use crate::frame::{
    DecodeLimits, Frame as SbFrame, FrameKind as SbFrameKind, StreamId, decode as decode_sb,
    encode as encode_sb,
};
use crate::pen::wire::close_code;

use super::{
    CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP, CLIENT_WS_ZSTD_DICT_PREFIX, InboundBinaryOutcome,
    InboundBinaryProcessor, PenClientError, Z1_MAGIC, ZstdGrantMode,
};

// ---- Per-socket binary negotiation state (SchemaBinary GSB1 + Stage 1 Z1) ----

#[derive(Debug, Default)]
pub struct SocketNegotiationState {
    offered_req_id: Option<String>,
    offered_caps: Option<Capabilities>,
    offered_zstd: bool,
    offered_zstd_dict: bool,
    schema_binary_granted: bool,
    zstd_mode: ZstdGrantMode,
    s2_acks: S2AckTracker,
    /// The outstanding zstd offer set `offered_caps` (it also offered SchemaBinary).
    offer_set_caps: bool,
}

impl SocketNegotiationState {
    pub fn record_schema_binary_offer(&mut self, req_id: String) -> Result<String, PenClientError> {
        if req_id.is_empty() || req_id.len() > 128 {
            return Err(PenClientError::Transport(
                "offer reqId must be 1..=128 bytes".into(),
            ));
        }
        if self.schema_binary_granted || self.offered_req_id.is_some() {
            return Err(PenClientError::Transport(
                "schema-binary already offered".into(),
            ));
        }
        let offer = [CODEC_SCHEMA_BINARY_V1, FLOW_CREDIT_WINDOW_V1];
        let caps = Capabilities::from_tokens(offer)
            .map_err(|e| PenClientError::Transport(e.to_string()))?;
        self.offered_req_id = Some(req_id.clone());
        self.offered_caps = Some(caps);
        let frame = serde_json::json!({
            "type": "transport_negotiate",
            "reqId": req_id,
            "offer": offer,
        })
        .to_string();
        Ok(frame)
    }

    /// Record an offer including `client_ws.zstd/1` + pinned dict (only callable when a Z1
    /// `InboundBinaryProcessor` with `supports_zstd() == true` is installed).
    pub fn record_zstd_offer(
        &mut self,
        req_id: String,
        include_schema_binary: bool,
    ) -> Result<String, PenClientError> {
        if req_id.is_empty() || req_id.len() > 128 {
            return Err(PenClientError::Transport(
                "offer reqId must be 1..=128 bytes".into(),
            ));
        }
        if self.offered_req_id.is_some() {
            return Err(PenClientError::Transport(
                "transport already offered".into(),
            ));
        }
        let mut offer = Vec::new();
        self.offer_set_caps = include_schema_binary;
        if include_schema_binary {
            offer.push(CODEC_SCHEMA_BINARY_V1);
            offer.push(FLOW_CREDIT_WINDOW_V1);
            self.offered_caps = Some(
                Capabilities::from_tokens([CODEC_SCHEMA_BINARY_V1, FLOW_CREDIT_WINDOW_V1])
                    .map_err(|e| PenClientError::Transport(e.to_string()))?,
            );
        }
        offer.push(CLIENT_WS_ZSTD_CAP);
        offer.push(CLIENT_WS_ZSTD_DICT_CAP);
        self.offered_req_id = Some(req_id.clone());
        self.offered_zstd = true;
        self.offered_zstd_dict = true;
        let frame = serde_json::json!({
            "type": "transport_negotiate",
            "reqId": req_id,
            "offer": offer,
        })
        .to_string();
        Ok(frame)
    }

    /// Observe an inbound UTF-8 text frame synchronously BEFORE reading the next WebSocket frame.
    /// Applies any valid `transport_negotiated` grant matching `offered_req_id`.
    pub fn observe_text_grant(&mut self, text: &str) {
        let Some(ref req_id) = self.offered_req_id else {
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
            return;
        };
        if reply.msg_type != "transport_negotiated" || reply.req_id != *req_id {
            return;
        }
        self.offered_req_id = None;
        if reply.error.is_some() {
            return;
        }
        // Reject any grant containing a token this socket did not offer (matches
        // `apps/mobile/src/connection/transportNegotiation.ts:124-136`).
        let mut offered_set = std::collections::HashSet::<&str>::new();
        if self.offered_caps.is_some() {
            offered_set.insert(CODEC_SCHEMA_BINARY_V1);
            offered_set.insert(FLOW_CREDIT_WINDOW_V1);
        }
        if self.offered_zstd {
            offered_set.insert(CLIENT_WS_ZSTD_CAP);
        }
        if self.offered_zstd_dict {
            offered_set.insert(CLIENT_WS_ZSTD_DICT_CAP);
        }
        if reply
            .granted
            .iter()
            .any(|t| !offered_set.contains(t.as_str()))
        {
            return;
        }
        // Validate BOTH SchemaBinary and Zstd subsets into local candidates first; only commit
        // once the entire grant is valid so a malformed combined grant never partially activates.
        let sb_tokens: Vec<&str> = reply
            .granted
            .iter()
            .map(String::as_str)
            .filter(|t| *t != CLIENT_WS_ZSTD_CAP && !t.starts_with(CLIENT_WS_ZSTD_DICT_PREFIX))
            .collect();
        let next_sb_granted = if let Some(offer_caps) = self.offered_caps {
            let Ok(granted_caps) = Capabilities::from_tokens(sb_tokens.iter().copied()) else {
                return;
            };
            let Ok(accepted) = accept_grant(offer_caps, granted_caps) else {
                return;
            };
            accepted.binary_allowed()
        } else {
            if !sb_tokens.is_empty() {
                // Host granted SchemaBinary tokens we never offered -> refuse entire grant.
                return;
            }
            false
        };
        let granted_zstd = reply.granted.iter().any(|t| t == CLIENT_WS_ZSTD_CAP);
        let dict_tokens: Vec<&str> = reply
            .granted
            .iter()
            .map(String::as_str)
            .filter(|t| t.starts_with(CLIENT_WS_ZSTD_DICT_PREFIX))
            .collect();
        if (granted_zstd || !dict_tokens.is_empty()) && !self.offered_zstd {
            return;
        }
        if !dict_tokens.is_empty() && !granted_zstd {
            return;
        }
        let next_zstd_mode = if !reply.dict_mismatch && granted_zstd {
            if dict_tokens.is_empty() {
                ZstdGrantMode::Raw
            } else if dict_tokens.len() == 1
                && dict_tokens[0] == CLIENT_WS_ZSTD_DICT_CAP
                && self.offered_zstd_dict
            {
                ZstdGrantMode::Dict
            } else {
                // Unrecognized or mismatched dictionary hash -> refuse combined grant atomically.
                return;
            }
        } else {
            ZstdGrantMode::Off
        };
        self.schema_binary_granted = next_sb_granted;
        self.zstd_mode = next_zstd_mode;
    }

    pub fn schema_binary_granted(&self) -> bool {
        self.schema_binary_granted
    }

    /// Takes back the outstanding offer `req_id` whose frame never left (its queue was full), so a later offer can go.
    pub fn withdraw_offer(&mut self, req_id: &str) {
        if self.offered_req_id.as_deref() == Some(req_id) {
            self.offered_req_id = None;
            self.offered_zstd = false;
            self.offered_zstd_dict = false;
            if std::mem::take(&mut self.offer_set_caps) {
                self.offered_caps = None;
            }
        }
    }

    pub fn zstd_mode(&self) -> ZstdGrantMode {
        self.zstd_mode
    }

    /// Decode an inbound binary frame under this socket's negotiated grants.
    /// Returns `(decoded_outcome, optional_s2_ack_bytes)`.
    pub fn decode_inbound_binary(
        &mut self,
        socket_id: &str,
        is_speech: bool,
        payload: &[u8],
        processor: &dyn InboundBinaryProcessor,
    ) -> (InboundBinaryOutcome, Option<Vec<u8>>) {
        if is_speech {
            return (
                InboundBinaryOutcome::PassThroughBinary(payload.to_vec()),
                None,
            );
        }
        // Z1 (`client_ws.zstd/1`): only accepted if BOTH processor supports it AND this socket was granted it!
        if payload.len() >= 2 && payload[0..2] == Z1_MAGIC {
            if self.zstd_mode == ZstdGrantMode::Off || !processor.supports_zstd() {
                return (
                    InboundBinaryOutcome::Reject {
                        close_code: close_code::UNSUPPORTED_DATA,
                        reason: "client_ws.zstd/1 was not negotiated on this socket".into(),
                    },
                    None,
                );
            }
            return (processor.process(socket_id, self.zstd_mode, payload), None);
        }
        // SchemaBinary (`GSB1`): only accepted if this socket was granted SchemaBinary.
        if self.schema_binary_granted {
            if payload.len() >= 4 && &payload[0..4] == b"GSB1" {
                match decode_sb(payload, DecodeLimits::new(false)) {
                    Ok(frame) => match frame.kind {
                        SbFrameKind::Ack => {
                            return (
                                InboundBinaryOutcome::Reject {
                                    close_code: 1002,
                                    reason: "unexpected S2 acknowledgement".into(),
                                },
                                None,
                            );
                        }
                        SbFrameKind::Data(text) => {
                            let mut ack = None;
                            if frame.stream == StreamId::VtDelta {
                                match self.s2_acks.on_frame(frame.seq, text.len()) {
                                    Ok(Some(through)) => {
                                        if let Ok(encoded) = encode_sb(
                                            &SbFrame::ack(StreamId::VtDelta, through),
                                            false,
                                        ) {
                                            ack = Some(encoded);
                                        }
                                    }
                                    Ok(None) => {}
                                    Err(e) => {
                                        return (
                                            InboundBinaryOutcome::Reject {
                                                close_code: 1002,
                                                reason: e.to_string(),
                                            },
                                            None,
                                        );
                                    }
                                }
                            }
                            return (InboundBinaryOutcome::DecodedText(text), ack);
                        }
                    },
                    Err(e) => {
                        let code = match e {
                            crate::frame::FrameError::TooLarge(_) => close_code::MESSAGE_TOO_BIG,
                            crate::frame::FrameError::CompressionNotNegotiated => {
                                close_code::UNSUPPORTED_DATA
                            }
                            crate::frame::FrameError::NotUtf8
                            | crate::frame::FrameError::BadCompression => 1007,
                            _ => 1002,
                        };
                        return (
                            InboundBinaryOutcome::Reject {
                                close_code: code,
                                reason: e.to_string(),
                            },
                            None,
                        );
                    }
                }
            }
            return (
                InboundBinaryOutcome::Reject {
                    close_code: 1002,
                    reason: "unknown binary frame magic".into(),
                },
                None,
            );
        }
        if self.zstd_mode != ZstdGrantMode::Off {
            return (
                InboundBinaryOutcome::Reject {
                    close_code: 1002,
                    reason: "unknown binary frame magic".into(),
                },
                None,
            );
        }
        (
            InboundBinaryOutcome::Reject {
                close_code: close_code::UNSUPPORTED_DATA,
                reason: "binary frames need transport negotiation".into(),
            },
            None,
        )
    }

    pub fn encode_schema_binary_control(&self, text: String) -> Result<Vec<u8>, PenClientError> {
        if !self.schema_binary_granted {
            return Err(PenClientError::Closed {
                code: close_code::UNSUPPORTED_DATA,
                reason: "schema-binary not negotiated".into(),
            });
        }
        encode_sb(&SbFrame::data(StreamId::Control, 0, text), false)
            .map_err(|e| PenClientError::Transport(e.to_string()))
    }
}
