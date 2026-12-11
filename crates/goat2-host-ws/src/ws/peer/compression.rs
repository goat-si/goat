//! Perf-R6d: zstd frame compression on remote Pen peer thread streams (`/mesh/thread`).
//!
//! Capability-gated in both directions, so an older peer on either side keeps plain text frames:
//! the owner advertises [PEER_WS_ZSTD] in its `mesh_hello`, and only a viewer that sees it sends
//! the peer-only opt-in [opt_in_message] before its subscription. From then on the owner sends a
//! frame of at least [MIN_COMPRESS_BYTES] as one binary WebSocket message holding the zstd
//! frame of its JSON text, when that is smaller; everything else stays text. A viewer that never
//! opted in never receives a binary frame.
//!
//! Decoding is bounded against zip bombs: the zstd window is limited to 8 MiB
//! (`goat2_mobile_transport::frame::ZSTD_WINDOW_LOG_MAX`, the mobile transport's limit), and no more
//! than [goat2_contracts::limits::HOST_FRAME_MAX_BYTES] (the largest frame a host ever sends) is
//! read out of a message; anything larger, invalid zstd or invalid UTF-8 is refused.

use std::io::Read as _;

/// Capability in the owner's thread-stream `mesh_hello`: it accepts [opt_in_message].
pub const PEER_WS_ZSTD: &str = "peer_ws.zstd/1";
/// The opt-in's `type`.
pub const OPT_IN_TYPE: &str = "peer_compression";
/// The opt-in's `codec`.
pub const CODEC: &str = "zstd/1";
/// Frames shorter than this stay text: compressing them saves little and costs a round of CPU.
pub const MIN_COMPRESS_BYTES: usize = 2 * 1024;
/// zstd level for peer frames (the mobile transport's): fast, most of the size win on JSON.
const LEVEL: i32 = 3;
/// Frames from this size on are compressed and decoded on the blocking pool: an 8 MiB frame must
/// not hold an async worker (and the pings and membership checks it runs) for its whole pass.
pub const OFFLOAD_BYTES: usize = 256 * 1024;

/// What a viewer sends (as text, before its subscription) to have this stream's frames compressed.
pub fn opt_in_message() -> String {
    serde_json::json!({ "type": OPT_IN_TYPE, "codec": CODEC }).to_string()
}

/// Whether `text` is exactly the opt-in for the codec this host speaks.
pub fn is_opt_in(text: &str) -> bool {
    if !text.contains(OPT_IN_TYPE) {
        return false;
    }
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(text) else {
        return false;
    };
    map.len() == 2
        && map.get("type").and_then(|v| v.as_str()) == Some(OPT_IN_TYPE)
        && map.get("codec").and_then(|v| v.as_str()) == Some(CODEC)
}

/// The binary message for a frame's `text` on a stream that opted in, or None when it goes as
/// text (shorter than [MIN_COMPRESS_BYTES], or not smaller compressed).
pub fn encode(text: &str) -> Option<Vec<u8>> {
    if text.len() < MIN_COMPRESS_BYTES {
        return None;
    }
    zstd::bulk::compress(text.as_bytes(), LEVEL)
        .ok()
        .filter(|packed| packed.len() < text.len())
}

/// [encode] for a frame on its way out: large ones on the blocking pool ([OFFLOAD_BYTES]).
pub async fn encode_off_runtime(text: String) -> (String, Option<Vec<u8>>) {
    if text.len() < OFFLOAD_BYTES {
        let packed = encode(&text);
        return (text, packed);
    }
    // An error is the blocking pool shutting down: the stream is going with it.
    tokio::task::spawn_blocking(move || {
        let packed = encode(&text);
        (text, packed)
    })
    .await
    .unwrap_or_default()
}

/// [decode] for an incoming frame: large ones on the blocking pool ([OFFLOAD_BYTES] of
/// compressed input, or any whose output could reach it).
pub async fn decode_off_runtime(bytes: Vec<u8>) -> Result<String, DecodeError> {
    // Even a small input can decode to the cap, so the blocking pool takes all but tiny ones.
    if bytes.len() < 4 * 1024 {
        return decode(&bytes);
    }
    tokio::task::spawn_blocking(move || decode(&bytes))
        .await
        .unwrap_or(Err(DecodeError::Invalid))
}

/// Why a binary peer frame was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError {
    Invalid,
    TooLarge,
    NotText,
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Invalid => "compressed peer frame is not valid zstd",
            Self::TooLarge => "compressed peer frame decodes past the host frame cap",
            Self::NotText => "compressed peer frame is not UTF-8",
        })
    }
}

impl std::error::Error for DecodeError {}

/// The JSON text of a binary peer frame, decoded with the window and size caps in the module doc.
pub fn decode(bytes: &[u8]) -> Result<String, DecodeError> {
    decode_capped(bytes, goat2_contracts::limits::HOST_FRAME_MAX_BYTES)
}

fn decode_capped(bytes: &[u8], cap: usize) -> Result<String, DecodeError> {
    let mut decoder =
        zstd::stream::read::Decoder::with_buffer(bytes).map_err(|_| DecodeError::Invalid)?;
    decoder
        .window_log_max(goat2_mobile_transport::frame::ZSTD_WINDOW_LOG_MAX)
        .map_err(|_| DecodeError::Invalid)?;
    let mut out = Vec::with_capacity(bytes.len().saturating_mul(4).min(cap).min(1 << 20));
    // One byte past the cap tells an oversized frame from one exactly at it; nothing more is read.
    decoder
        .take(cap as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|_| DecodeError::Invalid)?;
    if out.len() > cap {
        return Err(DecodeError::TooLarge);
    }
    String::from_utf8(out).map_err(|_| DecodeError::NotText)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(bytes: usize) -> String {
        let pad = "abc ".repeat(bytes / 4);
        serde_json::json!({"type": "page", "reqId": "r", "lines": [pad]}).to_string()
    }

    #[test]
    fn a_large_frame_round_trips_smaller() {
        let text = frame(64 * 1024);
        let packed = encode(&text).expect("compressed");
        assert!(
            packed.len() * 10 < text.len(),
            "{} of {}",
            packed.len(),
            text.len()
        );
        assert_eq!(decode(&packed).unwrap(), text);
    }

    #[test]
    fn short_frames_stay_text() {
        assert!(encode(&frame(512)).is_none());
        assert!(encode(&"x".repeat(MIN_COMPRESS_BYTES - 1)).is_none());
        assert!(encode(&"x".repeat(MIN_COMPRESS_BYTES)).is_some());
    }

    #[test]
    fn a_zip_bomb_is_refused_at_the_cap() {
        let bomb = zstd::bulk::compress(&vec![b'a'; 32 * 1024 * 1024], 19).unwrap();
        assert!(bomb.len() < 64 * 1024);
        assert_eq!(decode(&bomb), Err(DecodeError::TooLarge));
        let at_cap = zstd::bulk::compress(&vec![b'a'; 1024], 3).unwrap();
        assert_eq!(decode_capped(&at_cap, 1024).unwrap().len(), 1024);
        assert_eq!(decode_capped(&at_cap, 1023), Err(DecodeError::TooLarge));
    }

    #[test]
    fn invalid_or_non_text_payloads_are_refused() {
        assert_eq!(decode(b"not zstd at all"), Err(DecodeError::Invalid));
        let binary = zstd::bulk::compress(&[0xff, 0xfe, 0x00, 0x80], 3).unwrap();
        assert_eq!(decode(&binary), Err(DecodeError::NotText));
    }

    #[tokio::test]
    async fn large_frames_round_trip_through_the_blocking_pool() {
        let text = frame(2 * OFFLOAD_BYTES);
        let (back, packed) = encode_off_runtime(text.clone()).await;
        assert_eq!(back, text);
        let packed = packed.expect("compressed");
        assert_eq!(decode_off_runtime(packed).await.unwrap(), text);
        let small = frame(4 * 1024);
        let (_, packed) = encode_off_runtime(small.clone()).await;
        assert_eq!(decode_off_runtime(packed.unwrap()).await.unwrap(), small);
    }

    #[test]
    fn only_the_exact_opt_in_is_recognized() {
        assert!(is_opt_in(&opt_in_message()));
        assert!(!is_opt_in(
            r#"{"type":"peer_compression","codec":"zstd/2"}"#
        ));
        assert!(!is_opt_in(r#"{"type":"peer_compression"}"#));
        assert!(!is_opt_in(
            r#"{"type":"peer_compression","codec":"zstd/1","x":1}"#
        ));
        assert!(!is_opt_in(
            r#"{"type":"subscribe_thread","subId":"peer_compression"}"#
        ));
    }
}
