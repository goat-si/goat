//! Frames that can carry a secret never enter a compressed Z1 payload (a length side channel).
use goat2_client_ffi::zstd_bridge::{
    ClientWsZstdMode, Z1_TAG_IDENTITY, decode_z1, encode_z1_envelope, encode_z1_outbound,
};

#[test]
fn secret_and_command_result_frames_bypass_zstd_compression() {
    let mode = ClientWsZstdMode::Dict;
    let pad = "a".repeat(4096);
    for frame in [
        serde_json::json!({"type": "command_result", "reqId": "r1", "ok": true, "value": {"token": format!("goat2pen1_{pad}")}}),
        serde_json::json!({"type": "phone_pairing", "pairingId": "p1", "code": "123456", "pad": pad}),
        serde_json::json!({"type": "thread_event", "subId": "s", "threadId": "t", "line": {"event": {"otp": "654321", "pad": pad}}}),
    ] {
        let frame = frame.to_string();
        assert_eq!(encode_z1_outbound(&frame, mode).unwrap(), None);
        let envelope = encode_z1_envelope(&frame, mode).unwrap();
        assert_eq!(envelope[2], Z1_TAG_IDENTITY);
        assert_eq!(decode_z1(&envelope, mode).unwrap(), frame);
    }
}
