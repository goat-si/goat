//! Red-first tests for PR #6884 parity: `terminal_ws.binary/1` (T1) binary PTY framing,
//! streaming UTF-8 decoding across split multi-byte boundaries, legacy JSON fallback,
//! and `ClientFrame::TerminalInput` encoding.

use crate::domains::terminal::{
    DecodedTerminalOutput, StreamingUtf8Decoder, TERMINAL_BINARY_FLAG_GAP,
    TERMINAL_BINARY_FLAG_RESET, TERMINAL_BINARY_HEADER_LEN, TERMINAL_BINARY_MAGIC,
    TERMINAL_BINARY_MAX_FRAME_BYTES, TERMINAL_WS_BINARY_CAP, TerminalBinaryCodecError,
    TerminalCursor, TerminalDimensions, TerminalSessionInput, TerminalStatus, TerminalStore,
    decode_legacy_terminal_output_json, decode_terminal_output, encode_terminal_input_json,
    encode_terminal_output, is_terminal_binary_frame,
};
use goat2_contracts::{ClientFrame, limits};
use serde_json::json;

#[test]
fn constants_pin_real_host_wire_contract() {
    assert_eq!(TERMINAL_WS_BINARY_CAP, "terminal_ws.binary/1");
    assert_eq!(TERMINAL_BINARY_MAGIC, *b"T1");
    assert_eq!(TERMINAL_BINARY_HEADER_LEN, 28);
    assert_eq!(
        TERMINAL_BINARY_MAX_FRAME_BYTES,
        limits::HOST_FRAME_MAX_BYTES
    );
}

#[test]
fn t1_round_trips_korean_emoji_and_raw_non_utf8_bytes_losslessly() {
    let mut raw = Vec::new();
    raw.extend_from_slice("안녕하세요 🚀\x1b[32mOK\x1b[0m".as_bytes());
    raw.extend_from_slice(&[0xff, 0xfe, 0xed, 0x95]); // raw non-UTF-8 + split Korean lead bytes

    let encoded =
        encode_terminal_output("sub-1", "term-42", 7, 12_345, true, false, &raw).expect("encode");
    assert!(is_terminal_binary_frame(&encoded));
    assert_eq!(encoded[3], TERMINAL_BINARY_FLAG_GAP);
    assert_eq!(
        encoded.len(),
        TERMINAL_BINARY_HEADER_LEN + 5 + 7 + raw.len()
    );

    let decoded = decode_terminal_output(&encoded).expect("decode");
    assert_eq!(
        decoded,
        DecodedTerminalOutput {
            sub_id: "sub-1".into(),
            terminal_id: "term-42".into(),
            epoch: 7,
            position: 12_345,
            seq: None,
            gap: true,
            reset: false,
            data: raw,
        }
    );
}

#[test]
fn t1_rejects_malformed_truncated_reserved_flags_bad_utf8_ids_and_oversized_frames() {
    let too_big = vec![b'a'; TERMINAL_BINARY_MAX_FRAME_BYTES];
    assert_eq!(
        encode_terminal_output("s", "t", 1, 0, false, false, &too_big),
        Err(TerminalBinaryCodecError::TooLarge)
    );
    assert_eq!(
        encode_terminal_output("", "t", 1, 0, false, false, b"hi"),
        Err(TerminalBinaryCodecError::EmptyId)
    );
    assert_eq!(
        encode_terminal_output("s", "", 1, 0, false, false, b"hi"),
        Err(TerminalBinaryCodecError::EmptyId)
    );

    let mut frame =
        encode_terminal_output("s", "t", 1, 2, false, true, b"hi").expect("valid frame");
    assert_eq!(frame[3], TERMINAL_BINARY_FLAG_RESET);

    // Reserved flag bit -> Protocol error (1002).
    frame[3] |= 0x08;
    let err = decode_terminal_output(&frame).unwrap_err();
    assert_eq!(err, TerminalBinaryCodecError::ReservedFlags);
    assert_eq!(err.ws_close_code(), 1002);
    frame[3] &= !0x08;

    // Truncated -> Protocol error (1002).
    assert_eq!(
        decode_terminal_output(&frame[..frame.len() - 1]),
        Err(TerminalBinaryCodecError::LengthMismatch)
    );
    assert_eq!(
        decode_terminal_output(&frame[..10]),
        Err(TerminalBinaryCodecError::Truncated)
    );

    // Invalid UTF-8 in terminal_id -> Invalid payload (1007).
    let mut bad_utf8 = frame.clone();
    bad_utf8[TERMINAL_BINARY_HEADER_LEN + 1] = 0xff;
    let utf8_err = decode_terminal_output(&bad_utf8).unwrap_err();
    assert_eq!(utf8_err, TerminalBinaryCodecError::InvalidUtf8Id);
    assert_eq!(utf8_err.ws_close_code(), 1007);

    // Wrong magic -> Protocol error (1002).
    frame[0] = b'Z';
    assert!(!is_terminal_binary_frame(&frame));
    assert_eq!(
        decode_terminal_output(&frame),
        Err(TerminalBinaryCodecError::InvalidMagic)
    );
}

#[test]
fn streaming_utf8_decoder_reassembles_split_korean_and_emoji_and_resets_on_gap() {
    let payload = "한글🚀완료".as_bytes();
    let mut dec = StreamingUtf8Decoder::new();
    let mut out = String::new();
    out.push_str(&dec.decode(&payload[..2])); // partial 3-byte Hangul
    out.push_str(&dec.decode(&payload[2..8])); // finish Hangul + partial 4-byte emoji
    out.push_str(&dec.decode(&payload[8..])); // finish emoji + remaining Hangul
    assert_eq!(out, "한글🚀완료");

    // On gap/reset, pending partial tail is dropped cleanly instead of corrupting the next frame.
    let partial = &"한".as_bytes()[..2];
    assert_eq!(dec.decode(partial), "");
    dec.reset();
    assert_eq!(dec.decode(b"OK"), "OK");
}

#[test]
fn legacy_json_terminal_output_fallback_and_terminal_input_match_contracts() {
    let legacy = json!({
        "type": "terminal_output",
        "subId": "sub-legacy",
        "terminalId": "term-9",
        "cursor": { "epoch": 3, "position": 99 },
        "data": "hello 한글",
        "gap": true
    })
    .to_string();

    let decoded = decode_legacy_terminal_output_json(&legacy).expect("legacy json");
    assert_eq!(decoded.sub_id, "sub-legacy");
    assert_eq!(decoded.terminal_id, "term-9");
    assert_eq!(decoded.epoch, 3);
    assert_eq!(decoded.position, 99);
    assert!(decoded.gap);
    assert!(!decoded.reset);
    assert_eq!(decoded.data, "hello 한글".as_bytes());

    // Client-to-host input always encodes as valid ClientFrame::TerminalInput JSON.
    let remote = crate::routing::WireMachineRef {
        node_id: "node-1".into(),
        name: "Mac Mini".into(),
    };
    let input_json = encode_terminal_input_json("term-9", "ls -la\n", Some("thr-1"), Some(&remote))
        .expect("encode terminal_input");
    let wire: ClientFrame =
        serde_json::from_str(&input_json).expect("valid ClientFrame::TerminalInput");
    assert!(matches!(
        wire,
        ClientFrame::TerminalInput {
            terminal_id,
            data,
            thread_id: Some(_),
            machine: Some(_),
        } if terminal_id == "term-9" && data == "ls -la\n"
    ));

    // TerminalStore applies decoded T1 output cursor under generation fencing.
    let mut store = TerminalStore::default();
    store
        .upsert_session(TerminalSessionInput {
            session_id: "term-9".into(),
            environment_id: "env-1".into(),
            thread_id: "thr-1".into(),
            cwd: "/work".into(),
            title: "zsh".into(),
            dimensions: TerminalDimensions { cols: 80, rows: 24 },
            status: TerminalStatus::Running,
            reconnect_generation: 2,
            scrollback_limit: None,
        })
        .unwrap();
    store
        .apply_terminal_output_cursor("term-9", 2, &decoded, 5_000)
        .expect("apply cursor");
    let session = store.session("term-9").unwrap();
    assert_eq!(
        session.cursor,
        TerminalCursor {
            epoch: 3,
            byte_offset: 99,
        }
    );
    assert_eq!(session.metadata.last_output_at_ms, Some(5_000));
}

/// The host's `T1` frame with `seq` (#7062, crates/goat2-host-ports/src/terminal/ws/binary.rs): flag bit 2,
/// and 8 big-endian bytes between the fixed header and the ids.
fn numbered_frame(seq: u64) -> Vec<u8> {
    let plain = encode_terminal_output(
        "sub-1",
        "term-42",
        7,
        12_345,
        true,
        false,
        "한글".as_bytes(),
    )
    .expect("encode");
    let mut frame = plain[..TERMINAL_BINARY_HEADER_LEN].to_vec();
    frame[3] |= 0x04;
    frame.extend_from_slice(&seq.to_be_bytes());
    frame.extend_from_slice(&plain[TERMINAL_BINARY_HEADER_LEN..]);
    frame
}

#[test]
fn t1_decodes_the_sequence_flag_and_keeps_ids_and_data_aligned() {
    let decoded = decode_terminal_output(&numbered_frame(99)).expect("a numbered frame decodes");
    assert_eq!(
        serde_json::to_value(&decoded).unwrap(),
        json!({
            "subId": "sub-1", "terminalId": "term-42", "epoch": 7, "position": 12_345, "seq": 99,
            "gap": true, "reset": false, "data": "한글".as_bytes(),
        })
    );
    // An unnumbered frame looks as it did before.
    let plain = encode_terminal_output("s", "t", 1, 2, false, true, b"hi").unwrap();
    let plain = serde_json::to_value(decode_terminal_output(&plain).unwrap()).unwrap();
    assert!(plain.get("seq").is_none(), "{plain}");
}

#[test]
fn t1_with_the_sequence_flag_is_still_checked_strictly() {
    let frame = numbered_frame(99);
    // Too short for the sequence number the flag announces.
    assert_eq!(
        decode_terminal_output(&frame[..TERMINAL_BINARY_HEADER_LEN + 7]),
        Err(TerminalBinaryCodecError::Truncated)
    );
    assert_eq!(
        decode_terminal_output(&frame[..frame.len() - 1]),
        Err(TerminalBinaryCodecError::LengthMismatch)
    );
    // The flag without the number: the ids are read as one, and the frame is refused.
    let mut missing = encode_terminal_output("sub", "term", 1, 2, false, false, b"hi").unwrap();
    missing[3] |= 0x04;
    assert!(decode_terminal_output(&missing).is_err());
    assert_eq!(
        decode_terminal_output(&numbered_frame(1 << 53)),
        Err(TerminalBinaryCodecError::UnsafeCursor)
    );
    // Bits 3..7 stay reserved.
    let mut reserved = numbered_frame(99);
    reserved[3] |= 0x08;
    assert_eq!(
        decode_terminal_output(&reserved),
        Err(TerminalBinaryCodecError::ReservedFlags)
    );
}

#[test]
fn legacy_json_output_keeps_its_sequence_number() {
    let frame = |seq: Option<u64>| {
        let mut frame = json!({
            "type": "terminal_output", "subId": "s", "terminalId": "t",
            "cursor": {"epoch": 1, "position": 2}, "data": "hi",
        });
        if let Some(seq) = seq {
            frame["seq"] = json!(seq);
        }
        let decoded = decode_legacy_terminal_output_json(&frame.to_string()).unwrap();
        serde_json::to_value(decoded).unwrap().get("seq").cloned()
    };
    assert_eq!(frame(Some(5)), Some(json!(5)));
    assert_eq!(frame(None), None);
}
