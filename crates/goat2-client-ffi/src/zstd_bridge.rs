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
use std::io::Read as _;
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
}

fn configure_compressor(compressor: &mut zstd::bulk::Compressor<'_>) -> std::io::Result<()> {
    compressor.include_dictid(false)?;
    compressor.include_checksum(false)?;
    compressor.include_contentsize(true)?;
    compressor.window_log(Z1_WINDOW_LOG_MAX)?;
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

fn decode_zstd_bounded(
    payload: &[u8],
    declared: usize,
    use_dict: bool,
) -> Result<Vec<u8>, BridgeError> {
    let mut decoder = if use_dict {
        zstd::stream::read::Decoder::with_prepared_dictionary(payload, &DICT_DECODER)
            .map_err(|_| refused(1007, "bad client_ws.zstd payload"))?
    } else {
        zstd::stream::read::Decoder::with_buffer(payload)
            .map_err(|_| refused(1007, "bad client_ws.zstd payload"))?
    };
    decoder
        .window_log_max(Z1_WINDOW_LOG_MAX)
        .map_err(|_| refused(1007, "bad client_ws.zstd payload"))?;
    let mut out = Vec::with_capacity(declared.min(64 * 1024));
    decoder
        .take(declared as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|_| refused(1007, "bad client_ws.zstd payload"))?;
    if out.len() != declared {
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
}
