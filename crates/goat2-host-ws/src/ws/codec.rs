//! SchemaBinary frames on a host WebSocket connection (Part 9 P9-1).
//!
//! Inbound: a binary frame on a connection without a binary grant closes it with 1003. With a grant
//! the frame is decoded under the 8 MiB cap (checked from the header, before any zstd decoding) and
//! its JSON text goes down the same path as a text frame. Acknowledgements of S2 frames free credit.
//!
//! Outbound: with a grant, terminal output goes as S2 (VT delta) frames under the credit window
//! (256 KiB at first, then sized to the path); the connection stops taking terminal frames while the window is full, so the terminal
//! streams wait and catch up from their buffers. Control frames stay on the text path and are never
//! held by the window.

use super::client_compression::{self, ClientWsZstdMode, DecodeError};
use super::transport_negotiation::ConnTransport;
use axum::extract::ws::{CloseFrame, Message};
use goat2_contracts::limits;
use goat2_host_ports::terminal::ws::outbox::split_output;
use goat2_host_ports::ws::TerminalOutFrame;
use goat2_mobile_transport::frame::{self, DecodeLimits, Frame, FrameError, FrameKind, StreamId};

/// WebSocket close codes this module uses.
pub(super) const CLOSE_PROTOCOL_ERROR: u16 = 1002;
pub(super) const CLOSE_UNSUPPORTED_DATA: u16 = 1003;
pub(super) const CLOSE_INVALID_PAYLOAD: u16 = 1007;
pub(super) const CLOSE_TOO_BIG: u16 = 1009;

/// What became of one inbound binary frame.
#[derive(Debug)]
pub(super) enum Inbound {
    /// A data frame: its JSON text, and an acknowledgement to send first when one is due.
    Text { text: String, ack: Option<Vec<u8>> },
    /// An acknowledgement, applied.
    Handled,
    /// The connection closes with this frame.
    Close(CloseFrame),
}

const COMPRESSED_SECRET: &str = "frames with a secret must not be compressed";

fn close(code: u16, reason: &'static str) -> Inbound {
    Inbound::Close(CloseFrame {
        code,
        reason: reason.into(),
    })
}

impl ConnTransport {
    fn map_client_zstd_error(err: DecodeError) -> Inbound {
        match err {
            DecodeError::TooLarge => close(CLOSE_TOO_BIG, "frame over the 8 MiB cap"),
            DecodeError::NotNegotiated => close(
                CLOSE_UNSUPPORTED_DATA,
                "client_ws.zstd/1 was not negotiated",
            ),
            DecodeError::BadCompression | DecodeError::NotUtf8 => {
                close(CLOSE_INVALID_PAYLOAD, "bad client_ws.zstd payload")
            }
            DecodeError::Truncated | DecodeError::InvalidHeader => {
                close(CLOSE_PROTOCOL_ERROR, "bad client_ws.zstd frame")
            }
        }
    }

    fn inbound_text(text: String, packed: bool) -> Inbound {
        if packed && client_compression::refused_when_compressed(&text) {
            return close(CLOSE_PROTOCOL_ERROR, COMPRESSED_SECRET);
        }
        Inbound::Text { text, ack: None }
    }

    /// Takes one binary frame from the client, demultiplexing `Z1` (`client_ws.zstd/1`) and
    /// `GSB1` (SchemaBinary) by magic without collision.
    pub(super) fn inbound_binary(&mut self, bytes: &[u8]) -> Inbound {
        if bytes.starts_with(&crate::terminal::ws::binary::MAGIC) {
            return if self.terminal_ws_binary() {
                close(
                    CLOSE_PROTOCOL_ERROR,
                    "terminal_ws.binary/1 is host-to-client only",
                )
            } else {
                close(
                    CLOSE_UNSUPPORTED_DATA,
                    "terminal_ws.binary/1 was not negotiated",
                )
            };
        }
        if bytes.starts_with(&client_compression::MAGIC) {
            let packed = bytes.get(2) != Some(&client_compression::TAG_IDENTITY);
            return match client_compression::decode_binary_envelope(
                bytes,
                self.client_ws_zstd(),
                limits::WS_MAX_CLIENT_MESSAGE_BYTES,
            ) {
                Ok(text) => Self::inbound_text(text, packed),
                Err(err) => Self::map_client_zstd_error(err),
            };
        }
        if !self.binary() {
            if self.client_ws_zstd() != ClientWsZstdMode::Off && !bytes.starts_with(&frame::MAGIC) {
                return close(CLOSE_PROTOCOL_ERROR, "unknown binary frame magic");
            }
            return close(
                CLOSE_UNSUPPORTED_DATA,
                "binary frames need transport negotiation",
            );
        }
        let frame = match frame::decode(bytes, DecodeLimits::new(self.zstd())) {
            Ok(frame) => frame,
            Err(FrameError::TooLarge(_)) => {
                return close(CLOSE_TOO_BIG, "frame over the 8 MiB cap");
            }
            Err(FrameError::CompressionNotNegotiated) => {
                return close(CLOSE_UNSUPPORTED_DATA, "zstd was not negotiated");
            }
            Err(FrameError::NotUtf8 | FrameError::BadCompression) => {
                return close(CLOSE_INVALID_PAYLOAD, "bad schema-binary payload");
            }
            Err(_) => return close(CLOSE_PROTOCOL_ERROR, "bad schema-binary frame"),
        };
        match frame.kind {
            FrameKind::Ack if frame.stream == StreamId::VtDelta => {
                let now_ms = self.now_ms();
                match self.vt_out.on_ack_at(frame.seq, now_ms) {
                    Ok(()) => Inbound::Handled,
                    Err(_) => close(CLOSE_PROTOCOL_ERROR, "acknowledgement of an unsent frame"),
                }
            }
            FrameKind::Ack => close(
                CLOSE_PROTOCOL_ERROR,
                "acknowledgement on a stream without credit",
            ),
            FrameKind::Data(text) => {
                let packed = bytes
                    .get(5)
                    .is_some_and(|flags| flags & frame::FLAG_ZSTD != 0);
                if packed && client_compression::refused_when_compressed(&text) {
                    return close(CLOSE_PROTOCOL_ERROR, COMPRESSED_SECRET);
                }
                let mut ack = None;
                if frame.stream == StreamId::VtDelta {
                    match self.vt_in.on_frame(frame.seq, text.len()) {
                        Ok(due) => {
                            ack = due.and_then(|through| {
                                frame::encode(&Frame::ack(StreamId::VtDelta, through), false).ok()
                            });
                        }
                        Err(_) => {
                            return close(
                                CLOSE_PROTOCOL_ERROR,
                                "S2 frame out of order or too large",
                            );
                        }
                    }
                }
                Inbound::Text { text, ack }
            }
        }
    }

    /// Async counterpart to [Self::inbound_binary] that offloads large `Z1` frames onto the
    /// blocking pool after checking the 8-byte header synchronously.
    pub(super) async fn inbound_binary_off_runtime(&mut self, bytes: Vec<u8>) -> Inbound {
        if bytes.starts_with(&client_compression::MAGIC) {
            let packed = bytes.get(2) != Some(&client_compression::TAG_IDENTITY);
            return match client_compression::decode_binary_envelope_off_runtime(
                bytes,
                self.client_ws_zstd(),
                limits::WS_MAX_CLIENT_MESSAGE_BYTES,
            )
            .await
            {
                Ok(text) => Self::inbound_text(text, packed),
                Err(err) => Self::map_client_zstd_error(err),
            };
        }
        self.inbound_binary(&bytes)
    }

    /// Whether the connection may take the next terminal frame now: always on the text path, and
    /// with a grant while the credit window has room for a whole S2 frame.
    pub(super) fn vt_ready(&self) -> bool {
        !self.binary() || self.vt_out.has_room_for_any()
    }

    /// The most output one terminal frame should carry now. With a grant a quarter of the window, so its
    /// JSON (escapes make it longer) still fits an S2 frame and takes credit.
    pub(super) fn vt_chunk(&self) -> usize {
        const MIN: usize = 16 * 1024;
        const MAX: usize = 64 * 1024;
        if self.binary() {
            (self.vt_out.window() / 4).clamp(MIN, MAX)
        } else {
            MAX
        }
    }

    /// The JSON of a terminal frame, and what did not fit: escapes can make the text several times longer
    /// than its output, and a frame above the S2 limit would leave without credit.
    pub(super) fn fit_vt(&self, frame: TerminalOutFrame) -> (String, Option<TerminalOutFrame>) {
        let text = |frame: TerminalOutFrame| frame.into_json_value(self.terminal_seq()).to_string();
        let mut max = match &frame {
            TerminalOutFrame::Output { data, .. } if self.binary() => data.len(),
            _ => return (text(frame), None),
        };
        loop {
            let (head, rest) = split_output(frame.clone(), max);
            let head = text(head);
            if head.len() <= self.vt_out.max_frame() || max < 8 {
                return (head, rest);
            }
            max /= 2;
        }
    }

    /// The message for one terminal frame (already within the frame cap). With a grant it is an S2
    /// frame that takes credit; a frame larger than an S2 frame may be goes on the text path, in order.
    pub(super) fn outbound_vt(&mut self, text: String) -> Message {
        if !self.binary() || !self.vt_out.can_send(text.len()) {
            return Message::Text(text.into());
        }
        let len = text.len();
        let frame = Frame::data(StreamId::VtDelta, self.vt_out.next_seq(), text);
        // Encoded before the credit is taken: a frame that cannot be encoded goes on the text path
        // and leaves no gap in the S2 sequence.
        match frame::encode(&frame, self.zstd()) {
            Ok(bytes) if self.vt_out.on_send_at(len, self.now_ms()).is_ok() => {
                Message::Binary(bytes.into())
            }
            _ => Message::Text(frame.text().unwrap_or_default().to_owned().into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_mobile_transport::flow::CREDIT_WINDOW_BYTES;
    use serde_json::json;

    fn granted(zstd: bool) -> ConnTransport {
        let mut t = ConnTransport::new(true);
        let mut offer = vec!["codec/schema-binary-v1", "flow/credit-window-v1"];
        if zstd {
            offer.push("codec/zstd-v1");
        }
        t.negotiate(&json!({"type": "transport_negotiate", "offer": offer}));
        t
    }

    fn code(inbound: Inbound) -> u16 {
        match inbound {
            Inbound::Close(frame) => frame.code,
            other => panic!("expected a close, got {other:?}"),
        }
    }

    /// Output whose JSON is several times longer than its bytes is cut until it fits an S2 frame, so it
    /// takes credit; nothing is lost and the parts keep their order.
    #[test]
    fn escape_heavy_output_is_cut_to_fit_an_s2_frame() {
        let mut t = ConnTransport::new(true);
        t.negotiate(&json!({"type": "transport_negotiate",
            "offer": ["codec/schema-binary-v1", "flow/credit-window-v1"]}));
        assert!(t.binary());
        let data = "\u{1b}".repeat(64 * 1024).into_bytes();
        let mut next = Some(TerminalOutFrame::Output {
            sub_id: "s".into(),
            terminal_id: "t".into(),
            epoch: 1,
            position: data.len() as u64,
            seq: 1,
            gap: true,
            reset: false,
            data,
        });
        let (mut parts, mut total) = (0, 0);
        while let Some(frame) = next {
            let (text, rest) = t.fit_vt(frame);
            assert!(text.len() <= t.vt_out.max_frame());
            let value: serde_json::Value = serde_json::from_str(&text).unwrap();
            total += value["data"].as_str().unwrap().len();
            assert_eq!(value["cursor"]["position"], json!(total));
            assert_eq!(value.get("gap").is_some(), parts == 0);
            parts += 1;
            next = rest;
        }
        assert!(parts > 1);
        assert_eq!(total, 64 * 1024);
    }

    #[test]
    fn unnegotiated_binary_closes_with_1003() {
        let mut t = ConnTransport::new(true);
        let bytes = frame::encode(&Frame::data(StreamId::Control, 0, "{}"), false).unwrap();
        assert_eq!(code(t.inbound_binary(&bytes)), CLOSE_UNSUPPORTED_DATA);
        assert_eq!(
            code(t.inbound_binary(b"not a frame")),
            CLOSE_UNSUPPORTED_DATA
        );
        // A codec-only grant is no grant.
        t.negotiate(&json!({"type": "transport_negotiate", "offer": ["codec/schema-binary-v1"]}));
        assert_eq!(code(t.inbound_binary(&bytes)), CLOSE_UNSUPPORTED_DATA);
    }

    #[test]
    fn negotiated_frames_decode_and_bad_ones_close() {
        let mut t = granted(false);
        let bytes =
            frame::encode(&Frame::data(StreamId::Control, 0, r#"{"type":"x"}"#), false).unwrap();
        assert!(
            matches!(t.inbound_binary(&bytes), Inbound::Text { ref text, ack: None } if text == r#"{"type":"x"}"#)
        );
        let packed =
            frame::encode(&Frame::data(StreamId::Bulk, 0, "y".repeat(4096)), true).unwrap();
        assert_eq!(
            code(t.inbound_binary(&packed)),
            CLOSE_UNSUPPORTED_DATA,
            "zstd not granted"
        );
        assert_eq!(code(t.inbound_binary(b"GSB1")), CLOSE_PROTOCOL_ERROR);
        let mut zstd = granted(true);
        assert!(matches!(zstd.inbound_binary(&packed), Inbound::Text { .. }));
        // A header that declares more than the cap is refused before decoding.
        let mut huge = packed.clone();
        huge[12..16].copy_from_slice(&(64u32 * 1024 * 1024).to_be_bytes());
        assert_eq!(code(zstd.inbound_binary(&huge)), CLOSE_TOO_BIG);
        // A bomb that lies about its size stops at the declared size.
        let bomb = zstd::bulk::compress(&vec![b'a'; 32 * 1024 * 1024], 19).unwrap();
        let mut lying = packed[..frame::HEADER_LEN].to_vec();
        lying[12..16].copy_from_slice(&4096u32.to_be_bytes());
        lying[16..20].copy_from_slice(&(bomb.len() as u32).to_be_bytes());
        lying.extend_from_slice(&bomb);
        assert_eq!(code(zstd.inbound_binary(&lying)), CLOSE_INVALID_PAYLOAD);
    }

    #[tokio::test]
    async fn a_compressed_frame_with_a_secret_is_refused_and_a_plain_one_is_taken() {
        use crate::ws::client_compression::{
            MAGIC, SECRET_CLIENT_FRAME_TYPES, TAG_IDENTITY, TAG_ZSTD_RAW,
        };
        let z1 = |tag: u8, text: &str| {
            let body = match tag {
                TAG_IDENTITY => text.as_bytes().to_vec(),
                _ => zstd::bulk::compress(text.as_bytes(), 3).unwrap(),
            };
            let mut bytes = MAGIC.to_vec();
            bytes.extend([tag, 0]);
            bytes.extend((text.len() as u32).to_be_bytes());
            bytes.extend(body);
            bytes
        };
        let mut z1_conn = ConnTransport::new(true);
        z1_conn.negotiate(&json!({"type": "transport_negotiate", "offer": ["client_ws.zstd/1"]}));
        assert!(z1_conn.client_ws_zstd().is_enabled());
        let mut schema = granted(true);
        let pad = "a".repeat(4096);
        let compressed = |kind: &str| {
            [
                format!(r#"{{"type":"{kind}","pad":"{pad}"}}"#),
                format!(r#"{{"pad":"{pad}","type":"{kind}"}}"#),
            ]
        };
        for kind in SECRET_CLIENT_FRAME_TYPES {
            for text in compressed(kind) {
                let packed = z1(TAG_ZSTD_RAW, &text);
                assert_eq!(code(z1_conn.inbound_binary(&packed)), CLOSE_PROTOCOL_ERROR);
                let off_runtime = z1_conn.inbound_binary_off_runtime(packed).await;
                assert_eq!(code(off_runtime), CLOSE_PROTOCOL_ERROR);
                let frame = Frame::data(StreamId::Control, 0, text.as_str());
                let packed = frame::encode(&frame, true).unwrap();
                assert!(packed.len() < text.len(), "compressed");
                assert_eq!(code(schema.inbound_binary(&packed)), CLOSE_PROTOCOL_ERROR);

                let plain = z1(TAG_IDENTITY, &text);
                assert!(matches!(
                    z1_conn.inbound_binary(&plain),
                    Inbound::Text { .. }
                ));
                let plain = frame::encode(&frame, false).unwrap();
                assert!(matches!(
                    schema.inbound_binary(&plain),
                    Inbound::Text { .. }
                ));
            }
        }
        for text in compressed("list_threads") {
            let packed = z1(TAG_ZSTD_RAW, &text);
            assert!(matches!(
                z1_conn.inbound_binary(&packed),
                Inbound::Text { .. }
            ));
        }
    }

    #[test]
    fn s2_output_takes_credit_and_acks_free_it() {
        let mut t = granted(false);
        let delta = "v".repeat(64 * 1024);
        let mut sent = 0;
        while t.vt_ready() {
            assert!(matches!(t.outbound_vt(delta.clone()), Message::Binary(_)));
            sent += 1;
        }
        // The writer stops once a whole S2 frame (half the window) might not fit.
        assert_eq!(sent, 3);
        assert!(t.vt_out.in_flight_bytes() > CREDIT_WINDOW_BYTES / 2);
        let ack = frame::encode(&Frame::ack(StreamId::VtDelta, 1), false).unwrap();
        assert!(matches!(t.inbound_binary(&ack), Inbound::Handled));
        assert!(t.vt_ready());
        let beyond = frame::encode(&Frame::ack(StreamId::VtDelta, 99), false).unwrap();
        assert_eq!(code(t.inbound_binary(&beyond)), CLOSE_PROTOCOL_ERROR);
        // Without a grant terminal output stays text.
        let mut plain = ConnTransport::new(true);
        assert!(plain.vt_ready());
        assert!(matches!(plain.outbound_vt("{}".into()), Message::Text(_)));
    }

    #[test]
    fn inbound_s2_is_acknowledged_every_four_frames() {
        let mut t = granted(false);
        let mut acks = 0;
        for seq in 0..8 {
            let bytes = frame::encode(&Frame::data(StreamId::VtDelta, seq, "{}"), false).unwrap();
            match t.inbound_binary(&bytes) {
                Inbound::Text { ack: Some(ack), .. } => {
                    acks += 1;
                    assert_eq!(
                        frame::decode(&ack, DecodeLimits::new(false)).unwrap(),
                        Frame::ack(StreamId::VtDelta, seq)
                    );
                }
                Inbound::Text { ack: None, .. } => {}
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(acks, 2);
        let skipped = frame::encode(&Frame::data(StreamId::VtDelta, 42, "{}"), false).unwrap();
        assert_eq!(code(t.inbound_binary(&skipped)), CLOSE_PROTOCOL_ERROR);
    }
}
