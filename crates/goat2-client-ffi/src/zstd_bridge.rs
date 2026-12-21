//! Per-frame Zstandard compression (`client_ws.zstd/1`) for the mobile transport bridge.
//!
//! Wire format matches `crates/goat2-host-ws/src/ws/client_compression.rs`:
//! - 8-byte `Z1` header (`[0x5A, 0x31]`, tag `0x00` identity / `0x01` raw zstd / `0x02` pinned dict,
//!   reserved flags `0x00`, `u32` big-endian declared decoded byte length).
//! - Independent per-frame compression (no cross-frame context takeover).
//! - Fail-closed secret-frame bypass (only allowlisted non-secret frame types without secret markers
//!   may compress; everything else transmits as uncompressed UTF-8 JSON or `TAG_IDENTITY`).
//! - Zip-bomb guard: `declared_decoded_len <= HOST_FRAME_MAX_BYTES` (8 MiB), `window_log_max(23)`,
//!   and bounded read of `declared_decoded_len + 1` bytes with exact length and UTF-8 checks.

use std::cell::RefCell;
use std::sync::LazyLock;

use goat2_contracts::{
    CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT, CLIENT_WS_ZSTD_DICT_CAP, CLIENT_WS_ZSTD_DICT_PREFIX,
    CLIENT_WS_ZSTD_DICT_SHA256_16, limits, parse_dict_hash_token,
};
use serde::Deserialize;

/// A refusal, with the WebSocket close code that ends the session.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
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

/// 2-byte frame magic distinguishing `client_ws.zstd/1` (`Z1`) from SchemaBinary (`GSB1`) and JSON (`{`).
pub const Z1_MAGIC: [u8; 2] = *b"Z1";
/// Fixed `Z1` binary header length in bytes.
pub const Z1_HEADER_LEN: usize = 8;
/// Identity tag: payload is uncompressed UTF-8 JSON of exact `declared_decoded_len` bytes.
pub const Z1_TAG_IDENTITY: u8 = 0x00;
/// Independent per-frame zstd without a dictionary.
pub const Z1_TAG_ZSTD_RAW: u8 = 0x01;
/// Independent per-frame zstd using the pinned 32 KiB dictionary ([CLIENT_WS_ZSTD_DICT]).
pub const Z1_TAG_ZSTD_DICT: u8 = 0x02;
/// Reserved header flags byte (must be zero in v1).
pub const Z1_RESERVED_FLAGS: u8 = 0x00;
/// Compression level matching the host's `client_ws.zstd/1` encoder.
pub const Z1_LEVEL: i32 = 3;
/// Minimum payload bytes before raw (dictless) zstd is attempted.
pub const Z1_MIN_COMPRESS_BYTES_RAW: usize = 512;
/// Minimum payload bytes before dictionary-backed zstd is attempted.
pub const Z1_MIN_COMPRESS_BYTES_DICT: usize = 64;
/// Maximum zstd window log during both encoding and decoding (2^23 = 8 MiB).
pub const Z1_WINDOW_LOG_MAX: u32 = 23;

/// Negotiated `client_ws.zstd/1` mode for one mobile WebSocket connection.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ClientWsZstdMode {
    /// Not negotiated, unsupported by host, or dictionary hash mismatched: uncompressed JSON only.
    #[default]
    Off,
    /// `client_ws.zstd/1` granted without dictionary.
    Raw,
    /// `client_ws.zstd/1` + matching `dict:09b78446ef28d6cc` granted.
    Dict,
}

impl ClientWsZstdMode {
    pub const fn is_enabled(self) -> bool {
        !matches!(self, Self::Off)
    }

    pub const fn min_compress_bytes(self) -> usize {
        match self {
            Self::Off => usize::MAX,
            Self::Raw => Z1_MIN_COMPRESS_BYTES_RAW,
            Self::Dict => Z1_MIN_COMPRESS_BYTES_DICT,
        }
    }
}

/// Parsed `client_ws.zstd/1` tokens from a client offer.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct OfferedZstd {
    enabled: bool,
    dict_token: Option<String>,
}

impl OfferedZstd {
    pub fn from_tokens<'a>(tokens: impl IntoIterator<Item = &'a str>) -> Result<Self, BridgeError> {
        let mut out = Self::default();
        for token in tokens {
            if token == CLIENT_WS_ZSTD_CAP {
                out.enabled = true;
            } else if token.starts_with(CLIENT_WS_ZSTD_DICT_PREFIX) {
                let hash = parse_dict_hash_token(token).ok_or_else(|| {
                    refused(1002, format!("malformed zstd dictionary token: {token}"))
                })?;
                if hash != CLIENT_WS_ZSTD_DICT_SHA256_16 {
                    return Err(refused(
                        1002,
                        format!("unsupported zstd dictionary hash: {hash}"),
                    ));
                }
                out.dict_token = Some(token.to_owned());
            }
        }
        if out.dict_token.is_some() && !out.enabled {
            return Err(refused(
                1002,
                "zstd dictionary token needs client_ws.zstd/1",
            ));
        }
        Ok(out)
    }

    /// Validates the host's `client_ws.zstd/1` grant against what this client offered.
    ///
    /// - Granting `client_ws.zstd/1` or `dict:...` without offering them is refused with 1002.
    /// - Granting an unrecognized/mismatched `dict:` hash fails closed to `ClientWsZstdMode::Off`.
    /// - An empty grant (host lacks zstd) gracefully falls back to `ClientWsZstdMode::Off`.
    pub fn accept_grant<'a>(
        &self,
        granted: impl IntoIterator<Item = &'a str>,
    ) -> Result<ClientWsZstdMode, BridgeError> {
        let mut granted_zstd = false;
        let mut granted_dict: Option<&str> = None;
        let mut dict_count = 0usize;
        for token in granted {
            if token == CLIENT_WS_ZSTD_CAP {
                granted_zstd = true;
            } else if token.starts_with(CLIENT_WS_ZSTD_DICT_PREFIX) {
                dict_count += 1;
                granted_dict = Some(token);
            }
        }
        if granted_zstd && !self.enabled {
            return Err(refused(
                1002,
                format!("grant names {CLIENT_WS_ZSTD_CAP}, which was not offered"),
            ));
        }
        if let Some(dict) = granted_dict {
            if !granted_zstd {
                return Err(refused(
                    1002,
                    "grant names a zstd dictionary without client_ws.zstd/1",
                ));
            }
            if self.dict_token.is_none() {
                return Err(refused(
                    1002,
                    format!("grant names {dict}, which was not offered"),
                ));
            }
            if dict_count != 1 || dict != CLIENT_WS_ZSTD_DICT_CAP {
                // Unrecognized or mismatched dictionary hash: fail closed to uncompressed JSON.
                return Ok(ClientWsZstdMode::Off);
            }
            return Ok(ClientWsZstdMode::Dict);
        }
        if granted_zstd {
            Ok(ClientWsZstdMode::Raw)
        } else {
            Ok(ClientWsZstdMode::Off)
        }
    }
}

/// Returns `true` when `bytes` begins with the 2-byte `Z1` magic.
pub fn looks_like_z1(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0..2] == Z1_MAGIC
}

/// Sorted allowlist of non-secret bulk host frame `"type"` tags permitted to compress.
/// Matches `crates/goat2-host-ws/src/ws/client_compression.rs`.
const COMPRESSIBLE_FRAME_TYPES: &[&str] = &[
    "agent_cursor",
    "artifact_updated",
    "attention",
    "bot_changed",
    "bot_work_changed",
    "browser_tab_owner",
    "card_changed",
    "cards_caught_up",
    "cards_changed",
    "fleet",
    "fleet_delta",
    "fleet_summary",
    "fleet_usage",
    "fleet_usage_delta",
    "git_action_progress",
    "host_status",
    "inbox",
    "item_started",
    "memory_status",
    "page",
    "phones",
    "proactive_changed",
    "project_clones",
    "projects",
    "providers",
    "pull_request_changed",
    "pull_request_refreshes",
    "settings",
    "storage_cleanup_report",
    "storage_cleanup_run",
    "text_append",
    "thread_caught_up",
    "thread_event",
    "thread_event_batch",
    "thread_reset",
    "thread_usage",
    "usage",
    "vcs_branch_changed",
    "vcs_commits",
    "vcs_diff",
    "vcs_diff_file_contents",
    "vcs_patch",
    "vcs_status_changed",
    "workspace_changed",
    "workspace_watching",
];

/// Defense-in-depth markers that force uncompressed transmission even on allowlisted frame types.
const SECRET_MARKERS: &[&str] = &[
    "\"secret_reveal\"",
    "\"fill_secret\"",
    "\"fill_login\"",
    "\"fill_card\"",
    "\"tab_fill_secret\"",
    "\"app_fill_secret\"",
    "\"phone_fill_secret\"",
    "\"one_time_code\"",
    "\"authenticatorSetupKey\"",
    "\"revealedSecret\"",
    "\"secretValue\"",
    "\"vaultFill\"",
    "\"otp\":",
    "\"cvc\":",
    "\"password\":",
    "\"accessToken\":",
    "\"refreshToken\":",
    "\"apiKey\":",
    "\"clientSecret\":",
    "\"userCode\":",
    "\"authorizationUrl\":",
    "goat2pen1_",
    "goat2devpen1_",
];

#[derive(Deserialize)]
struct FrameTypeOnly<'a> {
    #[serde(rename = "type", borrow)]
    kind: &'a str,
}

fn extract_frame_type(text: &str) -> Option<&str> {
    if let Some(rest) = text.strip_prefix("{\"type\":\"")
        && let Some(end) = rest.find('"')
        && !rest[..end].contains('\\')
    {
        return Some(&rest[..end]);
    }
    serde_json::from_str::<FrameTypeOnly<'_>>(text)
        .ok()
        .map(|f| f.kind)
}

/// Fail-closed policy: returns `true` only when `text` is an allowlisted non-secret bulk frame
/// containing no secret markers.
pub fn is_compressible_frame(text: &str) -> bool {
    let Some(kind) = extract_frame_type(text) else {
        return false;
    };
    if COMPRESSIBLE_FRAME_TYPES.binary_search(&kind).is_err() {
        return false;
    }
    !SECRET_MARKERS.iter().any(|marker| text.contains(marker))
}

static DICT_ENCODER: LazyLock<zstd::dict::EncoderDictionary<'static>> =
    LazyLock::new(|| zstd::dict::EncoderDictionary::copy(CLIENT_WS_ZSTD_DICT, Z1_LEVEL));

static DICT_DECODER: LazyLock<zstd::dict::DecoderDictionary<'static>> =
    LazyLock::new(|| zstd::dict::DecoderDictionary::copy(CLIENT_WS_ZSTD_DICT));

thread_local! {
    static RAW_COMPRESSOR: RefCell<Option<zstd::bulk::Compressor<'static>>> = const { RefCell::new(None) };
    static DICT_COMPRESSOR: RefCell<Option<zstd::bulk::Compressor<'static>>> = const { RefCell::new(None) };
    static RAW_DECOMPRESSOR: RefCell<Option<zstd::bulk::Decompressor<'static>>> = const { RefCell::new(None) };
    static DICT_DECOMPRESSOR: RefCell<Option<zstd::bulk::Decompressor<'static>>> = const { RefCell::new(None) };
}

fn configure_compressor(compressor: &mut zstd::bulk::Compressor<'_>) -> std::io::Result<()> {
    compressor.include_dictid(false)?;
    compressor.include_checksum(false)?;
    compressor.include_contentsize(true)?;
    compressor.window_log(Z1_WINDOW_LOG_MAX)?;
    Ok(())
}

fn configure_decompressor(
    decompressor: &mut zstd::bulk::Decompressor<'_>,
) -> std::io::Result<()> {
    decompressor.window_log_max(Z1_WINDOW_LOG_MAX)?;
    Ok(())
}

fn compress_raw(raw: &[u8]) -> Option<Vec<u8>> {
    RAW_COMPRESSOR.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            let mut c = zstd::bulk::Compressor::new(Z1_LEVEL).ok()?;
            configure_compressor(&mut c).ok()?;
            *slot = Some(c);
        }
        slot.as_mut()?.compress(raw).ok()
    })
}

fn compress_dict(raw: &[u8]) -> Option<Vec<u8>> {
    DICT_COMPRESSOR.with(|cell| {
        let mut slot = cell.borrow_mut();
        if slot.is_none() {
            let mut c = zstd::bulk::Compressor::with_prepared_dictionary(&DICT_ENCODER).ok()?;
            configure_compressor(&mut c).ok()?;
            *slot = Some(c);
        }
        slot.as_mut()?.compress(raw).ok()
    })
}

fn write_envelope(tag: u8, decoded_len: usize, payload: &[u8]) -> Option<Vec<u8>> {
    let decoded_u32 = u32::try_from(decoded_len).ok()?;
    let mut out = Vec::with_capacity(Z1_HEADER_LEN + payload.len());
    out.extend_from_slice(&Z1_MAGIC);
    out.push(tag);
    out.push(Z1_RESERVED_FLAGS);
    out.extend_from_slice(&decoded_u32.to_be_bytes());
    out.extend_from_slice(payload);
    Some(out)
}

/// Encodes one JSON text frame into a `Z1` binary frame when `mode` is enabled, the frame passes
/// the fail-closed allowlist/secret guard, meets the size threshold, and shrinks on the wire.
/// Returns `Ok(None)` when the caller should transmit plain UTF-8 JSON text instead.
pub fn encode_z1_outbound(
    text: &str,
    mode: ClientWsZstdMode,
) -> Result<Option<Vec<u8>>, BridgeError> {
    if mode == ClientWsZstdMode::Off {
        return Ok(None);
    }
    if text.len() > limits::HOST_FRAME_MAX_BYTES {
        return Err(refused(1009, "client_ws.zstd frame exceeds the 8 MiB cap"));
    }
    if text.len() < mode.min_compress_bytes() || !is_compressible_frame(text) {
        return Ok(None);
    }
    let raw = text.as_bytes();
    let (tag, packed) = match mode {
        ClientWsZstdMode::Off => return Ok(None),
        ClientWsZstdMode::Raw => match compress_raw(raw) {
            Some(p) => (Z1_TAG_ZSTD_RAW, p),
            None => return Ok(None),
        },
        ClientWsZstdMode::Dict => match compress_dict(raw) {
            Some(p) => (Z1_TAG_ZSTD_DICT, p),
            None => return Ok(None),
        },
    };
    if Z1_HEADER_LEN + packed.len() >= raw.len() {
        return Ok(None);
    }
    Ok(write_envelope(tag, raw.len(), &packed))
}

/// Always emits a `Z1` binary envelope, using `Z1_TAG_IDENTITY` (`0x00`) for secret-bearing,
/// non-allowlisted, short, or incompressible frames. Refused with 1003 when `mode` is `Off`.
pub fn encode_z1_envelope(text: &str, mode: ClientWsZstdMode) -> Result<Vec<u8>, BridgeError> {
    if mode == ClientWsZstdMode::Off {
        return Err(refused(1003, "client_ws.zstd/1 was not negotiated"));
    }
    if let Some(compressed) = encode_z1_outbound(text, mode)? {
        return Ok(compressed);
    }
    write_envelope(Z1_TAG_IDENTITY, text.len(), text.as_bytes())
        .ok_or_else(|| refused(1009, "client_ws.zstd frame exceeds the 8 MiB cap"))
}

/// Standard Zstandard frame magic (`0xFD2FB528`, little-endian).
const ZSTD_FRAME_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];
/// Minimum RFC 8878 `Window_Descriptor` exponent offset (`ZSTD_WINDOWLOG_ABSOLUTEMIN`).
const ZSTD_WINDOW_LOG_MIN: u32 = 10;

/// Enforce RFC 8878 frame header limits (`window_size <= 2^Z1_WINDOW_LOG_MAX` and pledged content
/// size `<= declared`) BEFORE allocating `Vec::with_capacity(declared)` or invoking
/// `ZSTD_decompressDCtx` (libzstd's bulk API skips `ZSTD_d_windowLogMax` because it decompresses
/// directly into the caller's bounded output buffer).
fn validate_zstd_frame_header(payload: &[u8], declared: usize) -> Result<(), BridgeError> {
    if payload.len() < 5 || payload[0..4] != ZSTD_FRAME_MAGIC {
        return Err(refused(1007, "bad client_ws.zstd payload"));
    }
    let fhd = payload[4];
    if (fhd & 0x08) != 0 {
        return Err(refused(1007, "bad client_ws.zstd payload"));
    }
    let single_segment = (fhd & 0x20) != 0;
    let dict_id_len: usize = match fhd & 0x03 {
        0 => 0,
        1 => 1,
        2 => 2,
        _ => 4,
    };
    let fcs_id = fhd >> 6;
    let mut pos = 5usize;
    let max_window_bytes = 1u64 << Z1_WINDOW_LOG_MAX;

    if !single_segment {
        let Some(&wl_byte) = payload.get(pos) else {
            return Err(refused(1007, "bad client_ws.zstd payload"));
        };
        pos += 1;
        let window_log = u32::from(wl_byte >> 3) + ZSTD_WINDOW_LOG_MIN;
        if window_log > Z1_WINDOW_LOG_MAX {
            return Err(refused(1007, "bad client_ws.zstd payload"));
        }
        let window_base = 1u64 << window_log;
        let window_size = window_base + (window_base >> 3) * u64::from(wl_byte & 0x07);
        if window_size > max_window_bytes {
            return Err(refused(1007, "bad client_ws.zstd payload"));
        }
    }

    pos = pos
        .checked_add(dict_id_len)
        .ok_or_else(|| refused(1007, "bad client_ws.zstd payload"))?;
    if pos > payload.len() {
        return Err(refused(1007, "bad client_ws.zstd payload"));
    }

    let pledged_fcs: Option<u64> = match fcs_id {
        0 if single_segment => Some(u64::from(
            *payload
                .get(pos)
                .ok_or_else(|| refused(1007, "bad client_ws.zstd payload"))?,
        )),
        0 => None,
        1 => {
            let b = payload
                .get(pos..pos + 2)
                .ok_or_else(|| refused(1007, "bad client_ws.zstd payload"))?;
            Some(u64::from(u16::from_le_bytes([b[0], b[1]])) + 256)
        }
        2 => {
            let b = payload
                .get(pos..pos + 4)
                .ok_or_else(|| refused(1007, "bad client_ws.zstd payload"))?;
            Some(u64::from(u32::from_le_bytes([b[0], b[1], b[2], b[3]])))
        }
        _ => {
            let b = payload
                .get(pos..pos + 8)
                .ok_or_else(|| refused(1007, "bad client_ws.zstd payload"))?;
            Some(u64::from_le_bytes([
                b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
            ]))
        }
    };
    if let Some(fcs) = pledged_fcs
        && (fcs > declared as u64 || (single_segment && fcs > max_window_bytes))
    {
        return Err(refused(
            1007,
            "client_ws.zstd payload mismatches declared size",
        ));
    }
    Ok(())
}

fn decode_zstd_bounded(
    payload: &[u8],
    declared: usize,
    use_dict: bool,
) -> Result<Vec<u8>, BridgeError> {
    validate_zstd_frame_header(payload, declared)?;
    let mut out = Vec::with_capacity(declared);
    let decoded_len = if use_dict {
        DICT_DECOMPRESSOR.with(|cell| {
            let mut slot = cell.borrow_mut();
            if slot.is_none() {
                let mut d = zstd::bulk::Decompressor::with_prepared_dictionary(&DICT_DECODER)
                    .map_err(|_| refused(1007, "bad client_ws.zstd payload"))?;
                configure_decompressor(&mut d)
                    .map_err(|_| refused(1007, "bad client_ws.zstd payload"))?;
                *slot = Some(d);
            }
            slot.as_mut()
                .ok_or_else(|| refused(1007, "bad client_ws.zstd payload"))?
                .decompress_to_buffer(payload, &mut out)
                .map_err(|_| refused(1007, "bad client_ws.zstd payload"))
        })?
    } else {
        RAW_DECOMPRESSOR.with(|cell| {
            let mut slot = cell.borrow_mut();
            if slot.is_none() {
                let mut d = zstd::bulk::Decompressor::new()
                    .map_err(|_| refused(1007, "bad client_ws.zstd payload"))?;
                configure_decompressor(&mut d)
                    .map_err(|_| refused(1007, "bad client_ws.zstd payload"))?;
                *slot = Some(d);
            }
            slot.as_mut()
                .ok_or_else(|| refused(1007, "bad client_ws.zstd payload"))?
                .decompress_to_buffer(payload, &mut out)
                .map_err(|_| refused(1007, "bad client_ws.zstd payload"))
        })?
    };
    if decoded_len != declared || out.len() != declared {
        return Err(refused(
            1007,
            "client_ws.zstd payload mismatches declared size",
        ));
    }
    Ok(out)
}

/// Decodes one `Z1` binary frame under `mode` with zip-bomb and strict UTF-8 checks.
pub fn decode_z1(bytes: &[u8], mode: ClientWsZstdMode) -> Result<String, BridgeError> {
    if bytes.len() < Z1_HEADER_LEN {
        if looks_like_z1(bytes) && mode == ClientWsZstdMode::Off {
            return Err(refused(1003, "client_ws.zstd/1 was not negotiated"));
        }
        return Err(refused(
            1002,
            "client_ws.zstd frame shorter than its 8-byte header",
        ));
    }
    if bytes[0..2] != Z1_MAGIC {
        return Err(refused(1002, "invalid client_ws.zstd frame header"));
    }
    if mode == ClientWsZstdMode::Off {
        return Err(refused(1003, "client_ws.zstd/1 was not negotiated"));
    }
    let tag = bytes[2];
    let flags = bytes[3];
    if flags != Z1_RESERVED_FLAGS {
        return Err(refused(1002, "invalid client_ws.zstd frame flags"));
    }
    match (tag, mode) {
        (Z1_TAG_ZSTD_DICT, ClientWsZstdMode::Raw) => {
            return Err(refused(
                1003,
                "client_ws.zstd dictionary mode was not negotiated",
            ));
        }
        (Z1_TAG_IDENTITY | Z1_TAG_ZSTD_RAW | Z1_TAG_ZSTD_DICT, _) => {}
        _ => return Err(refused(1002, "unknown client_ws.zstd frame tag")),
    }
    let decoded_len = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    if decoded_len > limits::HOST_FRAME_MAX_BYTES {
        return Err(refused(1009, "client_ws.zstd frame exceeds the 8 MiB cap"));
    }
    let payload = &bytes[Z1_HEADER_LEN..];
    if payload.len() > limits::HOST_FRAME_MAX_BYTES {
        return Err(refused(
            1009,
            "client_ws.zstd wire payload exceeds the 8 MiB cap",
        ));
    }
    let raw = match tag {
        Z1_TAG_IDENTITY => {
            if payload.len() != decoded_len {
                return Err(refused(1002, "client_ws.zstd identity length mismatch"));
            }
            payload.to_vec()
        }
        Z1_TAG_ZSTD_RAW => decode_zstd_bounded(payload, decoded_len, false)?,
        Z1_TAG_ZSTD_DICT => decode_zstd_bounded(payload, decoded_len, true)?,
        _ => return Err(refused(1002, "unknown client_ws.zstd frame tag")),
    };
    String::from_utf8(raw).map_err(|_| refused(1007, "client_ws.zstd payload is not valid UTF-8"))
}

/// Direct WebSocket clients send this text only after the peer advertises support.
#[uniffi::export]
pub fn client_ws_zstd_offer(req_id: String) -> String {
    serde_json::json!({
        "type": "transport_negotiate",
        "reqId": req_id,
        "offer": [CLIENT_WS_ZSTD_CAP, CLIENT_WS_ZSTD_DICT_CAP],
    })
    .to_string()
}

/// Synchronous binary ingress. The socket owns the negotiated mode and clears it on close.
/// Rust transports can call [decode_z1] directly without copying the wire frame.
#[uniffi::export]
pub fn decode_client_ws_zstd(bytes: Vec<u8>, mode: String) -> Result<String, BridgeError> {
    let mode = match mode.as_str() {
        "dict" => ClientWsZstdMode::Dict,
        "raw" => ClientWsZstdMode::Raw,
        _ => ClientWsZstdMode::Off,
    };
    decode_z1(&bytes, mode)
}

#[cfg(test)]
mod tests {
    use super::*;

    impl BridgeError {
        fn close_code(&self) -> u16 {
            match self {
                Self::Refused { close_code, .. } => *close_code,
            }
        }
    }

    #[test]
    fn native_offer_and_ingress_enforce_the_grant() {
        let offer: serde_json::Value =
            serde_json::from_str(&client_ws_zstd_offer("req".into())).unwrap();
        assert_eq!(offer["reqId"], "req");
        assert_eq!(offer["type"], "transport_negotiate");
        let tokens: Vec<String> = serde_json::from_value(offer["offer"].clone()).unwrap();
        let offered = OfferedZstd::from_tokens(tokens.iter().map(String::as_str)).unwrap();
        let json =
            serde_json::json!({"type": "page", "lines": vec!["mobile thread"; 200]}).to_string();
        for (grant, mode, tag) in [
            (&tokens[..1], "raw", Z1_TAG_ZSTD_RAW),
            (&tokens[..], "dict", Z1_TAG_ZSTD_DICT),
        ] {
            let accepted = offered
                .accept_grant(grant.iter().map(String::as_str))
                .unwrap();
            let frame = encode_z1_outbound(&json, accepted).unwrap().unwrap();
            assert_eq!(frame[2], tag);
            assert_eq!(
                decode_client_ws_zstd(frame.clone(), mode.into()).unwrap(),
                json
            );
            assert!(decode_client_ws_zstd(frame, "off".into()).is_err());
        }
        assert_eq!(offered.accept_grant([]).unwrap(), ClientWsZstdMode::Off);
        assert!(decode_client_ws_zstd(b"Z1".to_vec(), "dict".into()).is_err());
    }

    #[test]
    fn decode_z1_reusable_decompressor_enforces_modes_zip_bomb_window_log_and_recovery() {
        let json_a = serde_json::json!({
            "type": "cards_changed",
            "cards": (0..40).map(|i| serde_json::json!({"id": format!("thr-{i}"), "title": "Mobile Thread"})).collect::<Vec<_>>()
        })
        .to_string();
        let json_b = serde_json::json!({
            "type": "page",
            "lines": vec!["reusable thread-local decompressor frame"; 120]
        })
        .to_string();

        // 1. Raw, Dict, and Identity frames across repeated calls on the SAME thread.
        for _ in 0..8 {
            let raw_frame = encode_z1_outbound(&json_a, ClientWsZstdMode::Raw)
                .unwrap()
                .expect("raw compresses");
            assert_eq!(raw_frame[2], Z1_TAG_ZSTD_RAW);
            assert_eq!(decode_z1(&raw_frame, ClientWsZstdMode::Raw).unwrap(), json_a);
            assert_eq!(
                decode_z1(&raw_frame, ClientWsZstdMode::Dict).unwrap(),
                json_a
            );

            let dict_frame = encode_z1_outbound(&json_b, ClientWsZstdMode::Dict)
                .unwrap()
                .expect("dict compresses");
            assert_eq!(dict_frame[2], Z1_TAG_ZSTD_DICT);
            assert_eq!(
                decode_z1(&dict_frame, ClientWsZstdMode::Dict).unwrap(),
                json_b
            );

            let id_frame = encode_z1_envelope(r#"{"type":"ping"}"#, ClientWsZstdMode::Dict).unwrap();
            assert_eq!(id_frame[2], Z1_TAG_IDENTITY);
            assert_eq!(
                decode_z1(&id_frame, ClientWsZstdMode::Dict).unwrap(),
                r#"{"type":"ping"}"#
            );
        }
        assert!(
            RAW_DECOMPRESSOR.with(|cell| cell.borrow().is_some()),
            "thread-local RAW_DECOMPRESSOR must stay initialized for reuse"
        );
        assert!(
            DICT_DECOMPRESSOR.with(|cell| cell.borrow().is_some()),
            "thread-local DICT_DECOMPRESSOR must stay initialized for reuse"
        );

        // 2. Mode mismatch -> 1003.
        let dict_frame = encode_z1_outbound(&json_b, ClientWsZstdMode::Dict)
            .unwrap()
            .unwrap();
        assert_eq!(
            decode_z1(&dict_frame, ClientWsZstdMode::Raw)
                .unwrap_err()
                .close_code(),
            1003
        );
        assert_eq!(
            decode_z1(&dict_frame, ClientWsZstdMode::Off)
                .unwrap_err()
                .close_code(),
            1003
        );

        // 3. > 8 MiB declared decoded length -> 1009.
        let mut oversized = dict_frame.clone();
        let over_cap = (limits::HOST_FRAME_MAX_BYTES as u32) + 1;
        oversized[4..8].copy_from_slice(&over_cap.to_be_bytes());
        assert_eq!(
            decode_z1(&oversized, ClientWsZstdMode::Dict)
                .unwrap_err()
                .close_code(),
            1009
        );

        // 4. Declared size mismatch (too small AND too large) -> 1007.
        let mut too_small_declared = dict_frame.clone();
        let smaller = (json_b.len() as u32) - 5;
        too_small_declared[4..8].copy_from_slice(&smaller.to_be_bytes());
        assert_eq!(
            decode_z1(&too_small_declared, ClientWsZstdMode::Dict)
                .unwrap_err()
                .close_code(),
            1007
        );
        let mut too_large_declared = dict_frame.clone();
        let larger = (json_b.len() as u32) + 5;
        too_large_declared[4..8].copy_from_slice(&larger.to_be_bytes());
        assert_eq!(
            decode_z1(&too_large_declared, ClientWsZstdMode::Dict)
                .unwrap_err()
                .close_code(),
            1007
        );

        // 5. Malformed zstd payload -> 1007, AND subsequent valid raw/dict frames on the SAME
        //    thread still decode cleanly (thread-local decompressor recovers after errors).
        let bad_raw = write_envelope(Z1_TAG_ZSTD_RAW, 32, b"not-a-valid-zstd-frame").unwrap();
        assert_eq!(
            decode_z1(&bad_raw, ClientWsZstdMode::Raw)
                .unwrap_err()
                .close_code(),
            1007
        );
        let bad_dict = write_envelope(Z1_TAG_ZSTD_DICT, 32, b"corrupt-dict-payload").unwrap();
        assert_eq!(
            decode_z1(&bad_dict, ClientWsZstdMode::Dict)
                .unwrap_err()
                .close_code(),
            1007
        );
        let raw_after = encode_z1_outbound(&json_a, ClientWsZstdMode::Raw)
            .unwrap()
            .unwrap();
        assert_eq!(
            decode_z1(&raw_after, ClientWsZstdMode::Raw).unwrap(),
            json_a
        );
        assert_eq!(
            decode_z1(&dict_frame, ClientWsZstdMode::Dict).unwrap(),
            json_b
        );

        // 6. Window log > 23 (16 MiB window) MUST be rejected with 1007 even for valid zstd bytes.
        let payload_src = format!(
            "{{\"type\":\"page\",\"data\":\"{}\"}}",
            "a".repeat(256 * 1024)
        );
        let mut stream_enc = zstd::stream::write::Encoder::new(Vec::new(), 1).expect("enc");
        stream_enc.long_distance_matching(true).expect("ldm");
        stream_enc
            .window_log(Z1_WINDOW_LOG_MAX + 1)
            .expect("stream wlog 24");
        std::io::Write::write_all(&mut stream_enc, payload_src.as_bytes()).expect("write");
        let stream_packed = stream_enc.finish().expect("finish");
        let stream_frame =
            write_envelope(Z1_TAG_ZSTD_RAW, payload_src.len(), &stream_packed).unwrap();
        assert_eq!(
            decode_z1(&stream_frame, ClientWsZstdMode::Raw)
                .unwrap_err()
                .close_code(),
            1007,
            "frame requiring window_log > 23 must be rejected with 1007"
        );

        // 7. Invalid header / flags / unknown tag -> 1002; invalid UTF-8 -> 1007.
        let mut bad_flags = dict_frame.clone();
        bad_flags[3] = 0x01;
        assert_eq!(
            decode_z1(&bad_flags, ClientWsZstdMode::Dict)
                .unwrap_err()
                .close_code(),
            1002
        );
        let mut bad_tag = dict_frame.clone();
        bad_tag[2] = 0x7f;
        assert_eq!(
            decode_z1(&bad_tag, ClientWsZstdMode::Dict)
                .unwrap_err()
                .close_code(),
            1002
        );
        let invalid_utf8 = vec![0xffu8; 600];
        let invalid_utf8_packed = compress_raw(&invalid_utf8).expect("compress non-utf8");
        let invalid_utf8_frame =
            write_envelope(Z1_TAG_ZSTD_RAW, invalid_utf8.len(), &invalid_utf8_packed).unwrap();
        assert_eq!(
            decode_z1(&invalid_utf8_frame, ClientWsZstdMode::Raw)
                .unwrap_err()
                .close_code(),
            1007
        );
    }
}
