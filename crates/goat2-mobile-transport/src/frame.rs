//! SchemaBinary v1 frames.
//!
//! A frame is a fixed 20-byte header and a payload. In v1 the decoded payload of a data frame is the
//! UTF-8 JSON text of one protocol frame, the same document the text channel carries, so every
//! receiver runs the same validation on both paths. All integers are big-endian.
//!
//! | bytes | field |
//! |---|---|
//! | 0..4 | magic `GSB1` |
//! | 4 | version, 1 |
//! | 5 | flags: 0x01 zstd payload, 0x02 acknowledgement, 0x04 idempotent |
//! | 6 | stream: 0 control (S0), 1 bulk (S1), 2 VT delta (S2) |
//! | 7 | reserved, 0 |
//! | 8..12 | sequence number on the stream (for an acknowledgement: acknowledged through) |
//! | 12..16 | decoded payload length |
//! | 16..20 | wire payload length |
//!
//! Decoding checks the whole header first: unknown flags, versions or streams, a declared size over
//! the cap, or a wire length that does not match the bytes are refused before a payload byte is
//! touched. A zstd payload is decoded with an 8 MiB window limit into at most the declared size; a
//! payload that would grow past it is refused (a compression bomb costs at most the cap).

use std::io::Read;

/// Frame magic.
pub const MAGIC: [u8; 4] = *b"GSB1";
/// The only version this crate speaks.
pub const VERSION: u8 = 1;
/// Header length.
pub const HEADER_LEN: usize = 20;
/// Hard cap on a decoded payload, the same 8 MiB the text channel allows for one frame.
pub const MAX_DECODED_BYTES: usize = 8 * 1024 * 1024;
/// Hard cap on a whole encoded frame (header and wire payload): one WebSocket message may carry at
/// most 8 MiB on either side, so an uncompressed payload is at most [MAX_WIRE_PAYLOAD_BYTES].
pub const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;
/// Largest wire payload: [MAX_FRAME_BYTES] less the header.
pub const MAX_WIRE_PAYLOAD_BYTES: usize = MAX_FRAME_BYTES - HEADER_LEN;
/// zstd window limit while decoding (2^23 = 8 MiB): a frame asking for a larger window is refused.
pub const ZSTD_WINDOW_LOG_MAX: u32 = 23;
/// Payloads smaller than this are never compressed.
pub const COMPRESS_MIN_BYTES: usize = 1024;

pub const FLAG_ZSTD: u8 = 0x01;
pub const FLAG_ACK: u8 = 0x02;
pub const FLAG_IDEMPOTENT: u8 = 0x04;
const KNOWN_FLAGS: u8 = FLAG_ZSTD | FLAG_ACK | FLAG_IDEMPOTENT;

/// The three priority streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum StreamId {
    /// S0: control frames, never delayed or credit-limited.
    Control = 0,
    /// S1: bulk transfers.
    Bulk = 1,
    /// S2: terminal (VT) deltas, limited by the credit window.
    VtDelta = 2,
}

impl StreamId {
    pub fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Control),
            1 => Some(Self::Bulk),
            2 => Some(Self::VtDelta),
            _ => None,
        }
    }
}

/// What a frame carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameKind {
    /// A protocol frame's JSON text.
    Data(String),
    /// Acknowledges every frame of `stream` up to and including `seq`.
    Ack,
}

/// One decoded frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub stream: StreamId,
    pub seq: u32,
    /// The sender marks frames that are safe to replay (the only ones it may send as 0-RTT data).
    pub idempotent: bool,
    pub kind: FrameKind,
}

impl Frame {
    pub fn data(stream: StreamId, seq: u32, text: impl Into<String>) -> Self {
        Self {
            stream,
            seq,
            idempotent: false,
            kind: FrameKind::Data(text.into()),
        }
    }

    pub fn ack(stream: StreamId, through: u32) -> Self {
        Self {
            stream,
            seq: through,
            idempotent: false,
            kind: FrameKind::Ack,
        }
    }

    pub fn idempotent(mut self) -> Self {
        self.idempotent = true;
        self
    }

    /// The JSON text of a data frame.
    pub fn text(&self) -> Option<&str> {
        match &self.kind {
            FrameKind::Data(text) => Some(text),
            FrameKind::Ack => None,
        }
    }
}

/// Why a frame was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("frame shorter than its header")]
    Truncated,
    #[error("bad magic")]
    BadMagic,
    #[error("unsupported version {0}")]
    UnsupportedVersion(u8),
    #[error("unknown flags {0:#04x}")]
    UnknownFlags(u8),
    #[error("unknown stream {0}")]
    UnknownStream(u8),
    #[error("reserved byte is not zero")]
    Reserved,
    #[error("declared size {0} is over the {MAX_DECODED_BYTES}-byte cap")]
    TooLarge(u64),
    #[error("wire length does not match the frame")]
    LengthMismatch,
    #[error("compressed frame but zstd was not negotiated")]
    CompressionNotNegotiated,
    #[error("zstd payload is invalid or larger than declared")]
    BadCompression,
    #[error("payload is not UTF-8")]
    NotUtf8,
    #[error("malformed acknowledgement")]
    BadAck,
}

/// What a receiver allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeLimits {
    /// zstd payloads are accepted only when `codec/zstd-v1` was negotiated.
    pub allow_zstd: bool,
    /// Never above [MAX_DECODED_BYTES].
    pub max_decoded: usize,
}

impl DecodeLimits {
    pub fn new(allow_zstd: bool) -> Self {
        Self {
            allow_zstd,
            max_decoded: MAX_DECODED_BYTES,
        }
    }

    fn cap(&self) -> usize {
        self.max_decoded.min(MAX_DECODED_BYTES)
    }
}

/// A checked header: everything a reader needs before it reads the payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub flags: u8,
    pub stream: StreamId,
    pub seq: u32,
    pub decoded_len: usize,
    pub wire_len: usize,
}

impl Header {
    /// Checks a header against the limits. Run before reading or decoding any payload.
    pub fn parse(bytes: &[u8; HEADER_LEN], limits: DecodeLimits) -> Result<Self, FrameError> {
        if bytes[0..4] != MAGIC {
            return Err(FrameError::BadMagic);
        }
        if bytes[4] != VERSION {
            return Err(FrameError::UnsupportedVersion(bytes[4]));
        }
        let flags = bytes[5];
        if flags & !KNOWN_FLAGS != 0 {
            return Err(FrameError::UnknownFlags(flags));
        }
        let stream = StreamId::from_u8(bytes[6]).ok_or(FrameError::UnknownStream(bytes[6]))?;
        if bytes[7] != 0 {
            return Err(FrameError::Reserved);
        }
        let word = |at: usize| {
            u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        let seq = word(8);
        let decoded_len = word(12) as usize;
        let wire_len = word(16) as usize;
        let cap = limits.cap();
        if decoded_len > cap {
            return Err(FrameError::TooLarge(decoded_len as u64));
        }
        if wire_len > cap.min(MAX_WIRE_PAYLOAD_BYTES) {
            return Err(FrameError::TooLarge(wire_len as u64));
        }
        if flags & FLAG_ACK != 0 {
            if flags != FLAG_ACK || decoded_len != 0 || wire_len != 0 {
                return Err(FrameError::BadAck);
            }
        } else if flags & FLAG_ZSTD != 0 {
            if !limits.allow_zstd {
                return Err(FrameError::CompressionNotNegotiated);
            }
        } else if decoded_len != wire_len {
            return Err(FrameError::LengthMismatch);
        }
        Ok(Self {
            flags,
            stream,
            seq,
            decoded_len,
            wire_len,
        })
    }

    /// Decodes the payload that follows this header.
    pub fn decode_payload(&self, wire: &[u8]) -> Result<Frame, FrameError> {
        if wire.len() != self.wire_len {
            return Err(FrameError::LengthMismatch);
        }
        let idempotent = self.flags & FLAG_IDEMPOTENT != 0;
        if self.flags & FLAG_ACK != 0 {
            return Ok(Frame {
                stream: self.stream,
                seq: self.seq,
                idempotent: false,
                kind: FrameKind::Ack,
            });
        }
        let payload = if self.flags & FLAG_ZSTD != 0 {
            bounded_zstd_decode(wire, self.decoded_len)?
        } else {
            wire.to_vec()
        };
        let text = String::from_utf8(payload).map_err(|_| FrameError::NotUtf8)?;
        Ok(Frame {
            stream: self.stream,
            seq: self.seq,
            idempotent,
            kind: FrameKind::Data(text),
        })
    }
}

fn bounded_zstd_decode(wire: &[u8], declared: usize) -> Result<Vec<u8>, FrameError> {
    let mut decoder =
        zstd::stream::read::Decoder::with_buffer(wire).map_err(|_| FrameError::BadCompression)?;
    decoder
        .window_log_max(ZSTD_WINDOW_LOG_MAX)
        .map_err(|_| FrameError::BadCompression)?;
    let mut out = Vec::with_capacity(declared.min(64 * 1024));
    // One byte past the declared size tells a lying header from an exact one; nothing more is read.
    decoder
        .take(declared as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|_| FrameError::BadCompression)?;
    if out.len() != declared {
        return Err(FrameError::BadCompression);
    }
    Ok(out)
}

/// Decodes one whole frame (a WebSocket binary message).
pub fn decode(bytes: &[u8], limits: DecodeLimits) -> Result<Frame, FrameError> {
    let Some((head, wire)) = bytes.split_first_chunk::<HEADER_LEN>() else {
        return Err(FrameError::Truncated);
    };
    Header::parse(head, limits)?.decode_payload(wire)
}

/// Encodes a frame. With `compress` a data payload of at least [COMPRESS_MIN_BYTES] is zstd
/// compressed when that makes it smaller; pass `compress` only when `codec/zstd-v1` was negotiated.
pub fn encode(frame: &Frame, compress: bool) -> Result<Vec<u8>, FrameError> {
    let (mut flags, decoded_len, wire): (u8, usize, Vec<u8>) = match &frame.kind {
        FrameKind::Ack => (FLAG_ACK, 0, Vec::new()),
        FrameKind::Data(text) => {
            let raw = text.as_bytes();
            if raw.len() > MAX_DECODED_BYTES {
                return Err(FrameError::TooLarge(raw.len() as u64));
            }
            let packed = (compress && raw.len() >= COMPRESS_MIN_BYTES)
                .then(|| zstd::bulk::compress(raw, 3).ok())
                .flatten()
                .filter(|packed| packed.len() < raw.len());
            match packed {
                Some(packed) => (FLAG_ZSTD, raw.len(), packed),
                None => (0, raw.len(), raw.to_vec()),
            }
        }
    };
    if wire.len() > MAX_WIRE_PAYLOAD_BYTES {
        return Err(FrameError::TooLarge((HEADER_LEN + wire.len()) as u64));
    }
    if frame.idempotent && matches!(frame.kind, FrameKind::Data(_)) {
        flags |= FLAG_IDEMPOTENT;
    }
    let mut out = Vec::with_capacity(HEADER_LEN + wire.len());
    out.extend_from_slice(&MAGIC);
    out.push(VERSION);
    out.push(flags);
    out.push(frame.stream as u8);
    out.push(0);
    out.extend_from_slice(&frame.seq.to_be_bytes());
    out.extend_from_slice(&(decoded_len as u32).to_be_bytes());
    out.extend_from_slice(&(wire.len() as u32).to_be_bytes());
    out.extend_from_slice(&wire);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header_with(decoded: u32, wire: u32, flags: u8) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&[VERSION, flags, 2, 0]);
        out.extend_from_slice(&7u32.to_be_bytes());
        out.extend_from_slice(&decoded.to_be_bytes());
        out.extend_from_slice(&wire.to_be_bytes());
        out
    }

    #[test]
    fn round_trips_plain_and_compressed() {
        let text = format!(
            "{{\"type\":\"terminal_output\",\"data\":\"{}\"}}",
            "ab".repeat(4000)
        );
        for compress in [false, true] {
            let frame = Frame::data(StreamId::VtDelta, 41, text.clone()).idempotent();
            let bytes = encode(&frame, compress).unwrap();
            assert_eq!(bytes[5] & FLAG_ZSTD != 0, compress, "compression flag");
            if compress {
                assert!(bytes.len() < text.len() / 4, "repetitive text compresses");
            }
            assert_eq!(decode(&bytes, DecodeLimits::new(true)).unwrap(), frame);
        }
        let ack = encode(&Frame::ack(StreamId::VtDelta, 9), false).unwrap();
        assert_eq!(ack.len(), HEADER_LEN);
        assert_eq!(
            decode(&ack, DecodeLimits::new(false)).unwrap(),
            Frame::ack(StreamId::VtDelta, 9)
        );
    }

    #[test]
    fn zip_bomb_is_refused_at_the_cap() {
        // 64 MiB of zeros compresses to a few KiB; a header may only declare 8 MiB.
        let bomb = zstd::bulk::compress(&vec![0u8; 64 * 1024 * 1024], 19).unwrap();
        assert!(bomb.len() < 64 * 1024);
        let mut lying = header_with(MAX_DECODED_BYTES as u32, bomb.len() as u32, FLAG_ZSTD);
        lying.extend_from_slice(&bomb);
        assert_eq!(
            decode(&lying, DecodeLimits::new(true)),
            Err(FrameError::BadCompression)
        );
        let mut honest = header_with(64 * 1024 * 1024, bomb.len() as u32, FLAG_ZSTD);
        honest.extend_from_slice(&bomb);
        assert_eq!(
            decode(&honest, DecodeLimits::new(true)),
            Err(FrameError::TooLarge(64 * 1024 * 1024)),
            "refused from the header, before decoding"
        );
    }

    #[test]
    fn header_is_checked_before_the_payload() {
        let limits = DecodeLimits::new(false);
        assert_eq!(decode(b"GSB1", limits), Err(FrameError::Truncated));
        let mut bad = header_with(0, 0, 0);
        bad[0] = b'X';
        assert_eq!(decode(&bad, limits), Err(FrameError::BadMagic));
        let mut bad = header_with(0, 0, 0);
        bad[4] = 2;
        assert_eq!(decode(&bad, limits), Err(FrameError::UnsupportedVersion(2)));
        assert_eq!(
            decode(&header_with(0, 0, 0x80), limits),
            Err(FrameError::UnknownFlags(0x80))
        );
        let mut bad = header_with(0, 0, 0);
        bad[6] = 3;
        assert_eq!(decode(&bad, limits), Err(FrameError::UnknownStream(3)));
        assert_eq!(
            decode(&header_with(3, 3, 0), limits),
            Err(FrameError::LengthMismatch)
        );
        assert_eq!(
            decode(&header_with(5, 5, FLAG_ZSTD), limits),
            Err(FrameError::CompressionNotNegotiated)
        );
        assert_eq!(
            decode(&header_with(1, 1, FLAG_ACK), limits),
            Err(FrameError::BadAck)
        );
        let mut not_utf8 = header_with(2, 2, 0);
        not_utf8.extend_from_slice(&[0xff, 0xfe]);
        assert_eq!(decode(&not_utf8, limits), Err(FrameError::NotUtf8));
        let too_big = "x".repeat(MAX_DECODED_BYTES + 1);
        assert!(matches!(
            encode(&Frame::data(StreamId::Bulk, 0, too_big), false),
            Err(FrameError::TooLarge(_))
        ));
    }

    #[test]
    fn a_whole_frame_fits_one_8_mib_message() {
        let fits = encode(
            &Frame::data(StreamId::Bulk, 0, "x".repeat(MAX_WIRE_PAYLOAD_BYTES)),
            false,
        )
        .unwrap();
        assert_eq!(fits.len(), MAX_FRAME_BYTES);
        assert_eq!(
            decode(&fits, DecodeLimits::new(false))
                .unwrap()
                .text()
                .map(str::len),
            Some(MAX_WIRE_PAYLOAD_BYTES)
        );
        assert_eq!(
            encode(
                &Frame::data(StreamId::Bulk, 0, "x".repeat(MAX_WIRE_PAYLOAD_BYTES + 1)),
                false
            ),
            Err(FrameError::TooLarge(MAX_FRAME_BYTES as u64 + 1))
        );
        // The same payload compressed fits: the decoded cap stays 8 MiB.
        let packed = encode(
            &Frame::data(StreamId::Bulk, 0, "x".repeat(MAX_DECODED_BYTES)),
            true,
        )
        .unwrap();
        assert_eq!(
            decode(&packed, DecodeLimits::new(true))
                .unwrap()
                .text()
                .map(str::len),
            Some(MAX_DECODED_BYTES)
        );
        let mut over = header_with(
            (MAX_WIRE_PAYLOAD_BYTES + 1) as u32,
            (MAX_WIRE_PAYLOAD_BYTES + 1) as u32,
            0,
        );
        over.resize(MAX_FRAME_BYTES + 1, b'x');
        assert_eq!(
            decode(&over, DecodeLimits::new(false)),
            Err(FrameError::TooLarge(MAX_WIRE_PAYLOAD_BYTES as u64 + 1))
        );
    }
}
