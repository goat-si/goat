// Parity-Pair: packages/goat2-client/src/terminalBinaryFrame.ts
//! Binary framing (`T1`, capability `terminal_ws.binary/1`) for raw terminal PTY output,
//! streaming UTF-8 decoding across split multi-byte chunk boundaries, legacy JSON fallback,
//! and canonical `ClientFrame::TerminalInput` encoding (`#6884`).
//!
//! Wire layout (28-byte fixed big-endian header, byte-for-byte identical to
//! `crates/goat2-host-ports/src/terminal/ws/binary.rs` and `packages/goat2-client/src/terminalBinaryFrame.ts`):
//! - `0..2`   magic `T1` (`[0x54, 0x31]`)
//! - `2`      version/kind (`0x01` = raw PTY output, host-to-client only)
//! - `3`      flags (`bit 0` = `gap`, `bit 1` = `reset`, `bit 2` = `seq`, bits `3..7` reserved = 0)
//! - `4..12`  `epoch: u64` big-endian
//! - `12..20` `position: u64` big-endian
//! - `20..22` `sub_id_len: u16` big-endian (must be > 0)
//! - `22..24` `terminal_id_len: u16` big-endian (must be > 0)
//! - `24..28` `data_len: u32` big-endian
//! - `28..`   with `seq`: `seq: u64` big-endian; then `sub_id` (strict UTF-8), `terminal_id` (strict UTF-8),
//!   `data` (raw PTY bytes)
//!
//! A host sends `seq` only on a connection it granted `terminal_seq/1` (`#7062`).

use crate::routing::WireMachineRef;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use thiserror::Error;

/// Transport capability token offered in `transport_negotiate` for binary PTY output frames.
pub const TERMINAL_WS_BINARY_CAP: &str = "terminal_ws.binary/1";
/// 2-byte frame magic distinguishing `terminal_ws.binary/1` from `Z1`, `GSB1`, and JSON `{`.
pub const TERMINAL_BINARY_MAGIC: [u8; 2] = *b"T1";
/// Frame version/kind for raw terminal PTY output (`0x01`).
pub const TERMINAL_BINARY_VERSION_OUTPUT: u8 = 0x01;
/// Header flag: bytes between the previous cursor and this chunk were dropped (`gap: true`).
pub const TERMINAL_BINARY_FLAG_GAP: u8 = 0x01;
/// Header flag: client must reset its terminal emulator before applying `data` (`reset: true`).
pub const TERMINAL_BINARY_FLAG_RESET: u8 = 0x02;
/// Header flag: the attach's newest output event number follows the fixed header (`terminal_seq/1`).
const TERMINAL_BINARY_FLAG_SEQ: u8 = 0x04;
/// Byte length of that number.
const TERMINAL_BINARY_SEQ_LEN: usize = 8;
/// Fixed big-endian header byte length before variable-length IDs and raw PTY payload.
pub const TERMINAL_BINARY_HEADER_LEN: usize = 28;
/// Maximum wire frame bytes matching `goat2_contracts::limits::HOST_FRAME_MAX_BYTES` (`8 MiB`).
pub const TERMINAL_BINARY_MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;
/// Safe integer ceiling matching JS `Number.MAX_SAFE_INTEGER` and `goat2_contracts::safe_u64`.
const MAX_SAFE_U64: u64 = (1u64 << 53) - 1;

/// Typed codec errors for `T1` binary frames, legacy JSON fallback, and `terminal_input` encoding.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TerminalBinaryCodecError {
    #[error("truncated T1 binary header")]
    Truncated,
    #[error("T1 binary frame exceeds max frame size")]
    TooLarge,
    #[error("invalid T1 binary magic")]
    InvalidMagic,
    #[error("unsupported T1 binary version")]
    UnsupportedVersion,
    #[error("reserved T1 flag bits set")]
    ReservedFlags,
    #[error("empty or oversized sub_id / terminal_id")]
    EmptyId,
    #[error("T1 frame length mismatch")]
    LengthMismatch,
    #[error("invalid UTF-8 in T1 sub_id or terminal_id")]
    InvalidUtf8Id,
    #[error("cursor epoch, position or seq exceeds safe integer bound")]
    UnsafeCursor,
    #[error("invalid terminal JSON frame: {0}")]
    InvalidJson(String),
}

impl TerminalBinaryCodecError {
    /// Maps a `T1` binary decode error to the RFC 6455 WebSocket close code used by GOAT hosts.
    pub const fn ws_close_code(&self) -> u16 {
        match self {
            Self::TooLarge => 1009,
            Self::InvalidUtf8Id => 1007,
            Self::Truncated
            | Self::InvalidMagic
            | Self::UnsupportedVersion
            | Self::ReservedFlags
            | Self::EmptyId
            | Self::LengthMismatch
            | Self::UnsafeCursor
            | Self::InvalidJson(_) => 1002,
        }
    }
}

/// Decoded `T1` binary or legacy JSON `terminal_output` frame carrying raw untouched PTY bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecodedTerminalOutput {
    pub sub_id: String,
    pub terminal_id: String,
    pub epoch: u64,
    pub position: u64,
    /// The newest output event of the attach this frame reaches; only with `terminal_seq/1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    pub gap: bool,
    pub reset: bool,
    pub data: Vec<u8>,
}

/// Returns `true` when `bytes` begins with the 2-byte `T1` magic (`terminal_ws.binary/1`).
pub fn is_terminal_binary_frame(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0..2] == TERMINAL_BINARY_MAGIC
}

/// Encodes one `terminal_output` frame into a `T1` binary envelope.
pub fn encode_terminal_output(
    sub_id: &str,
    terminal_id: &str,
    epoch: u64,
    position: u64,
    gap: bool,
    reset: bool,
    data: &[u8],
) -> Result<Vec<u8>, TerminalBinaryCodecError> {
    if sub_id.is_empty() || terminal_id.is_empty() {
        return Err(TerminalBinaryCodecError::EmptyId);
    }
    if epoch > MAX_SAFE_U64 || position > MAX_SAFE_U64 {
        return Err(TerminalBinaryCodecError::UnsafeCursor);
    }
    let sub_len = u16::try_from(sub_id.len()).map_err(|_| TerminalBinaryCodecError::EmptyId)?;
    let term_len =
        u16::try_from(terminal_id.len()).map_err(|_| TerminalBinaryCodecError::EmptyId)?;
    let data_len = u32::try_from(data.len()).map_err(|_| TerminalBinaryCodecError::TooLarge)?;
    let total = TERMINAL_BINARY_HEADER_LEN
        .checked_add(sub_id.len())
        .and_then(|n| n.checked_add(terminal_id.len()))
        .and_then(|n| n.checked_add(data.len()))
        .ok_or(TerminalBinaryCodecError::TooLarge)?;
    if total > TERMINAL_BINARY_MAX_FRAME_BYTES {
        return Err(TerminalBinaryCodecError::TooLarge);
    }
    let flags =
        (u8::from(gap) * TERMINAL_BINARY_FLAG_GAP) | (u8::from(reset) * TERMINAL_BINARY_FLAG_RESET);
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&TERMINAL_BINARY_MAGIC);
    out.push(TERMINAL_BINARY_VERSION_OUTPUT);
    out.push(flags);
    out.extend_from_slice(&epoch.to_be_bytes());
    out.extend_from_slice(&position.to_be_bytes());
    out.extend_from_slice(&sub_len.to_be_bytes());
    out.extend_from_slice(&term_len.to_be_bytes());
    out.extend_from_slice(&data_len.to_be_bytes());
    out.extend_from_slice(sub_id.as_bytes());
    out.extend_from_slice(terminal_id.as_bytes());
    out.extend_from_slice(data);
    Ok(out)
}

/// Strictly decodes and validates one `T1` binary `terminal_output` frame.
pub fn decode_terminal_output(
    bytes: &[u8],
) -> Result<DecodedTerminalOutput, TerminalBinaryCodecError> {
    if bytes.len() > TERMINAL_BINARY_MAX_FRAME_BYTES {
        return Err(TerminalBinaryCodecError::TooLarge);
    }
    if bytes.len() < TERMINAL_BINARY_HEADER_LEN {
        return Err(TerminalBinaryCodecError::Truncated);
    }
    if bytes[0..2] != TERMINAL_BINARY_MAGIC {
        return Err(TerminalBinaryCodecError::InvalidMagic);
    }
    if bytes[2] != TERMINAL_BINARY_VERSION_OUTPUT {
        return Err(TerminalBinaryCodecError::UnsupportedVersion);
    }
    let flags = bytes[3];
    if flags & !(TERMINAL_BINARY_FLAG_GAP | TERMINAL_BINARY_FLAG_RESET | TERMINAL_BINARY_FLAG_SEQ)
        != 0
    {
        return Err(TerminalBinaryCodecError::ReservedFlags);
    }
    let (seq, sub_start) = if flags & TERMINAL_BINARY_FLAG_SEQ == 0 {
        (None, TERMINAL_BINARY_HEADER_LEN)
    } else {
        let end = TERMINAL_BINARY_HEADER_LEN + TERMINAL_BINARY_SEQ_LEN;
        let seq = bytes
            .get(TERMINAL_BINARY_HEADER_LEN..end)
            .and_then(|seq| seq.try_into().ok())
            .map(u64::from_be_bytes)
            .ok_or(TerminalBinaryCodecError::Truncated)?;
        (Some(seq), end)
    };
    let epoch = u64::from_be_bytes(
        bytes[4..12]
            .try_into()
            .map_err(|_| TerminalBinaryCodecError::Truncated)?,
    );
    let position = u64::from_be_bytes(
        bytes[12..20]
            .try_into()
            .map_err(|_| TerminalBinaryCodecError::Truncated)?,
    );
    if epoch > MAX_SAFE_U64 || position > MAX_SAFE_U64 || seq.is_some_and(|seq| seq > MAX_SAFE_U64)
    {
        return Err(TerminalBinaryCodecError::UnsafeCursor);
    }
    let sub_len = u16::from_be_bytes([bytes[20], bytes[21]]) as usize;
    let term_len = u16::from_be_bytes([bytes[22], bytes[23]]) as usize;
    let data_len = u32::from_be_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]) as usize;
    if sub_len == 0 || term_len == 0 {
        return Err(TerminalBinaryCodecError::EmptyId);
    }
    let expected = sub_start
        .checked_add(sub_len)
        .and_then(|n| n.checked_add(term_len))
        .and_then(|n| n.checked_add(data_len))
        .ok_or(TerminalBinaryCodecError::LengthMismatch)?;
    if expected != bytes.len() {
        return Err(TerminalBinaryCodecError::LengthMismatch);
    }
    let term_start = sub_start + sub_len;
    let data_start = term_start + term_len;
    let sub_id = std::str::from_utf8(&bytes[sub_start..term_start])
        .map_err(|_| TerminalBinaryCodecError::InvalidUtf8Id)?
        .to_owned();
    let terminal_id = std::str::from_utf8(&bytes[term_start..data_start])
        .map_err(|_| TerminalBinaryCodecError::InvalidUtf8Id)?
        .to_owned();
    Ok(DecodedTerminalOutput {
        sub_id,
        terminal_id,
        epoch,
        position,
        seq,
        gap: flags & TERMINAL_BINARY_FLAG_GAP != 0,
        reset: flags & TERMINAL_BINARY_FLAG_RESET != 0,
        data: bytes[data_start..].to_vec(),
    })
}

/// Decodes a legacy JSON `HostFrame::TerminalOutput` frame into [`DecodedTerminalOutput`] for
/// clean fallback when the host does not grant `terminal_ws.binary/1`.
pub fn decode_legacy_terminal_output_json(
    json: &str,
) -> Result<DecodedTerminalOutput, TerminalBinaryCodecError> {
    let val: Value = serde_json::from_str(json)
        .map_err(|e| TerminalBinaryCodecError::InvalidJson(e.to_string()))?;
    let obj = val
        .as_object()
        .ok_or_else(|| TerminalBinaryCodecError::InvalidJson("expected JSON object".into()))?;
    match obj.get("type").and_then(Value::as_str) {
        Some("terminal_output") => {}
        Some(other) => {
            return Err(TerminalBinaryCodecError::InvalidJson(format!(
                "expected terminal_output frame, got `{other}`"
            )));
        }
        None => {
            return Err(TerminalBinaryCodecError::InvalidJson(
                "missing `type` field".into(),
            ));
        }
    }
    let sub_id = obj
        .get("subId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(TerminalBinaryCodecError::EmptyId)?
        .to_owned();
    let terminal_id = obj
        .get("terminalId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(TerminalBinaryCodecError::EmptyId)?
        .to_owned();
    let cursor = obj
        .get("cursor")
        .and_then(Value::as_object)
        .ok_or_else(|| TerminalBinaryCodecError::InvalidJson("missing `cursor` object".into()))?;
    let epoch = cursor
        .get("epoch")
        .and_then(Value::as_u64)
        .ok_or_else(|| TerminalBinaryCodecError::InvalidJson("missing `cursor.epoch`".into()))?;
    let position = cursor
        .get("position")
        .and_then(Value::as_u64)
        .ok_or_else(|| TerminalBinaryCodecError::InvalidJson("missing `cursor.position`".into()))?;
    if epoch > MAX_SAFE_U64 || position > MAX_SAFE_U64 {
        return Err(TerminalBinaryCodecError::UnsafeCursor);
    }
    let data = obj
        .get("data")
        .and_then(Value::as_str)
        .ok_or_else(|| TerminalBinaryCodecError::InvalidJson("missing `data` string".into()))?
        .as_bytes()
        .to_vec();
    let seq = obj
        .get("seq")
        .and_then(Value::as_u64)
        .filter(|seq| *seq <= MAX_SAFE_U64);
    let gap = obj.get("gap").and_then(Value::as_bool).unwrap_or(false);
    let reset = obj.get("reset").and_then(Value::as_bool).unwrap_or(false);
    Ok(DecodedTerminalOutput {
        sub_id,
        terminal_id,
        epoch,
        position,
        seq,
        gap,
        reset,
        data,
    })
}

/// Encodes one client-to-host `ClientFrame::TerminalInput` JSON text frame.
/// Note: `T1` (`terminal_ws.binary/1`) is strictly host-to-client only (`goat2-host-ws` closes
/// any client-sent `T1` binary frame with `1002`), so PTY input always travels as `terminal_input`.
pub fn encode_terminal_input_json(
    terminal_id: &str,
    data: &str,
    thread_id: Option<&str>,
    machine: Option<&WireMachineRef>,
) -> Result<String, TerminalBinaryCodecError> {
    if terminal_id.trim().is_empty() {
        return Err(TerminalBinaryCodecError::EmptyId);
    }
    let mut obj = Map::new();
    obj.insert("type".into(), Value::String("terminal_input".into()));
    obj.insert("terminalId".into(), Value::String(terminal_id.to_owned()));
    obj.insert("data".into(), Value::String(data.to_owned()));
    if let Some(tid) = thread_id {
        let trimmed = tid.trim();
        if trimmed.is_empty() {
            return Err(TerminalBinaryCodecError::InvalidJson(
                "threadId must not be empty when provided".into(),
            ));
        }
        obj.insert("threadId".into(), Value::String(trimmed.to_owned()));
    }
    if let Some(m) = machine {
        let node_id = m.node_id.trim();
        let name = m.name.trim();
        if node_id.is_empty() || name.is_empty() {
            return Err(TerminalBinaryCodecError::InvalidJson(
                "machine.nodeId and machine.name must not be empty when provided".into(),
            ));
        }
        obj.insert("machine".into(), json!({ "nodeId": node_id, "name": name }));
    }
    let encoded = serde_json::to_string(&Value::Object(obj))
        .map_err(|e| TerminalBinaryCodecError::InvalidJson(e.to_string()))?;
    if encoded.len() > TERMINAL_BINARY_MAX_FRAME_BYTES {
        return Err(TerminalBinaryCodecError::TooLarge);
    }
    Ok(encoded)
}

/// Streaming UTF-8 decoder holding incomplete trailing multi-byte UTF-8 sequences (Korean/emoji)
/// across arbitrary PTY chunk boundaries. Mirrors `packages/goat2-client/src/terminalBinaryFrame.ts`.
#[derive(Debug, Default, Clone)]
pub struct StreamingUtf8Decoder {
    pending: Vec<u8>,
}

impl StreamingUtf8Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Decodes one raw byte chunk, holding any valid incomplete trailing UTF-8 prefix until the
    /// next chunk and replacing invalid byte sequences with U+FFFD.
    pub fn decode(&mut self, bytes: &[u8]) -> String {
        if bytes.is_empty() {
            return String::new();
        }
        let combined: Vec<u8>;
        let mut slice: &[u8] = if self.pending.is_empty() {
            bytes
        } else {
            combined = [self.pending.as_slice(), bytes].concat();
            self.pending.clear();
            &combined
        };
        let mut out = String::with_capacity(slice.len());
        loop {
            match std::str::from_utf8(slice) {
                Ok(valid) => {
                    out.push_str(valid);
                    break;
                }
                Err(err) => {
                    let valid_up_to = err.valid_up_to();
                    if valid_up_to > 0
                        && let Ok(prefix) = std::str::from_utf8(&slice[..valid_up_to])
                    {
                        out.push_str(prefix);
                    }
                    match err.error_len() {
                        Some(bad_len) => {
                            out.push('\u{FFFD}');
                            slice = &slice[valid_up_to + bad_len..];
                        }
                        None => {
                            self.pending.extend_from_slice(&slice[valid_up_to..]);
                            break;
                        }
                    }
                }
            }
        }
        out
    }

    /// Drops any buffered incomplete trailing UTF-8 bytes (on attach `reset` or `gap`).
    pub fn reset(&mut self) {
        self.pending.clear();
    }
}
