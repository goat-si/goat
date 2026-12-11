//! The phone's Rust transport bridge (Part 9 P9-1 scaffolding; see README.md).
//!
//! A flat API over `goat2-mobile-transport` that a UniFFI binding can expose as is: values in, values
//! out, one error type that carries the WebSocket close code the caller must close with.

use goat2_mobile_transport::capability::{self, Capabilities};
use goat2_mobile_transport::flow::AckTracker;
use goat2_mobile_transport::frame::{self, DecodeLimits, Frame, FrameError, FrameKind, StreamId};

/// A refusal, with the WebSocket close code that ends the session.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BridgeError {
    #[error("{reason} (close {close_code})")]
    Refused { close_code: u16, reason: String },
}

fn refused(close_code: u16, reason: impl Into<String>) -> BridgeError {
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

/// What the phone offers: no zstd and no QUIC until the bridge carries them.
pub fn offer_tokens() -> Vec<String> {
    [
        capability::CODEC_SCHEMA_BINARY_V1,
        capability::FLOW_CREDIT_WINDOW_V1,
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

/// Per-socket codec state: off until [BridgeCodec::accept_grant] accepts the host's grant.
#[derive(Debug, Default)]
pub struct BridgeCodec {
    offer: Option<Capabilities>,
    granted: Option<Capabilities>,
    acks: AckTracker,
}

impl BridgeCodec {
    pub fn new(offer: Vec<String>) -> Result<Self, BridgeError> {
        let offer = Capabilities::from_tokens(offer.iter().map(String::as_str))
            .map_err(|e| refused(1002, e.to_string()))?;
        Ok(Self {
            offer: Some(offer),
            ..Self::default()
        })
    }

    /// Checks the host's grant; returns whether binary frames are now allowed. A grant beyond the
    /// offer or with only one of codec and credit window is refused and binary stays off.
    pub fn accept_grant(&mut self, granted: Vec<String>) -> Result<bool, BridgeError> {
        let offer = self.offer.unwrap_or_default();
        let grant = Capabilities::from_tokens(granted.iter().map(String::as_str))
            .map_err(|e| refused(1002, e.to_string()))?;
        let grant =
            capability::accept_grant(offer, grant).map_err(|e| refused(1002, e.to_string()))?;
        self.granted = Some(grant);
        Ok(grant.binary_allowed())
    }

    pub fn binary_allowed(&self) -> bool {
        self.granted.is_some_and(|g| g.binary_allowed())
    }

    /// Decodes one binary message. Without a grant: refused with 1003.
    pub fn decode(&mut self, bytes: Vec<u8>) -> Result<BridgeFrame, BridgeError> {
        if !self.binary_allowed() {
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

    /// Encodes a control (S0) frame; refused without a grant.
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

    fn granted() -> BridgeCodec {
        let mut codec = BridgeCodec::new(offer_tokens()).unwrap();
        assert!(codec.accept_grant(offer_tokens()).unwrap());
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
        assert!(
            !codec.accept_grant(Vec::new()).unwrap(),
            "an empty grant keeps text"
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
    }
}
