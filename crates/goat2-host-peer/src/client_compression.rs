//! Per-frame Zstandard compression for Browser/Phone <-> Host WebSocket frames (`client_ws.zstd/1`,
//! Part 14 Wave B — P14-3).
//!
//! Coexists cleanly with plain UTF-8 JSON text frames (`{`) and SchemaBinary (`GSB1`) binary
//! frames by framing compressed messages with an 8-byte `Z1` header:
//!
//! | bytes | field |
//! |---|---|
//! | 0..2 | magic `Z1` (`[0x5A, 0x31]`) |
//! | 2 | tag: `0x00` identity UTF-8, `0x01` raw zstd, `0x02` zstd with pinned 32 KiB dict |
//! | 3 | reserved flags (`0x00`) |
//! | 4..8 | `u32` big-endian declared decoded byte length |
//!
//! Security & resource invariants:
//! - **Independent per-frame compression** (no cross-frame context takeover): drop/reorder safe,
//!   bounded memory, eliminates cross-frame BREACH length oracles.
//! - **Fail-closed secret-frame bypass**: only an explicit allowlist of non-secret bulk `HostFrame`
//!   types may ever be compressed, backed by a second payload-level secret-marker check. All
//!   `command_result`, handshake, pairing, relay (`Body::Relay`), preview (`Body::PreviewFrame`),
//!   and secret-bearing frames always transmit uncompressed (`Message::Text` on the socket, or
//!   `TAG_IDENTITY` `0x00` in the binary envelope API).
//! - **Zip-bomb guard**: `declared_decoded_len` is checked against the 8 MiB cap before touching
//!   zstd; zstd decoding enforces `window_log_max(23)` (8 MiB window) and reads at most
//!   `declared_decoded_len + 1` bytes, refusing any mismatch or non-UTF-8 output.
//! - **Async offload**: frames `>= 256 KiB` compress/decompress on `tokio::task::spawn_blocking`.
//! - **Bounded encoder memory**: compression contexts come from two small process-wide pools
//!   (raw and dictionary, [POOL_IDLE_MAX] idle each) instead of one pair per thread, and each
//!   frame uses the smallest window that covers it (2^17 up to 2^23). A context used for a frame
//!   over 512 KiB is dropped after it, so the idle ones stay small.

use std::io::Read as _;
use std::sync::{LazyLock, Mutex};

use goat2_contracts::{CLIENT_WS_ZSTD_DICT, limits};
use serde::Deserialize;

/// 2-byte frame magic distinguishing `client_ws.zstd/1` from SchemaBinary (`GSB1`) and JSON (`{`).
pub const MAGIC: [u8; 2] = *b"Z1";
/// Fixed binary header length in bytes.
pub const HEADER_LEN: usize = 8;
/// Identity tag: payload is uncompressed UTF-8 JSON of exact `declared_decoded_len` bytes.
pub const TAG_IDENTITY: u8 = 0x00;
/// Independent per-frame zstd without a dictionary.
pub const TAG_ZSTD_RAW: u8 = 0x01;
/// Independent per-frame zstd using the pinned 32 KiB dictionary ([CLIENT_WS_ZSTD_DICT]).
pub const TAG_ZSTD_DICT: u8 = 0x02;
/// Reserved header flags byte (must be zero in v1).
pub const RESERVED_FLAGS: u8 = 0x00;
/// Compression level matching `peer_ws.zstd/1` and SchemaBinary (fast, strong ratio on JSON).
pub const LEVEL: i32 = 3;
/// Minimum payload bytes before raw (dictless) zstd is attempted.
pub const MIN_COMPRESS_BYTES_RAW: usize = 512;
/// Minimum payload bytes before dictionary-backed zstd is attempted.
/// Coalesced `text_append` frames are ~114 B and shrink ~3.1x with the 32 KiB dictionary;
/// the shrink-only rule guarantees zero wire inflation.
pub const MIN_COMPRESS_BYTES_DICT: usize = 64;
/// Frames from this size on run zstd compression/decompression on Tokio's blocking pool.
pub const OFFLOAD_BYTES: usize = 256 * 1024;
/// Maximum zstd window log during both encoding and decoding (2^23 = 8 MiB).
pub const ZSTD_WINDOW_LOG_MAX: u32 = 23;
/// Idle compression contexts kept per pool (raw and dictionary) for the next frames.
pub const POOL_IDLE_MAX: usize = 4;
/// Smallest window log a frame is compressed with (frames up to 128 KiB).
const WINDOW_LOG_MIN: u32 = 17;
/// A context used with a larger window than this (a frame over 512 KiB) is not kept idle.
const POOL_KEEP_WINDOW_LOG_MAX: u32 = 19;

/// Negotiated `client_ws.zstd/1` mode for one WebSocket connection.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ClientWsZstdMode {
    /// Not negotiated, disabled, or dictionary hash mismatched: plain UTF-8 JSON text only.
    #[default]
    Off,
    /// `client_ws.zstd/1` granted without dictionary.
    Raw,
    /// `client_ws.zstd/1` + matching `dict:<sha256-16>` granted.
    Dict,
}

impl ClientWsZstdMode {
    pub const fn is_enabled(self) -> bool {
        !matches!(self, Self::Off)
    }

    pub const fn min_compress_bytes(self) -> usize {
        match self {
            Self::Off => usize::MAX,
            Self::Raw => MIN_COMPRESS_BYTES_RAW,
            Self::Dict => MIN_COMPRESS_BYTES_DICT,
        }
    }
}

/// Checked 8-byte `Z1` envelope header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub tag: u8,
    pub decoded_len: usize,
}

/// Why an inbound `Z1` binary frame was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    Truncated,
    InvalidHeader,
    NotNegotiated,
    TooLarge,
    BadCompression,
    NotUtf8,
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Truncated => "client_ws.zstd frame shorter than its 8-byte header",
            Self::InvalidHeader => "invalid client_ws.zstd frame header",
            Self::NotNegotiated => "client_ws.zstd mode was not negotiated",
            Self::TooLarge => "client_ws.zstd frame exceeds the 8 MiB cap",
            Self::BadCompression => "client_ws.zstd payload is corrupt or mismatches declared size",
            Self::NotUtf8 => "client_ws.zstd payload is not valid UTF-8",
        })
    }
}

impl std::error::Error for DecodeError {}

/// Sorted allowlist of non-secret bulk `HostFrame` `"type"` tags permitted to use compression.
///
/// Everything outside this list — including ALL `command_result` frames (which carry secret vault
/// responses, machine/phone invites, device/OAuth codes, and remote-settings replies), `phone_hello`,
/// `phone_pairing`, `phone_pairing_ended`, `screen_tab_request`, `preview_frame`, `sign_in_changed`,
/// `temporary_web_session_alert`, `error`, `ping`, and any future/unknown frame type — fails closed
/// and always transmits uncompressed.
///
/// The cursors in `card_page` are base64url JSON, which [SECRET_MARKERS] cannot look into. They hold
/// ids, times, a sort, a filter and, for a filtered thread list, the title text the person typed.
/// Never put a credential in one.
const COMPRESSIBLE_FRAME_TYPES: &[&str] = &[
    "agent_cursor",
    "artifact_updated",
    "attention",
    "bot_changed",
    "bot_work_changed",
    "browser_tab_owner",
    "card_changed",
    "card_page",
    "cards_caught_up",
    "cards_changed",
    "fleet",
    "fleet_delta",
    "fleet_summary",
    "fleet_usage",
    "fleet_usage_delta",
    "git_action_progress",
    "group_rollups",
    "history_backfill",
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
    // Fast path for serde_json's canonical serialized HostFrame (`{"type":"...",...}`): avoids
    // scanning multi-megabyte payloads while falling back to serde_json for escaped or reordered JSON.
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

/// Client frames that carry a secret value, sealed or not.
pub const SECRET_CLIENT_FRAME_TYPES: &[&str] = &[
    "answer_secret_envelope",
    "answer_secret_request",
    "create_secret",
    "rotate_secret",
    "hold_composer_secret",
    "scrub_thread_secret",
    "unlock_vault",
    "create_vault_item",
    "change_vault_password",
    "save_vault_login",
    "check_vault_login",
];

/// Whether a client frame that arrived compressed must be refused: its size would tell something about the value.
pub fn refused_when_compressed(text: &str) -> bool {
    extract_frame_type(text).is_some_and(|kind| SECRET_CLIENT_FRAME_TYPES.contains(&kind))
}

/// Whether `text` carries any defense-in-depth secret/vault/OTP/invite marker.
pub fn contains_secret_marker(text: &str) -> bool {
    SECRET_MARKERS.iter().any(|marker| text.contains(marker))
}

/// Fail-closed policy: returns `true` only when `text` is an allowlisted non-secret bulk frame
/// containing no secret markers. Every secret-bearing, handshake, pairing, relay, command_result,
/// or unknown frame returns `false` and MUST transmit uncompressed.
pub fn is_compressible_outbound_frame(text: &str) -> bool {
    let Some(kind) = extract_frame_type(text) else {
        return false;
    };
    if COMPRESSIBLE_FRAME_TYPES.binary_search(&kind).is_err() {
        return false;
    }
    !contains_secret_marker(text)
}

static DICT_ENCODER: LazyLock<zstd::dict::EncoderDictionary<'static>> =
    LazyLock::new(|| zstd::dict::EncoderDictionary::copy(CLIENT_WS_ZSTD_DICT, LEVEL));

static DICT_DECODER: LazyLock<zstd::dict::DecoderDictionary<'static>> =
    LazyLock::new(|| zstd::dict::DecoderDictionary::copy(CLIENT_WS_ZSTD_DICT));

/// zstd compression contexts alive now (pooled, in use, or held by a thread).
static LIVE_COMPRESSORS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// How many zstd compression contexts this process holds now (tests and diagnostics).
#[doc(hidden)]
pub fn live_compressors() -> usize {
    LIVE_COMPRESSORS.load(std::sync::atomic::Ordering::SeqCst)
}

/// A compression context counted in [LIVE_COMPRESSORS] while it lives.
struct CountedCompressor(zstd::bulk::Compressor<'static>);

impl CountedCompressor {
    fn new(c: zstd::bulk::Compressor<'static>) -> Self {
        LIVE_COMPRESSORS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self(c)
    }
}

impl Drop for CountedCompressor {
    fn drop(&mut self) {
        LIVE_COMPRESSORS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Idle compression contexts of one kind, shared by every thread.
struct CompressorPool {
    idle: Mutex<Vec<CountedCompressor>>,
    make: fn() -> Option<CountedCompressor>,
}

impl CompressorPool {
    /// Compress `raw` with an idle context (or a new one), then keep the context for the next
    /// frame when the pool has room and its window was small.
    fn compress(&self, raw: &[u8]) -> Option<Vec<u8>> {
        let window = window_log_for(raw.len());
        let idle = self.idle.lock().unwrap_or_else(|p| p.into_inner()).pop();
        let mut c = match idle {
            Some(c) => c,
            None => (self.make)()?,
        };
        c.0.window_log(window).ok()?;
        let packed = c.0.compress(raw).ok();
        if window <= POOL_KEEP_WINDOW_LOG_MAX {
            let mut idle = self.idle.lock().unwrap_or_else(|p| p.into_inner());
            if idle.len() < POOL_IDLE_MAX {
                idle.push(c);
            }
        }
        packed
    }
}

static RAW_POOL: CompressorPool = CompressorPool {
    idle: Mutex::new(Vec::new()),
    make: new_raw_compressor,
};

static DICT_POOL: CompressorPool = CompressorPool {
    idle: Mutex::new(Vec::new()),
    make: new_dict_compressor,
};

/// The smallest window log covering `len` bytes, within [WINDOW_LOG_MIN]..=[ZSTD_WINDOW_LOG_MAX].
fn window_log_for(len: usize) -> u32 {
    let needed = usize::BITS - len.saturating_sub(1).leading_zeros();
    needed.clamp(WINDOW_LOG_MIN, ZSTD_WINDOW_LOG_MAX)
}

fn new_raw_compressor() -> Option<CountedCompressor> {
    let mut c = zstd::bulk::Compressor::new(LEVEL).ok()?;
    configure_compressor(&mut c).ok()?;
    Some(CountedCompressor::new(c))
}

fn new_dict_compressor() -> Option<CountedCompressor> {
    let mut c = zstd::bulk::Compressor::with_prepared_dictionary(&DICT_ENCODER).ok()?;
    configure_compressor(&mut c).ok()?;
    Some(CountedCompressor::new(c))
}

fn configure_compressor(compressor: &mut zstd::bulk::Compressor<'_>) -> std::io::Result<()> {
    // Omit redundant 4-byte dict ID (negotiation pins the exact dict SHA-256) and checksum;
    // keep exact content size and cap windowLog at 23 (8 MiB) so clients can validate strictly
    // (each frame then sets the smallest window that covers it).
    compressor.include_dictid(false)?;
    compressor.include_checksum(false)?;
    compressor.include_contentsize(true)?;
    compressor.window_log(ZSTD_WINDOW_LOG_MAX)?;
    Ok(())
}

fn compress_raw(raw: &[u8]) -> Option<Vec<u8>> {
    RAW_POOL.compress(raw)
}

fn compress_dict(raw: &[u8]) -> Option<Vec<u8>> {
    DICT_POOL.compress(raw)
}

fn write_envelope(tag: u8, decoded_len: usize, payload: &[u8]) -> Option<Vec<u8>> {
    let decoded_u32 = u32::try_from(decoded_len).ok()?;
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.extend_from_slice(&MAGIC);
    out.push(tag);
    out.push(RESERVED_FLAGS);
    out.extend_from_slice(&decoded_u32.to_be_bytes());
    out.extend_from_slice(payload);
    Some(out)
}

fn encode_checked_outbound(text: &str, mode: ClientWsZstdMode) -> Option<Vec<u8>> {
    let raw = text.as_bytes();
    let (tag, packed) = match mode {
        ClientWsZstdMode::Off => return None,
        ClientWsZstdMode::Raw => (TAG_ZSTD_RAW, compress_raw(raw)?),
        ClientWsZstdMode::Dict => (TAG_ZSTD_DICT, compress_dict(raw)?),
    };
    if HEADER_LEN + packed.len() >= raw.len() {
        return None;
    }
    write_envelope(tag, raw.len(), &packed)
}

/// Encodes one outbound JSON frame for WebSocket transmission with a custom minimum threshold.
/// Returns `None` when the frame must go as plain `Message::Text` (mode off, non-allowlisted /
/// secret-bearing frame, shorter than `min_bytes`, over cap, or not smaller after the 8-byte header).
pub fn encode_outbound_with_threshold(
    text: &str,
    mode: ClientWsZstdMode,
    min_bytes: usize,
) -> Option<Vec<u8>> {
    if mode == ClientWsZstdMode::Off
        || text.len() < min_bytes
        || text.len() > limits::HOST_FRAME_MAX_BYTES
        || !is_compressible_outbound_frame(text)
    {
        return None;
    }
    encode_checked_outbound(text, mode)
}

/// Encodes one outbound JSON frame using the shipped threshold for `mode`.
pub fn encode_outbound(text: &str, mode: ClientWsZstdMode) -> Option<Vec<u8>> {
    encode_outbound_with_threshold(text, mode, mode.min_compress_bytes())
}

/// Encodes one frame into a `Z1` binary envelope, always emitting `TAG_IDENTITY` (`0x00`) for
/// secret-bearing, non-allowlisted, short, or incompressible frames.
pub fn encode_binary_envelope(text: &str, mode: ClientWsZstdMode) -> Option<Vec<u8>> {
    if text.len() > limits::HOST_FRAME_MAX_BYTES {
        return None;
    }
    if let Some(compressed) = encode_outbound(text, mode) {
        return Some(compressed);
    }
    write_envelope(TAG_IDENTITY, text.len(), text.as_bytes())
}

/// [encode_outbound] for the async WebSocket writer: offloads payloads `>= OFFLOAD_BYTES`
/// (256 KiB) onto Tokio's blocking pool so large diffs/pages never stall pings or reads.
/// Returns `None` only if the blocking pool itself was aborted during shutdown (caller closes socket).
pub async fn encode_outbound_off_runtime(
    text: String,
    mode: ClientWsZstdMode,
) -> Option<(String, Option<Vec<u8>>)> {
    if mode == ClientWsZstdMode::Off
        || text.len() < mode.min_compress_bytes()
        || text.len() > limits::HOST_FRAME_MAX_BYTES
        || !is_compressible_outbound_frame(&text)
    {
        return Some((text, None));
    }
    if text.len() < OFFLOAD_BYTES {
        let packed = encode_checked_outbound(&text, mode);
        return Some((text, packed));
    }
    tokio::task::spawn_blocking(move || {
        let packed = encode_checked_outbound(&text, mode);
        (text, packed)
    })
    .await
    .ok()
}

/// Validates the 8-byte `Z1` header against negotiation mode and `max_decoded` BEFORE touching zstd.
pub fn parse_header(
    bytes: &[u8],
    mode: ClientWsZstdMode,
    max_decoded: usize,
) -> Result<(Header, &[u8]), DecodeError> {
    if bytes.len() < HEADER_LEN {
        if bytes.starts_with(&MAGIC) && mode == ClientWsZstdMode::Off {
            return Err(DecodeError::NotNegotiated);
        }
        return Err(DecodeError::Truncated);
    }
    if bytes[0..2] != MAGIC {
        return Err(DecodeError::InvalidHeader);
    }
    if mode == ClientWsZstdMode::Off {
        return Err(DecodeError::NotNegotiated);
    }
    let tag = bytes[2];
    let flags = bytes[3];
    if flags != RESERVED_FLAGS {
        return Err(DecodeError::InvalidHeader);
    }
    match (tag, mode) {
        (TAG_ZSTD_DICT, ClientWsZstdMode::Raw) => return Err(DecodeError::NotNegotiated),
        (TAG_IDENTITY | TAG_ZSTD_RAW | TAG_ZSTD_DICT, _) => {}
        _ => return Err(DecodeError::InvalidHeader),
    }
    let decoded_len = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let cap = max_decoded.min(limits::HOST_FRAME_MAX_BYTES);
    if decoded_len > cap {
        return Err(DecodeError::TooLarge);
    }
    let payload = &bytes[HEADER_LEN..];
    if tag == TAG_IDENTITY && payload.len() != decoded_len {
        return Err(DecodeError::InvalidHeader);
    }
    Ok((Header { tag, decoded_len }, payload))
}

fn decode_zstd_bounded(
    payload: &[u8],
    declared: usize,
    use_dict: bool,
) -> Result<Vec<u8>, DecodeError> {
    let mut decoder = if use_dict {
        zstd::stream::read::Decoder::with_prepared_dictionary(payload, &DICT_DECODER)
            .map_err(|_| DecodeError::BadCompression)?
    } else {
        zstd::stream::read::Decoder::with_buffer(payload)
            .map_err(|_| DecodeError::BadCompression)?
    };
    decoder
        .window_log_max(ZSTD_WINDOW_LOG_MAX)
        .map_err(|_| DecodeError::BadCompression)?;
    let mut out = Vec::with_capacity(declared.min(64 * 1024));
    // Read at most `declared + 1` bytes so a zip bomb stops immediately past the declared length.
    decoder
        .take(declared as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|_| DecodeError::BadCompression)?;
    if out.len() != declared {
        return Err(DecodeError::BadCompression);
    }
    Ok(out)
}

/// Decodes one `Z1` binary frame under the negotiated mode, 8 MiB window limit, and `max_decoded` cap.
pub fn decode_binary_envelope(
    bytes: &[u8],
    mode: ClientWsZstdMode,
    max_decoded: usize,
) -> Result<String, DecodeError> {
    let (header, payload) = parse_header(bytes, mode, max_decoded)?;
    let raw = match header.tag {
        TAG_IDENTITY => payload.to_vec(),
        TAG_ZSTD_RAW => decode_zstd_bounded(payload, header.decoded_len, false)?,
        TAG_ZSTD_DICT => decode_zstd_bounded(payload, header.decoded_len, true)?,
        _ => return Err(DecodeError::InvalidHeader),
    };
    String::from_utf8(raw).map_err(|_| DecodeError::NotUtf8)
}

/// [decode_binary_envelope] for the async WebSocket reader: validates the header synchronously,
/// then offloads large compressed payloads onto Tokio's blocking pool.
pub async fn decode_binary_envelope_off_runtime(
    bytes: Vec<u8>,
    mode: ClientWsZstdMode,
    max_decoded: usize,
) -> Result<String, DecodeError> {
    let (header, _) = parse_header(&bytes, mode, max_decoded)?;
    if header.tag == TAG_IDENTITY || (bytes.len() < 4 * 1024 && header.decoded_len < OFFLOAD_BYTES)
    {
        return decode_binary_envelope(&bytes, mode, max_decoded);
    }
    tokio::task::spawn_blocking(move || decode_binary_envelope(&bytes, mode, max_decoded))
        .await
        .unwrap_or(Err(DecodeError::BadCompression))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    use goat2_contracts::{GROUP_ROLLUP_ROWS_MAX, HostFrame};
    use serde_json::json;
    use sha2::{Digest as _, Sha256};

    fn hex_id(k: &str, n: usize) -> String {
        Sha256::digest(format!("{k}{n}"))[..16]
            .iter()
            .fold(String::with_capacity(32), |s, b| format!("{s}{b:02x}"))
    }

    fn group_rollups_frame(n_rows: usize) -> String {
        let rows: Vec<_> = (0..n_rows).map(|n| {
            let id = hex_id("row", n);
            let (key, kind, id_key, id_val) = match n % 10 {
                8 => (format!("bot:bot_{id}"), "bot", "botId", format!("bot_{id}")),
                9 => (format!("project:project_{id}"), "project", "projectId", format!("project_{id}")),
                _ => (format!("thread:thr_{id}"), "thread", "ownerThreadId", format!("thr_{id}")),
            };
            let (total, d, h, m, s, ms) = ((n * 7 % 90 + 1) as u32, n * 5 % 27 + 1, n * 7 % 24, n * 11 % 60, n * 13 % 60, n * 379 % 1000);
            json!({
                "groupKey": key, "kind": kind, id_key: id_val,
                "total": total, "running": u32::from(n % 40 == 0), "needsYou": u32::from(n % 55 == 0),
                "failedUnread": u32::from(n % 25 == 0), "unread": total / 6,
                "latestActivityAt": format!("2026-12-{d:02}T{h:02}:{m:02}:{s:02}.{ms:03}Z"),
                "latestSeq": 90_000 + n * 37,
            })
        }).collect();
        let frame: HostFrame = serde_json::from_value(json!({
            "type": "group_rollups", "subId": "cards-1", "nodeId": format!("node-{}", hex_id("node", 0)),
            "epoch": hex_id("epoch", 0), "seq": 123_456, "reset": true, "groupCount": rows.len(), "rows": rows,
            "totals": {"total": 22_000, "running": 13, "needsYou": 10, "failedUnread": 20, "unread": 3_600},
        })).unwrap();
        serde_json::to_string(&frame).unwrap()
    }

    /// Launch cursors (`goat2-host-ws` `project_pages_cross::window_cross_launch`) plus one
    /// filtered thread-list cursor carrying typed title text (`project_pages_list::list`).
    fn card_page_frame(n_pages: usize) -> String {
        let key = |n: usize| {
            let (t, id) = (1_798_000_000_000_u64 + n as u64, hex_id("last", n));
            format!(r#"[[{t},0,"thr_{id}"],null]"#)
        };
        let mut pages: Vec<_> = (0..n_pages).map(|n| {
            let parent = format!("thr_{}", hex_id("parent", n));
            let before = B64.encode(format!(r#"["launch_x","Updated",null,"{parent}",{}]"#, key(n)));
            json!({"projectId": null, "before": before, "totalCount": n % 80 + 11, "remaining": n % 80 + 11, "parentThreadId": parent})
        }).collect();
        let k0 = key(0);
        let raw = format!(r#"["list","Updated",null,true,"All","release notes",{k0}]"#);
        pages.push(json!({"projectId": null, "before": B64.encode(raw), "totalCount": 11, "remaining": 11}));
        let v = json!({"type": "card_page", "subId": "cards-1", "pages": pages});
        serde_json::to_string(&serde_json::from_value::<HostFrame>(v).unwrap()).unwrap()
    }

    #[test]
    fn allowlist_is_sorted_for_binary_search() {
        for pair in COMPRESSIBLE_FRAME_TYPES.windows(2) {
            assert!(
                pair[0] < pair[1],
                "COMPRESSIBLE_FRAME_TYPES must be strictly sorted: {} >= {}",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn group_rollups_and_card_page_compress_with_fail_closed_guards() {
        use ClientWsZstdMode as M;
        let modes = [(M::Raw, TAG_ZSTD_RAW), (M::Dict, TAG_ZSTD_DICT)];
        let big = [
            ("group_rollups", group_rollups_frame(GROUP_ROLLUP_ROWS_MAX)),
            ("card_page", card_page_frame(200)),
        ];
        for (kind, frame) in &big {
            assert_eq!(extract_frame_type(frame), Some(*kind));
            for (mode, tag) in modes {
                let packed = encode_outbound(frame, mode).expect("allowlisted frame compresses");
                eprintln!("{kind} {mode:?}: {} B -> {} B", frame.len(), packed.len());
                assert_eq!(packed[2], tag);
                assert!(packed.len() * 2 < frame.len(), "{kind} at least halves");
                let back = decode_binary_envelope(&packed, mode, limits::HOST_FRAME_MAX_BYTES);
                assert_eq!(back.as_deref(), Ok(frame.as_str()));
            }
        }
        for frame in [group_rollups_frame(20), card_page_frame(20)] {
            assert!(is_compressible_outbound_frame(&frame));
            for m in SECRET_MARKERS {
                let field = match (m.starts_with('"'), m.ends_with(':')) {
                    (true, true) => format!("{m}\"v\""),
                    (true, false) => format!("\"k\":{m}"),
                    _ => format!("\"k\":\"{m}abc\""),
                };
                let marked = format!("{},{field}}}", &frame[..frame.len() - 1]);
                serde_json::from_str::<serde_json::Value>(&marked).expect("valid JSON");
                for (mode, _) in modes {
                    assert!(encode_outbound(&marked, mode).is_none(), "{m}");
                    let env = encode_binary_envelope(&marked, mode).unwrap();
                    assert_eq!(env[2], TAG_IDENTITY, "{m}");
                }
            }
        }
        let sample = group_rollups_frame(20);
        for kind in "group_rollup group_rollups_2 card_pages Card_page ".split(' ') {
            let unknown = sample.replacen("group_rollups", kind, 1);
            assert_eq!(extract_frame_type(&unknown), Some(kind));
            for (mode, _) in modes {
                assert!(encode_outbound(&unknown, mode).is_none(), "{kind}");
            }
        }
    }

    #[test]
    fn secret_bearing_and_command_result_frames_always_bypass_compression() {
        let pad = "a".repeat(4096);
        let secret_frames = [
            json!({"type": "secret_reveal", "secretId": "s1", "value": pad}).to_string(),
            json!({"type": "command_result", "reqId": "r1", "ok": true, "value": {"machineInvite": {"token": format!("goat2pen1_{pad}")}}}).to_string(),
            json!({"type": "command_result", "reqId": "r2", "ok": true, "value": {"phoneInvite": {"qr": pad}}}).to_string(),
            json!({"type": "command_result", "reqId": "r3", "ok": true, "value": {"userCode": "ABCD-1234", "pad": pad}}).to_string(),
            json!({"type": "phone_pairing", "pairingId": "p1", "code": "123456", "name": pad}).to_string(),
            json!({"type": "screen_tab_request", "reqId": "r4", "op": "fill_secret", "kind": "one_time_code", "value": pad}).to_string(),
            json!({"type": "thread_event", "subId": "s", "threadId": "t", "line": {"seq": 1, "at": "2026-12-12T00:00:00Z", "event": {"op": "fill_secret", "otp": "654321", "pad": pad}}}).to_string(),
            json!({"type": "thread_event", "subId": "s", "threadId": "t", "line": {"seq": 2, "at": "2026-12-12T00:00:00Z", "event": {"type": "secret_reveal", "revealedSecret": pad}}}).to_string(),
            json!({"type": "thread_event", "subId": "s", "threadId": "t", "line": {"seq": 3, "at": "2026-12-12T00:00:00Z", "event": {"vaultFill": true, "pad": pad}}}).to_string(),
            json!({"type": "phone_hello", "environmentId": "m", "label": pad}).to_string(),
            json!({"type": "preview_frame", "subId": "s", "data": pad}).to_string(),
            json!({"type": "sign_in_changed", "kind": "github_app", "pad": pad}).to_string(),
        ];
        for frame in &secret_frames {
            assert!(
                !is_compressible_outbound_frame(frame),
                "must never compress sensitive frame: {}",
                &frame[..frame.len().min(120)]
            );
            assert!(
                encode_outbound(frame, ClientWsZstdMode::Dict).is_none(),
                "outbound ws must emit plain text for sensitive frame"
            );
            let env = encode_binary_envelope(frame, ClientWsZstdMode::Dict).unwrap();
            assert_eq!(
                env[2], TAG_IDENTITY,
                "binary envelope must use 0x00 identity"
            );
            assert_eq!(
                decode_binary_envelope(&env, ClientWsZstdMode::Dict, limits::HOST_FRAME_MAX_BYTES)
                    .unwrap(),
                *frame
            );
        }
    }

    #[test]
    fn bulk_frames_round_trip_in_raw_and_dict_modes() {
        let frame = json!({
            "type": "text_append",
            "subId": "s",
            "threadId": "wire",
            "itemId": "item_answer",
            "offset": 120,
            "text": "w000 w001 w002 ",
            "replace": false,
        })
        .to_string();
        assert!(is_compressible_outbound_frame(&frame));
        let dict_env = encode_outbound(&frame, ClientWsZstdMode::Dict).expect("dict shrinks");
        assert_eq!(&dict_env[0..2], &MAGIC);
        assert_eq!(dict_env[2], TAG_ZSTD_DICT);
        assert!(dict_env.len() < frame.len());
        assert_eq!(
            decode_binary_envelope(
                &dict_env,
                ClientWsZstdMode::Dict,
                limits::HOST_FRAME_MAX_BYTES
            )
            .unwrap(),
            frame
        );
        // Raw mode refuses TAG_ZSTD_DICT.
        assert_eq!(
            decode_binary_envelope(
                &dict_env,
                ClientWsZstdMode::Raw,
                limits::HOST_FRAME_MAX_BYTES
            ),
            Err(DecodeError::NotNegotiated)
        );
        // Off mode refuses any Z1 binary frame.
        assert_eq!(
            decode_binary_envelope(
                &dict_env,
                ClientWsZstdMode::Off,
                limits::HOST_FRAME_MAX_BYTES
            ),
            Err(DecodeError::NotNegotiated)
        );

        let large = json!({
            "type": "page",
            "reqId": "p1",
            "threadId": "t1",
            "lines": vec!["hello world from goat2 "; 100],
        })
        .to_string();
        let raw_env = encode_outbound(&large, ClientWsZstdMode::Raw).expect("raw shrinks");
        assert_eq!(raw_env[2], TAG_ZSTD_RAW);
        assert_eq!(
            decode_binary_envelope(
                &raw_env,
                ClientWsZstdMode::Raw,
                limits::HOST_FRAME_MAX_BYTES
            )
            .unwrap(),
            large
        );
    }

    #[test]
    fn zip_bomb_and_oversized_window_are_refused() {
        // 1. Header declares > 8 MiB: refused before touching zstd.
        let bomb = zstd::bulk::compress(&vec![b'a'; 32 * 1024 * 1024], 19).unwrap();
        assert!(bomb.len() < 64 * 1024);
        let huge = write_envelope(TAG_ZSTD_RAW, 32 * 1024 * 1024, &bomb).unwrap();
        assert_eq!(
            decode_binary_envelope(&huge, ClientWsZstdMode::Dict, limits::HOST_FRAME_MAX_BYTES),
            Err(DecodeError::TooLarge)
        );
        // 2. Header lies about decoded size (declares 4096, actual is 32 MiB): refused.
        let lying = write_envelope(TAG_ZSTD_RAW, 4096, &bomb).unwrap();
        assert_eq!(
            decode_binary_envelope(&lying, ClientWsZstdMode::Dict, limits::HOST_FRAME_MAX_BYTES),
            Err(DecodeError::BadCompression)
        );
        // 3. Invalid UTF-8 payload refused.
        let bad_utf8 = zstd::bulk::compress(&[0xff, 0xfe, 0x80, 0xc3], 3).unwrap();
        let env = write_envelope(TAG_ZSTD_RAW, 4, &bad_utf8).unwrap();
        assert_eq!(
            decode_binary_envelope(&env, ClientWsZstdMode::Dict, limits::HOST_FRAME_MAX_BYTES),
            Err(DecodeError::NotUtf8)
        );
        // 4. Non-zero reserved flags or unknown tag refused.
        let mut bad_flags = write_envelope(TAG_IDENTITY, 2, b"{}").unwrap();
        bad_flags[3] = 0x01;
        assert_eq!(
            decode_binary_envelope(
                &bad_flags,
                ClientWsZstdMode::Dict,
                limits::HOST_FRAME_MAX_BYTES
            ),
            Err(DecodeError::InvalidHeader)
        );
        let mut bad_tag = write_envelope(TAG_IDENTITY, 2, b"{}").unwrap();
        bad_tag[2] = 0x09;
        assert_eq!(
            decode_binary_envelope(
                &bad_tag,
                ClientWsZstdMode::Dict,
                limits::HOST_FRAME_MAX_BYTES
            ),
            Err(DecodeError::InvalidHeader)
        );
    }

    #[tokio::test]
    async fn large_frames_offload_to_blocking_pool_and_round_trip() {
        let large = json!({
            "type": "vcs_diff",
            "reqId": "r",
            "threadId": "t",
            "patch": "+line of rust code for offload verification\n".repeat(8000),
        })
        .to_string();
        assert!(large.len() >= OFFLOAD_BYTES);
        let (back, packed) = encode_outbound_off_runtime(large.clone(), ClientWsZstdMode::Dict)
            .await
            .expect("blocking pool available");
        assert_eq!(back, large);
        let packed = packed.expect("large diff compresses");
        assert!(packed.len() * 10 < large.len());
        let decoded = decode_binary_envelope_off_runtime(
            packed,
            ClientWsZstdMode::Dict,
            limits::HOST_FRAME_MAX_BYTES,
        )
        .await
        .unwrap();
        assert_eq!(decoded, large);
    }
}
