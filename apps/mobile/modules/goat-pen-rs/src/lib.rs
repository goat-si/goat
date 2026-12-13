//! The phone's Rust transport bridge (Part 9 P9-1 + Part 14/16 `client_ws.zstd/1`; see README.md).
//!
//! A flat API over `goat2-mobile-transport` and `client_ws.zstd/1` (`Z1` per-frame zstd with
//! pinned dictionary `dict:09b78446ef28d6cc`) that a UniFFI binding can expose as is: values in,
//! values out, one error type that carries the WebSocket close code the caller must close with.

mod zstd_wire;

use goat2_contracts::{CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP};
use goat2_mobile_transport::capability::{self, Capabilities};
use goat2_mobile_transport::flow::AckTracker;
use goat2_mobile_transport::frame::{self, DecodeLimits, Frame, FrameError, FrameKind, StreamId};

pub use zstd_wire::{
    ClientWsZstdMode, Z1_HEADER_LEN, Z1_LEVEL, Z1_MAGIC, Z1_MIN_COMPRESS_BYTES_DICT,
    Z1_MIN_COMPRESS_BYTES_RAW, Z1_RESERVED_FLAGS, Z1_TAG_IDENTITY, Z1_TAG_ZSTD_DICT,
    Z1_TAG_ZSTD_RAW, Z1_WINDOW_LOG_MAX, decode_z1, encode_z1_envelope, encode_z1_outbound,
    is_compressible_frame, looks_like_z1,
};

/// A refusal, with the WebSocket close code that ends the session.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BridgeError {
    #[error("{reason} (close {close_code})")]
    Refused { close_code: u16, reason: String },
}

pub(crate) fn refused(close_code: u16, reason: impl Into<String>) -> BridgeError {
    BridgeError::Refused {
        close_code,
        reason: reason.into(),
    }
}

/// One decoded frame, flattened for FFI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeFrame {
    /// 0 control, 1 bulk, 2 VT delta.
    pub stream: u8,
    pub seq: u32,
    /// The frame's JSON text; empty for an acknowledgement.
    pub text: String,
    pub is_ack: bool,
    /// An acknowledgement to send back now (S2), else empty.
    pub ack_to_send: Vec<u8>,
}

/// What the phone offers: SchemaBinary + credit window and `client_ws.zstd/1` with the pinned
/// 32 KiB dictionary (`dict:09b78446ef28d6cc`). No QUIC until the bridge carries it.
pub fn offer_tokens() -> Vec<String> {
    [
        capability::CODEC_SCHEMA_BINARY_V1,
        capability::FLOW_CREDIT_WINDOW_V1,
        CLIENT_WS_ZSTD_CAP,
        CLIENT_WS_ZSTD_DICT_CAP,
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

/// What the phone offers when only `client_ws.zstd/1` is negotiated (without SchemaBinary).
pub fn client_ws_zstd_offer_tokens() -> Vec<String> {
    [CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP]
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// Per-socket codec state: off until [BridgeCodec::accept_grant] accepts the host's grant.
#[derive(Debug, Default)]
pub struct BridgeCodec {
    offer: Option<Capabilities>,
    offered_zstd: zstd_wire::OfferedZstd,
    granted: Option<Capabilities>,
    zstd_mode: ClientWsZstdMode,
    acks: AckTracker,
}

impl BridgeCodec {
    pub fn new(offer: Vec<String>) -> Result<Self, BridgeError> {
        let caps = Capabilities::from_tokens(offer.iter().map(String::as_str))
            .map_err(|e| refused(1002, e.to_string()))?;
        let offered_zstd = zstd_wire::OfferedZstd::from_tokens(offer.iter().map(String::as_str))?;
        Ok(Self {
            offer: Some(caps),
            offered_zstd,
            ..Self::default()
        })
    }

    /// Checks the host's grant; returns whether SchemaBinary frames are now allowed. A grant beyond
    /// the offer or with only one of codec and credit window is refused and both codecs stay off.
    /// An empty grant (host lacks SchemaBinary and `client_ws.zstd/1`) succeeds with uncompressed
    /// JSON fallback (`binary_allowed() == false`, `zstd_mode() == ClientWsZstdMode::Off`).
    pub fn accept_grant(&mut self, granted: Vec<String>) -> Result<bool, BridgeError> {
        let offer = self.offer.unwrap_or_default();
        let grant = Capabilities::from_tokens(granted.iter().map(String::as_str))
            .map_err(|e| refused(1002, e.to_string()))?;
        let grant =
            capability::accept_grant(offer, grant).map_err(|e| refused(1002, e.to_string()))?;
        let zstd_mode = self
            .offered_zstd
            .accept_grant(granted.iter().map(String::as_str))?;
        self.granted = Some(grant);
        self.zstd_mode = zstd_mode;
        Ok(grant.binary_allowed())
    }

    pub fn binary_allowed(&self) -> bool {
        self.granted.is_some_and(|g| g.binary_allowed())
    }

    /// Negotiated `client_ws.zstd/1` mode (`Off`, `Raw`, or `Dict`).
    pub fn zstd_mode(&self) -> ClientWsZstdMode {
        self.zstd_mode
    }

    pub fn client_ws_zstd_allowed(&self) -> bool {
        self.zstd_mode.is_enabled()
    }

    /// Decodes one binary message, demultiplexing `Z1` (`client_ws.zstd/1`) and `GSB1`
    /// (SchemaBinary). Without a matching grant: refused with 1003.
    pub fn decode(&mut self, bytes: Vec<u8>) -> Result<BridgeFrame, BridgeError> {
        if looks_like_z1(&bytes) {
            let text = decode_z1(&bytes, self.zstd_mode)?;
            return Ok(BridgeFrame {
                stream: StreamId::Control as u8,
                seq: 0,
                text,
                is_ack: false,
                ack_to_send: Vec::new(),
            });
        }
        if !self.binary_allowed() {
            if self.zstd_mode.is_enabled() {
                return Err(refused(1002, "unknown binary frame magic"));
            }
            return Err(refused(1003, "binary frames need transport negotiation"));
        }
        let allow_zstd = self.granted.is_some_and(|g| g.zstd);
        let frame = frame::decode(&bytes, DecodeLimits::new(allow_zstd)).map_err(|e| {
            let code = match e {
                FrameError::TooLarge(_) => 1009,
                FrameError::CompressionNotNegotiated => 1003,
                FrameError::NotUtf8 | FrameError::BadCompression => 1007,
                _ => 1002,
            };
            refused(code, e.to_string())
        })?;
        let mut out = BridgeFrame {
            stream: frame.stream as u8,
            seq: frame.seq,
            text: String::new(),
            is_ack: false,
            ack_to_send: Vec::new(),
        };
        match frame.kind {
            FrameKind::Ack => out.is_ack = true,
            FrameKind::Data(text) => {
                if frame.stream == StreamId::VtDelta {
                    let due = self
                        .acks
                        .on_frame(frame.seq, text.len())
                        .map_err(|e| refused(1002, e.to_string()))?;
                    if let Some(through) = due {
                        out.ack_to_send =
                            frame::encode(&Frame::ack(StreamId::VtDelta, through), false)
                                .map_err(|e| refused(1002, e.to_string()))?;
                    }
                }
                out.text = text;
            }
        }
        Ok(out)
    }

    /// Encodes a JSON frame as `Z1` (`client_ws.zstd/1`) when negotiated, compressible, and smaller
    /// than plain UTF-8 JSON; returns `Ok(None)` when the caller should send plain text instead.
    pub fn encode_zstd(&self, text: &str) -> Result<Option<Vec<u8>>, BridgeError> {
        encode_z1_outbound(text, self.zstd_mode)
    }

    /// Encodes a JSON frame into a `Z1` binary envelope (using `Z1_TAG_IDENTITY` for secret,
    /// non-allowlisted, short, or incompressible frames). Refused with 1003 when `client_ws.zstd/1`
    /// was not negotiated.
    pub fn encode_zstd_envelope(&self, text: &str) -> Result<Vec<u8>, BridgeError> {
        encode_z1_envelope(text, self.zstd_mode)
    }

    /// Encodes a control (S0) SchemaBinary frame; refused without a grant.
    pub fn encode_control(&self, text: String, idempotent: bool) -> Result<Vec<u8>, BridgeError> {
        if !self.binary_allowed() {
            return Err(refused(1003, "binary frames need transport negotiation"));
        }
        let mut frame = Frame::data(StreamId::Control, 0, text);
        frame.idempotent = idempotent;
        frame::encode(&frame, false).map_err(|e| refused(1009, e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn granted() -> BridgeCodec {
        let mut codec = BridgeCodec::new(offer_tokens()).unwrap();
        assert!(codec.accept_grant(offer_tokens()).unwrap());
        assert_eq!(codec.zstd_mode(), ClientWsZstdMode::Dict);
        codec
    }

    #[test]
    fn refuses_binary_before_a_grant_with_1003() {
        let mut codec = BridgeCodec::new(offer_tokens()).unwrap();
        let bytes = frame::encode(&Frame::data(StreamId::Control, 0, "{}"), false).unwrap();
        assert!(matches!(
            codec.decode(bytes),
            Err(BridgeError::Refused {
                close_code: 1003,
                ..
            })
        ));
        assert!(matches!(
            codec.encode_control("{}".into(), false),
            Err(BridgeError::Refused {
                close_code: 1003,
                ..
            })
        ));
        // Unnegotiated Z1 frame is also refused with 1003.
        let z1 = encode_z1_envelope(r#"{"type":"ping"}"#, ClientWsZstdMode::Raw).unwrap();
        assert!(matches!(
            codec.decode(z1),
            Err(BridgeError::Refused {
                close_code: 1003,
                ..
            })
        ));
        assert!(matches!(
            codec.encode_zstd_envelope(r#"{"type":"ping"}"#),
            Err(BridgeError::Refused {
                close_code: 1003,
                ..
            })
        ));
        // Outbound helper falls back to plain JSON (None) when Off.
        assert_eq!(codec.encode_zstd(r#"{"type":"ping"}"#).unwrap(), None);
    }

    #[test]
    fn refuses_grants_beyond_the_offer() {
        let mut codec = BridgeCodec::new(offer_tokens()).unwrap();
        let mut beyond = offer_tokens();
        beyond.push("codec/zstd-v1".into());
        assert!(codec.accept_grant(beyond).is_err());
        assert!(
            codec
                .accept_grant(vec!["codec/schema-binary-v1".into()])
                .is_err()
        );
        assert!(!codec.binary_allowed());
        assert_eq!(codec.zstd_mode(), ClientWsZstdMode::Off);
        assert!(
            !codec.accept_grant(Vec::new()).unwrap(),
            "an empty grant keeps uncompressed JSON text"
        );
        assert_eq!(codec.zstd_mode(), ClientWsZstdMode::Off);

        // A codec that did not offer client_ws.zstd/1 refuses a host grant that names it.
        let mut no_zstd = BridgeCodec::new(vec![
            capability::CODEC_SCHEMA_BINARY_V1.into(),
            capability::FLOW_CREDIT_WINDOW_V1.into(),
        ])
        .unwrap();
        assert!(
            no_zstd
                .accept_grant(vec![CLIENT_WS_ZSTD_CAP.into()])
                .is_err()
        );
    }

    #[test]
    fn round_trips_and_acknowledges_s2() {
        let mut codec = granted();
        let bytes = codec
            .encode_control(r#"{"type":"ping"}"#.into(), true)
            .unwrap();
        let back = codec.decode(bytes).unwrap();
        assert_eq!((back.stream, back.text.as_str()), (0, r#"{"type":"ping"}"#));
        let mut acks = Vec::new();
        for seq in 0..8 {
            let bytes = frame::encode(&Frame::data(StreamId::VtDelta, seq, "{}"), false).unwrap();
            let out = codec.decode(bytes).unwrap();
            if !out.ack_to_send.is_empty() {
                acks.push(
                    frame::decode(&out.ack_to_send, DecodeLimits::new(false))
                        .unwrap()
                        .seq,
                );
            }
        }
        assert_eq!(acks, [3, 7]);
    }

    #[test]
    fn negotiates_and_round_trips_client_ws_zstd_dict_raw_and_fallback() {
        // 1. Dict mode without SchemaBinary: zstd works independently of GSB1.
        let mut dict_codec = BridgeCodec::new(client_ws_zstd_offer_tokens()).unwrap();
        assert!(
            !dict_codec
                .accept_grant(client_ws_zstd_offer_tokens())
                .unwrap()
        );
        assert!(!dict_codec.binary_allowed());
        assert_eq!(dict_codec.zstd_mode(), ClientWsZstdMode::Dict);

        let delta = json!({
            "type": "text_append",
            "subId": "s",
            "threadId": "wire",
            "itemId": "item_answer",
            "offset": 120,
            "text": "w000 w001 w002 ",
            "replace": false,
        })
        .to_string();
        let packed_dict = dict_codec
            .encode_zstd(&delta)
            .unwrap()
            .expect("pinned dict shrinks text_append");
        assert_eq!(&packed_dict[0..2], &Z1_MAGIC);
        assert_eq!(packed_dict[2], Z1_TAG_ZSTD_DICT);
        assert!(packed_dict.len() < delta.len());
        let decoded = dict_codec.decode(packed_dict.clone()).unwrap();
        assert_eq!(decoded.text, delta);

        // 2. Raw mode (host granted client_ws.zstd/1 without dict): decodes raw, refuses dict with 1003.
        let mut raw_codec = BridgeCodec::new(client_ws_zstd_offer_tokens()).unwrap();
        assert!(
            !raw_codec
                .accept_grant(vec![CLIENT_WS_ZSTD_CAP.into()])
                .unwrap()
        );
        assert_eq!(raw_codec.zstd_mode(), ClientWsZstdMode::Raw);
        assert!(matches!(
            raw_codec.decode(packed_dict),
            Err(BridgeError::Refused {
                close_code: 1003,
                ..
            })
        ));

        let large = json!({
            "type": "page",
            "reqId": "p1",
            "threadId": "t1",
            "lines": vec!["hello world from goat2 "; 100],
        })
        .to_string();
        let packed_raw = raw_codec
            .encode_zstd(&large)
            .unwrap()
            .expect("raw zstd shrinks large page");
        assert_eq!(packed_raw[2], Z1_TAG_ZSTD_RAW);
        assert_eq!(raw_codec.decode(packed_raw).unwrap().text, large);

        // Unrecognized binary magic while zstd is active closes with 1002 (host parity).
        assert!(matches!(
            dict_codec.decode(b"XXXX1234".to_vec()),
            Err(BridgeError::Refused {
                close_code: 1002,
                ..
            })
        ));

        // Dictionary hash mismatch fails closed to uncompressed JSON (Off), even for oversize buffers.
        let mut mismatch = BridgeCodec::new(client_ws_zstd_offer_tokens()).unwrap();
        assert!(
            !mismatch
                .accept_grant(vec![
                    CLIENT_WS_ZSTD_CAP.into(),
                    "dict:deadbeef00000000".into(),
                ])
                .unwrap()
        );
        assert_eq!(mismatch.zstd_mode(), ClientWsZstdMode::Off);
        assert_eq!(mismatch.encode_zstd(&large).unwrap(), None);
        assert_eq!(
            mismatch.encode_zstd(&"x".repeat(9 * 1024 * 1024)).unwrap(),
            None
        );
    }

    #[test]
    fn secret_and_command_result_frames_bypass_zstd_compression() {
        let mut codec = granted();
        let pad = "a".repeat(4096);
        for frame in [
            json!({"type": "command_result", "reqId": "r1", "ok": true, "value": {"token": format!("goat2pen1_{pad}")}}).to_string(),
            json!({"type": "phone_pairing", "pairingId": "p1", "code": "123456", "pad": pad}).to_string(),
            json!({"type": "thread_event", "subId": "s", "threadId": "t", "line": {"event": {"otp": "654321", "pad": pad}}}).to_string(),
        ] {
            assert_eq!(codec.encode_zstd(&frame).unwrap(), None);
            let env = codec.encode_zstd_envelope(&frame).unwrap();
            assert_eq!(env[2], Z1_TAG_IDENTITY);
            assert_eq!(codec.decode(env).unwrap().text, frame);
        }
    }

    #[test]
    fn oversize_and_compressed_frames_close_with_their_codes() {
        let mut codec = granted();
        let mut huge = frame::encode(&Frame::data(StreamId::Bulk, 0, "{}"), false).unwrap();
        huge[12..16].copy_from_slice(&(9u32 * 1024 * 1024).to_be_bytes());
        assert!(matches!(
            codec.decode(huge),
            Err(BridgeError::Refused {
                close_code: 1009,
                ..
            })
        ));
        let packed =
            frame::encode(&Frame::data(StreamId::Bulk, 0, "z".repeat(4096)), true).unwrap();
        assert!(matches!(
            codec.decode(packed),
            Err(BridgeError::Refused {
                close_code: 1003,
                ..
            })
        ));

        // Z1 zip-bomb (> 8 MiB declared) refused with 1009 before touching zstd.
        let bomb = zstd::bulk::compress(&vec![b'a'; 16 * 1024 * 1024], 3).unwrap();
        let mut z1_huge = Vec::with_capacity(Z1_HEADER_LEN + bomb.len());
        z1_huge.extend_from_slice(&Z1_MAGIC);
        z1_huge.push(Z1_TAG_ZSTD_RAW);
        z1_huge.push(Z1_RESERVED_FLAGS);
        z1_huge.extend_from_slice(&(16u32 * 1024 * 1024).to_be_bytes());
        z1_huge.extend_from_slice(&bomb);
        assert!(matches!(
            codec.decode(z1_huge),
            Err(BridgeError::Refused {
                close_code: 1009,
                ..
            })
        ));

        // Z1 lying declared length refused with 1007.
        let mut z1_lying = Vec::with_capacity(Z1_HEADER_LEN + bomb.len());
        z1_lying.extend_from_slice(&Z1_MAGIC);
        z1_lying.push(Z1_TAG_ZSTD_RAW);
        z1_lying.push(Z1_RESERVED_FLAGS);
        z1_lying.extend_from_slice(&4096u32.to_be_bytes());
        z1_lying.extend_from_slice(&bomb);
        assert!(matches!(
            codec.decode(z1_lying),
            Err(BridgeError::Refused {
                close_code: 1007,
                ..
            })
        ));
    }
}
