//! Perf-R6d: the peer thread stream's zstd frames through the crate's public API: what a viewer
//! opts in with, what the owner sends for a large frame, and the zip-bomb and junk refusals a
//! viewer applies before it trusts a binary frame. The owner and viewer wiring is covered by the
//! peer router tests (`ws::peer_tests`) and the two-host remote thread view
//! (`goat2-host/tests/remote_thread_view.rs`).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use goat2_contracts::limits::HOST_FRAME_MAX_BYTES;
use goat2_host_ws::ws::peer::compression::{
    self, CODEC, DecodeError, MIN_COMPRESS_BYTES, OPT_IN_TYPE, PEER_WS_ZSTD,
};
use serde_json::{Value, json};

fn page(lines: usize) -> String {
    let lines: Vec<Value> = (0..lines)
        .map(|seq| json!({"seq": seq, "at": "2026-12-12T00:00:00Z", "event": {"type": "thread.changed"}}))
        .collect();
    json!({"type": "page", "reqId": "p", "threadId": "t", "lines": lines, "hasMore": true})
        .to_string()
}

#[test]
fn the_capability_and_opt_in_are_versioned_and_exact() {
    assert_eq!(PEER_WS_ZSTD, "peer_ws.zstd/1");
    let opt_in: Value = serde_json::from_str(&compression::opt_in_message()).unwrap();
    assert_eq!(opt_in, json!({"type": OPT_IN_TYPE, "codec": CODEC}));
    assert!(compression::is_opt_in(&compression::opt_in_message()));
    // Anything else is not the opt-in (an owner that does not read it answers bad_frame instead).
    assert!(!compression::is_opt_in(
        r#"{"type":"peer_compression","codec":"brotli"}"#
    ));
    assert!(!compression::is_opt_in("peer_compression"));
}

#[test]
fn a_large_frame_goes_compressed_and_decodes_to_the_same_text() {
    let text = page(200);
    assert!(text.len() > MIN_COMPRESS_BYTES);
    let packed = compression::encode(&text).expect("a large frame is compressed");
    assert!(
        packed.len() * 5 < text.len(),
        "{} -> {} bytes",
        text.len(),
        packed.len()
    );
    assert_eq!(compression::decode(&packed).unwrap(), text);
}

#[test]
fn a_small_frame_stays_text() {
    let text = page(1);
    assert!(text.len() < MIN_COMPRESS_BYTES);
    assert!(compression::encode(&text).is_none());
}

#[test]
fn a_frame_that_decodes_past_the_host_frame_cap_is_refused() {
    // 64 MiB of zeros packs into a few KiB: a viewer stops reading one byte past the cap.
    let bomb = zstd::bulk::compress(&vec![b'0'; 64 * 1024 * 1024], 19).unwrap();
    assert!(bomb.len() < 64 * 1024);
    assert_eq!(compression::decode(&bomb), Err(DecodeError::TooLarge));
    // Exactly at the cap is a frame a host may send.
    let at_cap = zstd::bulk::compress(&vec![b'0'; HOST_FRAME_MAX_BYTES], 3).unwrap();
    assert_eq!(
        compression::decode(&at_cap).unwrap().len(),
        HOST_FRAME_MAX_BYTES
    );
}

#[test]
fn junk_and_non_text_binary_frames_are_refused() {
    assert_eq!(
        compression::decode(&[1, 2, 3, 4]),
        Err(DecodeError::Invalid)
    );
    let truncated = compression::encode(&page(200)).unwrap();
    assert_eq!(
        compression::decode(&truncated[..truncated.len() / 2]),
        Err(DecodeError::Invalid)
    );
    let not_utf8 = zstd::bulk::compress(&[0xc3, 0x28, 0xa0, 0xa1], 3).unwrap();
    assert_eq!(compression::decode(&not_utf8), Err(DecodeError::NotText));
}
