//! 4-byte little-endian Native Messaging framing, symmetric 768 KiB UTF-8 chunking, and strict
//! duplicate-key JSON scanning for Chrome MV3 bridge frames.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::{
    CHUNK_STREAM_TTL_MS, CHUNK_THRESHOLD_BYTES, MAX_CHUNK_COUNT, MAX_CLIENT_FRAME_BYTES,
    MAX_CONCURRENT_CHUNK_STREAMS, MAX_HOST_FRAME_BYTES, PROTOCOL_VERSION,
};

/// Maximum JSON nesting depth allowed by the duplicate-key scanner.
const MAX_JSON_DEPTH: usize = 128;

/// Envelope overhead headroom reserved when slicing chunks into JSON frames.
const CHUNK_ENVELOPE_OVERHEAD_BYTES: usize = 256;

/// Errors raised while reading, writing, validating, or chunking bridge frames.
#[derive(Debug, thiserror::Error)]
pub enum FramingError {
    #[error("frame stream reached EOF")]
    Eof,
    #[error("frame length must be greater than zero")]
    EmptyFrame,
    #[error("frame size {actual} exceeds limit {max}")]
    FrameTooLarge { actual: usize, max: usize },
    #[error("frame is not valid UTF-8")]
    InvalidUtf8,
    #[error("invalid JSON syntax: {0}")]
    InvalidJson(&'static str),
    #[error("duplicate JSON object key rejected")]
    DuplicateJsonKey,
    #[error("invalid chunk frame: {0}")]
    InvalidChunk(&'static str),
    #[error("concurrent chunk stream limit exceeded")]
    ChunkStreamLimit,
    #[error("reassembled chunk payload exceeds limit {max}")]
    ChunkReassemblyTooLarge { max: usize },
    #[error("chunk stream expired")]
    ChunkExpired,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Wire representation of one chunk frame (`v: 1, t: "chunk"`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChunkFrame {
    pub v: u32,
    pub t: String,
    pub id: String,
    pub seq: usize,
    pub total: usize,
    pub data: String,
}

/// Read one 4-byte LE length-prefixed frame synchronously.
pub fn read_frame_sync<R: Read>(reader: &mut R, max_bytes: usize) -> Result<Vec<u8>, FramingError> {
    let mut len_buf = [0u8; 4];
    let mut read_so_far = 0usize;
    while read_so_far < 4 {
        let n = reader.read(&mut len_buf[read_so_far..])?;
        if n == 0 {
            if read_so_far == 0 {
                return Err(FramingError::Eof);
            }
            return Err(FramingError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "truncated frame length prefix",
            )));
        }
        read_so_far += n;
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 {
        return Err(FramingError::EmptyFrame);
    }
    if len > max_bytes {
        return Err(FramingError::FrameTooLarge {
            actual: len,
            max: max_bytes,
        });
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    Ok(payload)
}

/// Write one 4-byte LE length-prefixed frame synchronously and flush.
pub fn write_frame_sync<W: Write>(
    writer: &mut W,
    payload: &[u8],
    max_bytes: usize,
) -> Result<(), FramingError> {
    if payload.is_empty() {
        return Err(FramingError::EmptyFrame);
    }
    if payload.len() > max_bytes {
        return Err(FramingError::FrameTooLarge {
            actual: payload.len(),
            max: max_bytes,
        });
    }
    let len = u32::try_from(payload.len()).map_err(|_| FramingError::FrameTooLarge {
        actual: payload.len(),
        max: max_bytes,
    })?;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(payload)?;
    writer.flush()?;
    Ok(())
}

/// Read one 4-byte LE length-prefixed frame asynchronously.
pub async fn read_frame_async<R: AsyncRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Vec<u8>, FramingError> {
    let mut len_buf = [0u8; 4];
    let mut read_so_far = 0usize;
    while read_so_far < 4 {
        let n = reader.read(&mut len_buf[read_so_far..]).await?;
        if n == 0 {
            if read_so_far == 0 {
                return Err(FramingError::Eof);
            }
            return Err(FramingError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "truncated frame length prefix",
            )));
        }
        read_so_far += n;
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 {
        return Err(FramingError::EmptyFrame);
    }
    if len > max_bytes {
        return Err(FramingError::FrameTooLarge {
            actual: len,
            max: max_bytes,
        });
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload).await?;
    Ok(payload)
}

/// Write one 4-byte LE length-prefixed frame asynchronously and flush.
pub async fn write_frame_async<W: AsyncWrite + Unpin>(
    writer: &mut W,
    payload: &[u8],
    max_bytes: usize,
) -> Result<(), FramingError> {
    if payload.is_empty() {
        return Err(FramingError::EmptyFrame);
    }
    if payload.len() > max_bytes {
        return Err(FramingError::FrameTooLarge {
            actual: payload.len(),
            max: max_bytes,
        });
    }
    let len = u32::try_from(payload.len()).map_err(|_| FramingError::FrameTooLarge {
        actual: payload.len(),
        max: max_bytes,
    })?;
    writer.write_all(&len.to_le_bytes()).await?;
    writer.write_all(payload).await?;
    writer.flush().await?;
    Ok(())
}

/// Encode a serialized JSON UTF-8 string into one or more outbound wire frames.
///
/// Payloads `<= chunk_threshold` bytes are emitted as a single frame (provided they also fit
/// within `max_single_frame_bytes`). Larger payloads are split symmetrically into UTF-8
/// `chunk` envelopes whose serialized JSON byte lengths are guaranteed to stay within
/// `max_single_frame_bytes` (even when `data` contains JSON-escaped quotes/backslashes).
pub fn encode_outbound_frames(
    payload: &str,
    chunk_threshold: usize,
    max_single_frame_bytes: usize,
) -> Result<Vec<Vec<u8>>, FramingError> {
    if payload.is_empty() {
        return Err(FramingError::EmptyFrame);
    }
    if payload.len() > MAX_CLIENT_FRAME_BYTES {
        return Err(FramingError::FrameTooLarge {
            actual: payload.len(),
            max: MAX_CLIENT_FRAME_BYTES,
        });
    }
    let effective_threshold = chunk_threshold
        .min(max_single_frame_bytes)
        .min(CHUNK_THRESHOLD_BYTES);
    if payload.len() <= effective_threshold && payload.len() <= max_single_frame_bytes {
        return Ok(vec![payload.as_bytes().to_vec()]);
    }
    if max_single_frame_bytes <= CHUNK_ENVELOPE_OVERHEAD_BYTES + 16 {
        return Err(FramingError::InvalidChunk(
            "single frame limit too small for chunk envelope",
        ));
    }

    // Budget for the JSON-encoded `data` string contents (excluding envelope fields).
    let max_encoded_data_bytes =
        (max_single_frame_bytes - CHUNK_ENVELOPE_OVERHEAD_BYTES).min(effective_threshold.max(1024));
    let mut slices: Vec<&str> = Vec::new();
    let mut start = 0usize;
    while start < payload.len() {
        let mut end = start;
        let mut encoded_bytes = 0usize;
        let mut raw_bytes = 0usize;
        for (rel_idx, ch) in payload[start..].char_indices() {
            let char_raw = ch.len_utf8();
            let char_escaped = json_escaped_len(ch);
            if raw_bytes > 0
                && (encoded_bytes + char_escaped > max_encoded_data_bytes
                    || raw_bytes + char_raw > effective_threshold)
            {
                break;
            }
            raw_bytes += char_raw;
            encoded_bytes += char_escaped;
            end = start + rel_idx + char_raw;
        }
        if end == start {
            return Err(FramingError::InvalidChunk(
                "single UTF-8 character exceeds chunk budget",
            ));
        }
        slices.push(&payload[start..end]);
        start = end;
        if slices.len() > MAX_CHUNK_COUNT {
            return Err(FramingError::InvalidChunk(
                "chunk count exceeds MAX_CHUNK_COUNT",
            ));
        }
    }

    let id = format!("chk_{}", &uuid::Uuid::new_v4().simple().to_string()[..16]);
    let total = slices.len();
    let mut out = Vec::with_capacity(total);
    for (seq, slice) in slices.into_iter().enumerate() {
        let chunk = ChunkFrame {
            v: PROTOCOL_VERSION,
            t: "chunk".to_owned(),
            id: id.clone(),
            seq,
            total,
            data: slice.to_owned(),
        };
        let encoded = serde_json::to_vec(&chunk)
            .map_err(|_| FramingError::InvalidChunk("failed to serialize chunk"))?;
        if encoded.len() > max_single_frame_bytes {
            return Err(FramingError::FrameTooLarge {
                actual: encoded.len(),
                max: max_single_frame_bytes,
            });
        }
        out.push(encoded);
    }
    Ok(out)
}

/// Convenience wrapper using the Host -> Extension defaults (`768 KiB` threshold, `900,000 B` cap).
pub fn encode_host_outbound_frames(payload: &str) -> Result<Vec<Vec<u8>>, FramingError> {
    encode_outbound_frames(payload, CHUNK_THRESHOLD_BYTES, MAX_HOST_FRAME_BYTES)
}

fn json_escaped_len(ch: char) -> usize {
    match ch {
        '"' | '\\' | '\x08' | '\x0c' | '\n' | '\r' | '\t' => 2,
        c if (c as u32) < 0x20 => 6, // \u00XX
        c => c.len_utf8(),
    }
}

struct InFlightChunkStream {
    created_at_ms: u64,
    total: usize,
    next_seq: usize,
    buf: String,
}

/// Bounded fail-closed chunk reassembler (`total <= 12`, `<= 8 MiB`, `<= 8` streams, `30 s` TTL).
pub struct ChunkReassembler {
    streams: HashMap<String, InFlightChunkStream>,
    max_reassembled_bytes: usize,
    max_streams: usize,
    ttl_ms: u64,
}

impl Default for ChunkReassembler {
    fn default() -> Self {
        Self::new()
    }
}

impl ChunkReassembler {
    pub fn new() -> Self {
        Self {
            streams: HashMap::new(),
            max_reassembled_bytes: MAX_CLIENT_FRAME_BYTES,
            max_streams: MAX_CONCURRENT_CHUNK_STREAMS,
            ttl_ms: CHUNK_STREAM_TTL_MS,
        }
    }

    /// Number of currently active incomplete streams.
    pub fn active_stream_count(&self) -> usize {
        self.streams.len()
    }

    /// Sweep any streams older than `ttl_ms` relative to `now_ms`.
    pub fn evict_expired(&mut self, now_ms: u64) {
        let ttl = self.ttl_ms;
        self.streams
            .retain(|_, stream| now_ms.saturating_sub(stream.created_at_ms) <= ttl);
    }

    /// Feed a chunk frame. Returns `Ok(Some(reassembled))` when the final chunk completes,
    /// `Ok(None)` when waiting for subsequent chunks, or `Err` (immediately evicting the stream).
    pub fn feed(&mut self, frame: ChunkFrame, now_ms: u64) -> Result<Option<String>, FramingError> {
        self.evict_expired(now_ms);
        if frame.v != PROTOCOL_VERSION || frame.t != "chunk" {
            return Err(FramingError::InvalidChunk("invalid chunk version or type"));
        }
        if frame.id.is_empty()
            || frame.id.len() > 64
            || !frame
                .id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(FramingError::InvalidChunk("invalid chunk stream id"));
        }
        if frame.total == 0 || frame.total > MAX_CHUNK_COUNT {
            self.streams.remove(&frame.id);
            return Err(FramingError::InvalidChunk(
                "chunk total out of range (1..=12)",
            ));
        }
        if frame.seq >= frame.total {
            self.streams.remove(&frame.id);
            return Err(FramingError::InvalidChunk("chunk seq >= total"));
        }

        if frame.seq == 0 {
            if self.streams.contains_key(&frame.id) {
                self.streams.remove(&frame.id);
                return Err(FramingError::InvalidChunk("duplicate initial chunk seq=0"));
            }
            if self.streams.len() >= self.max_streams {
                return Err(FramingError::ChunkStreamLimit);
            }
            if frame.data.len() > self.max_reassembled_bytes {
                return Err(FramingError::ChunkReassemblyTooLarge {
                    max: self.max_reassembled_bytes,
                });
            }
            if frame.total == 1 {
                return Ok(Some(frame.data));
            }
            self.streams.insert(
                frame.id,
                InFlightChunkStream {
                    created_at_ms: now_ms,
                    total: frame.total,
                    next_seq: 1,
                    buf: frame.data,
                },
            );
            return Ok(None);
        }

        let Some(stream) = self.streams.get_mut(&frame.id) else {
            return Err(FramingError::InvalidChunk(
                "received non-zero chunk for unknown or expired stream",
            ));
        };
        if now_ms.saturating_sub(stream.created_at_ms) > self.ttl_ms {
            self.streams.remove(&frame.id);
            return Err(FramingError::ChunkExpired);
        }
        if stream.total != frame.total {
            self.streams.remove(&frame.id);
            return Err(FramingError::InvalidChunk("chunk total mismatch"));
        }
        if stream.next_seq != frame.seq {
            self.streams.remove(&frame.id);
            return Err(FramingError::InvalidChunk(
                "out-of-order or duplicate chunk seq",
            ));
        }
        if stream.buf.len().saturating_add(frame.data.len()) > self.max_reassembled_bytes {
            self.streams.remove(&frame.id);
            return Err(FramingError::ChunkReassemblyTooLarge {
                max: self.max_reassembled_bytes,
            });
        }

        stream.buf.push_str(&frame.data);
        stream.next_seq += 1;
        if stream.next_seq == stream.total {
            let finished = self
                .streams
                .remove(&frame.id)
                .map(|s| s.buf)
                .ok_or(FramingError::InvalidChunk("stream vanished"))?;
            return Ok(Some(finished));
        }
        Ok(None)
    }
}

/// Parse raw JSON bytes and return `Ok(true)` if any JSON object anywhere in the payload contains
/// duplicate keys (after full RFC 8259 string unescaping), `Ok(false)` if every object has unique
/// keys, or `Err` on invalid JSON syntax or excessive nesting depth.
pub fn has_duplicate_json_object_keys(input: &[u8]) -> Result<bool, FramingError> {
    let text = std::str::from_utf8(input).map_err(|_| FramingError::InvalidUtf8)?;
    let mut scanner = JsonScanner {
        bytes: text.as_bytes(),
        pos: 0,
        has_dup: false,
    };
    scanner.skip_ws();
    scanner.scan_value(0)?;
    scanner.skip_ws();
    if scanner.pos != scanner.bytes.len() {
        return Err(FramingError::InvalidJson("trailing data after JSON value"));
    }
    Ok(scanner.has_dup)
}

/// Reject any JSON payload that fails UTF-8, JSON syntax, or contains duplicate object keys.
pub fn reject_duplicate_json_object_keys(input: &[u8]) -> Result<(), FramingError> {
    if has_duplicate_json_object_keys(input)? {
        return Err(FramingError::DuplicateJsonKey);
    }
    Ok(())
}

struct JsonScanner<'a> {
    bytes: &'a [u8],
    pos: usize,
    has_dup: bool,
}

impl<'a> JsonScanner<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn scan_value(&mut self, depth: usize) -> Result<(), FramingError> {
        if depth > MAX_JSON_DEPTH {
            return Err(FramingError::InvalidJson("JSON nesting depth exceeded"));
        }
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.scan_object(depth + 1),
            Some(b'[') => self.scan_array(depth + 1),
            Some(b'"') => {
                let _ = self.parse_string()?;
                Ok(())
            }
            Some(b't') => self.expect_literal(b"true"),
            Some(b'f') => self.expect_literal(b"false"),
            Some(b'n') => self.expect_literal(b"null"),
            Some(b'-' | b'0'..=b'9') => self.scan_number(),
            _ => Err(FramingError::InvalidJson("unexpected token")),
        }
    }

    fn scan_object(&mut self, depth: usize) -> Result<(), FramingError> {
        self.pos += 1; // '{'
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(());
        }
        let mut keys = HashSet::new();
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(FramingError::InvalidJson("expected object key string"));
            }
            let key = self.parse_string()?;
            if !keys.insert(key) {
                self.has_dup = true;
            }
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(FramingError::InvalidJson("expected ':' after object key"));
            }
            self.pos += 1;
            self.scan_value(depth)?;
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => return Err(FramingError::InvalidJson("expected ',' or '}' in object")),
            }
        }
    }

    fn scan_array(&mut self, depth: usize) -> Result<(), FramingError> {
        self.pos += 1; // '['
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(());
        }
        loop {
            self.scan_value(depth)?;
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(());
                }
                _ => return Err(FramingError::InvalidJson("expected ',' or ']' in array")),
            }
        }
    }

    fn expect_literal(&mut self, lit: &[u8]) -> Result<(), FramingError> {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(FramingError::InvalidJson("invalid JSON literal"))
        }
    }

    fn scan_number(&mut self) -> Result<(), FramingError> {
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(FramingError::InvalidJson("invalid JSON number")),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(FramingError::InvalidJson("invalid JSON fractional number"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(FramingError::InvalidJson("invalid JSON exponent"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        Ok(())
    }

    fn parse_string(&mut self) -> Result<String, FramingError> {
        if self.peek() != Some(b'"') {
            return Err(FramingError::InvalidJson("expected '\"'"));
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            match b {
                b'"' => {
                    self.pos += 1;
                    return Ok(out);
                }
                b'\\' => {
                    self.pos += 1;
                    let esc = self
                        .peek()
                        .ok_or(FramingError::InvalidJson("unterminated escape"))?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\x08'),
                        b'f' => out.push('\x0c'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let code = self.parse_hex4()?;
                            if (0xD800..=0xDBFF).contains(&code) {
                                // High surrogate must be followed by \uXXXX low surrogate.
                                if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                                    return Err(FramingError::InvalidJson(
                                        "unpaired high surrogate",
                                    ));
                                }
                                self.pos += 2;
                                let low = self.parse_hex4()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err(FramingError::InvalidJson("invalid low surrogate"));
                                }
                                let scalar = 0x10000
                                    + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                let ch = char::from_u32(scalar)
                                    .ok_or(FramingError::InvalidJson("invalid Unicode scalar"))?;
                                out.push(ch);
                            } else if (0xDC00..=0xDFFF).contains(&code) {
                                return Err(FramingError::InvalidJson("unpaired low surrogate"));
                            } else {
                                let ch = char::from_u32(code as u32)
                                    .ok_or(FramingError::InvalidJson("invalid Unicode scalar"))?;
                                out.push(ch);
                            }
                        }
                        _ => return Err(FramingError::InvalidJson("invalid escape character")),
                    }
                }
                0x00..=0x1F => {
                    return Err(FramingError::InvalidJson("unescaped control character"));
                }
                _ => {
                    // Valid UTF-8 slice verified up front; copy full UTF-8 character.
                    let rest = std::str::from_utf8(&self.bytes[self.pos..])
                        .map_err(|_| FramingError::InvalidUtf8)?;
                    let ch = rest
                        .chars()
                        .next()
                        .ok_or(FramingError::InvalidJson("unterminated string"))?;
                    out.push(ch);
                    self.pos += ch.len_utf8();
                }
            }
        }
        Err(FramingError::InvalidJson("unterminated JSON string"))
    }

    fn parse_hex4(&mut self) -> Result<u16, FramingError> {
        let slice = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or(FramingError::InvalidJson("truncated \\uXXXX escape"))?;
        self.pos += 4;
        let mut val = 0u16;
        for &b in slice {
            let digit = match b {
                b'0'..=b'9' => (b - b'0') as u16,
                b'a'..=b'f' => (b - b'a' + 10) as u16,
                b'A'..=b'F' => (b - b'A' + 10) as u16,
                _ => return Err(FramingError::InvalidJson("invalid hex digit in \\uXXXX")),
            };
            val = (val << 4) | digit;
        }
        Ok(val)
    }
}
