//! Tests for `/ws/device-stream` binary framing, simulator/emulator input encoding,
//! `/ws/speech/live/v2/` PCM16/control transport, and `DeviceStreamSessionHandle`.

use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use goat2_mobile_transport::pen::client::{
    InboundBinaryOutcome, OutboundWsFrame, PassThroughBinaryProcessor, SocketNegotiationState,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message as WsMessage;

use super::device_stream_binary::{
    IOS_SIM_MSG_TOUCH, MAX_LIVE_VOICE_PCM_BATCH_BYTES, MAX_LIVE_VOICE_PCM_CHUNK_BYTES,
};
use super::lifecycle::run_active_ws_session;
use super::terminal_binary::{TerminalBinaryNegotiation, decode_inbound_binary_frame};
use super::*;

fn sample_png_bytes(width: u32, height: u32) -> Vec<u8> {
    let mut png = Vec::with_capacity(32);
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    png.extend_from_slice(&13u32.to_be_bytes());
    png.extend_from_slice(b"IHDR");
    png.extend_from_slice(&width.to_be_bytes());
    png.extend_from_slice(&height.to_be_bytes());
    png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    png
}

fn sample_jpeg_bytes(width: u16, height: u16) -> Vec<u8> {
    let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08];
    jpg.extend_from_slice(&height.to_be_bytes());
    jpg.extend_from_slice(&width.to_be_bytes());
    jpg.extend_from_slice(&[3, 1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0, 0xFF, 0xD9]);
    jpg
}

#[test]
fn device_stream_and_live_voice_v2_route_classifiers_enforce_strict_bounds() {
    assert!(pen_is_device_stream_route("/ws/device-stream".into()));
    assert!(pen_is_device_stream_route(
        "/ws/device-stream?device=SIM-1&hostId=local".into()
    ));
    assert!(pen_is_device_stream_route(
        "/ws/device-stream/sess-1".into()
    ));
    assert!(!pen_is_device_stream_route(
        "/ws/device-stream/../etc".into()
    ));
    assert!(!pen_is_device_stream_route(
        "/ws/device-stream/%2e%2e".into()
    ));
    assert!(!pen_is_device_stream_route(
        "/ws/device-stream/%252e%252e/admin".into()
    ));
    assert!(!pen_is_device_stream_route(
        "/ws/device-stream%2ffoo".into()
    ));
    assert!(!pen_is_device_stream_route("/ws/device-stream//foo".into()));
    assert!(!pen_is_device_stream_route(
        "/ws/device-stream/\u{0085}bad".into()
    ));
    assert!(!pen_is_device_stream_route("/ws/device-stream-evil".into()));
    assert!(!pen_is_device_stream_route("/ws/speech/live/v2/s1".into()));

    assert!(pen_is_live_voice_v2_route(
        "/ws/speech/live/v2/live-1".into()
    ));
    assert!(pen_is_live_voice_v2_route(
        "/ws/speech/live/v2/sess_01.a-b".into()
    ));
    assert!(!pen_is_live_voice_v2_route("/ws/speech/live/v2/".into()));
    assert!(!pen_is_live_voice_v2_route("/ws/speech/live/v2/a/b".into()));
    assert!(!pen_is_live_voice_v2_route("/ws/speech/live/v2/..".into()));
    assert!(!pen_is_live_voice_v2_route(
        "/ws/speech/live/v2/a?x=1".into()
    ));
    assert!(!pen_is_live_voice_v2_route(
        "/ws/speech/live/v2/%2e%2e".into()
    ));

    let path = pen_normalize_device_stream_ws_path(
        Some("emulator-5554".into()),
        Some("local".into()),
        Some("Android".into()),
    )
    .expect("normalize path");
    assert_eq!(
        path,
        "/ws/device-stream?device=emulator-5554&hostId=local&platform=android"
    );
    assert!(pen_normalize_device_stream_ws_path(Some("../bad".into()), None, None).is_err());
    assert!(pen_normalize_device_stream_ws_path(None, None, Some("windows".into())).is_err());
}

#[test]
fn device_stream_d1_and_raw_image_frames_round_trip_and_parse_dimensions() {
    let png = sample_png_bytes(1179, 2556);
    assert!(pen_is_device_stream_binary_frame(png.clone()));

    let raw_png = pen_decode_device_stream_frame(png.clone()).expect("decode raw PNG");
    assert_eq!(raw_png.format, FfiDeviceStreamImageFormat::Png);
    assert_eq!(raw_png.width, 1179);
    assert_eq!(raw_png.height, 2556);
    assert_eq!(raw_png.data, png);

    let jpg = sample_jpeg_bytes(390, 844);
    let raw_jpg = pen_decode_device_stream_frame(jpg.clone()).expect("decode raw JPEG");
    assert_eq!(raw_jpg.format, FfiDeviceStreamImageFormat::Jpeg);
    assert_eq!(raw_jpg.width, 390);
    assert_eq!(raw_jpg.height, 844);
    assert_eq!(raw_jpg.data, jpg);

    // D1 envelope preserves seq, timestamp, format, keyframe and infers dimensions when 0.
    let d1 = pen_encode_device_stream_frame(
        42,
        0,
        0,
        1_700_000_000_000,
        FfiDeviceStreamImageFormat::Jpeg,
        true,
        jpg.clone(),
    )
    .expect("encode D1");
    assert!(pen_is_device_stream_binary_frame(d1.clone()));
    let dec = pen_decode_device_stream_frame(d1).expect("decode D1");
    assert_eq!(dec.seq, 42);
    assert_eq!(dec.width, 390);
    assert_eq!(dec.height, 844);
    assert_eq!(dec.timestamp_ms, 1_700_000_000_000);
    assert!(dec.keyframe);
    assert_eq!(dec.data, jpg);

    // Truncated D1 fails closed.
    assert!(pen_decode_device_stream_frame(b"D1\x01\x00short".to_vec()).is_err());
    // Random garbage fails closed.
    assert!(!pen_is_device_stream_binary_frame(b"NOPE1234".to_vec()));
    assert!(pen_decode_device_stream_frame(b"NOPE1234".to_vec()).is_err());

    // WebP VP8L (25 bytes minimal header), VP8X (30 bytes), and VP8 (30 bytes) parse cleanly.
    let mut vp8l = vec![0u8; 25];
    vp8l[0..4].copy_from_slice(b"RIFF");
    vp8l[8..12].copy_from_slice(b"WEBP");
    vp8l[12..16].copy_from_slice(b"VP8L");
    vp8l[20] = 0x2F;
    let packed: u32 = (390 - 1) | ((844 - 1) << 14);
    vp8l[21..25].copy_from_slice(&packed.to_le_bytes());
    let dec_vp8l = pen_decode_device_stream_frame(vp8l).expect("decode 25B VP8L");
    assert_eq!(dec_vp8l.format, FfiDeviceStreamImageFormat::Webp);
    assert_eq!((dec_vp8l.width, dec_vp8l.height), (390, 844));

    let mut vp8x = vec![0u8; 30];
    vp8x[0..4].copy_from_slice(b"RIFF");
    vp8x[8..12].copy_from_slice(b"WEBP");
    vp8x[12..16].copy_from_slice(b"VP8X");
    vp8x[24..27].copy_from_slice(&[0x85, 0x01, 0x00]); // 389 + 1 = 390
    vp8x[27..30].copy_from_slice(&[0x4B, 0x03, 0x00]); // 843 + 1 = 844
    let dec_vp8x = pen_decode_device_stream_frame(vp8x).expect("decode VP8X");
    assert_eq!((dec_vp8x.width, dec_vp8x.height), (390, 844));

    let mut vp8 = vec![0u8; 30];
    vp8[0..4].copy_from_slice(b"RIFF");
    vp8[8..12].copy_from_slice(b"WEBP");
    vp8[12..16].copy_from_slice(b"VP8 ");
    vp8[23..26].copy_from_slice(&[0x9D, 0x01, 0x2A]);
    vp8[26..28].copy_from_slice(&640u16.to_le_bytes());
    vp8[28..30].copy_from_slice(&480u16.to_le_bytes());
    let dec_vp8 = pen_decode_device_stream_frame(vp8).expect("decode VP8");
    assert_eq!((dec_vp8.width, dec_vp8.height), (640, 480));

    // SEMU H.264 packet decodes cleanly; empty 16-byte SEMU is rejected.
    let mut semu = Vec::new();
    semu.extend_from_slice(b"SEMU");
    semu.extend_from_slice(&[1, 1, 0, 0]);
    semu.extend_from_slice(&123_456u64.to_be_bytes());
    semu.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x65]);
    assert!(pen_is_device_stream_binary_frame(semu.clone()));
    let dec_semu = pen_decode_device_stream_frame(semu).expect("decode SEMU");
    assert_eq!(dec_semu.format, FfiDeviceStreamImageFormat::H264);
    assert!(dec_semu.keyframe);
    assert_eq!(dec_semu.timestamp_ms, 123_456);
    assert_eq!(dec_semu.data, vec![0x00, 0x00, 0x00, 0x01, 0x65]);
    assert!(!pen_is_device_stream_binary_frame(
        b"SEMU\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00".to_vec()
    ));
}

#[test]
fn device_stream_input_encoding_matches_phone_relay_contract_and_redacts_debug() {
    let tap = pen_encode_device_stream_input_json(FfiDeviceStreamInput::Tap { x: 1.5, y: -0.2 })
        .expect("tap");
    let tap_v: Value = serde_json::from_str(&tap).unwrap();
    assert_eq!(tap_v, json!({ "type": "tap", "x": 10000, "y": 0 }));

    // NaN/Inf rejected fail-closed.
    assert!(
        pen_encode_device_stream_input_json(FfiDeviceStreamInput::Tap {
            x: f64::NAN,
            y: 0.5,
        })
        .is_err()
    );

    let swipe = pen_encode_device_stream_input_json(FfiDeviceStreamInput::Swipe {
        start_x: 0.5,
        start_y: 0.8,
        end_x: 0.5,
        end_y: 0.2,
        duration_ms: 300,
    })
    .expect("swipe");
    let swipe_v: Value = serde_json::from_str(&swipe).unwrap();
    assert_eq!(
        swipe_v,
        json!({ "type": "swipe", "x1": 5000, "y1": 8000, "x2": 5000, "y2": 2000, "durationMs": 300 })
    );
    assert!(
        pen_encode_device_stream_input_json(FfiDeviceStreamInput::Swipe {
            start_x: 0.1,
            start_y: 0.1,
            end_x: 0.2,
            end_y: 0.2,
            duration_ms: 0,
        })
        .is_err()
    );

    let key_input = FfiDeviceStreamInput::Key {
        key: "Enter".into(),
        down: true,
    };
    assert!(!format!("{key_input:?}").contains("Enter"));
    let key_json = pen_encode_device_stream_input_json(key_input).expect("key");
    assert_eq!(
        serde_json::from_str::<Value>(&key_json).unwrap(),
        json!({ "type": "pressKey", "key": "Enter" })
    );

    let text_input = FfiDeviceStreamInput::Text {
        text: "secret-password-123".into(),
    };
    assert!(!format!("{text_input:?}").contains("secret-password-123"));

    let btn = pen_encode_device_stream_input_json(FfiDeviceStreamInput::Button {
        button: FfiDeviceStreamButton::AppSwitcher,
    })
    .expect("button");
    assert_eq!(
        serde_json::from_str::<Value>(&btn).unwrap(),
        json!({ "type": "button", "name": "appSwitcher" })
    );
}

#[test]
fn device_stream_and_live_voice_sockets_enforce_route_isolation_and_chunking() {
    let mgr = PenTransportManager::new(PenTransportConfig::default()).expect("manager");
    mgr.insert_test_device_stream_slot("dev-sock-1");
    mgr.insert_test_active_slot("speech-sock-1", true);
    mgr.insert_test_active_slot("machine-sock-1", false);

    // Device stream socket forbids Z1/T1/SchemaBinary offers and terminal input.
    assert!(
        mgr.offer_transport_capabilities("dev-sock-1".into(), "r1".into(), true, false, true)
            .is_err()
    );
    assert!(
        mgr.offer_schema_binary("dev-sock-1".into(), "r2".into())
            .is_err()
    );
    assert!(
        mgr.send_terminal_input(
            "dev-sock-1".into(),
            "t1".into(),
            "ls".into(),
            None,
            None,
            None
        )
        .is_err()
    );

    // Device stream socket accepts structured input + valid serve-sim tagged binary.
    mgr.send_device_stream_input(
        "dev-sock-1".into(),
        FfiDeviceStreamInput::Tap { x: 0.25, y: 0.75 },
    )
    .expect("send tap");
    let mut sim_touch = vec![IOS_SIM_MSG_TOUCH];
    sim_touch.extend_from_slice(br#"{"type":"begin","x":0.25,"y":0.75}"#);
    mgr.send_device_stream_binary("dev-sock-1".into(), sim_touch.clone())
        .expect("send sim binary");
    // Reject unknown binary tag on device stream.
    assert!(
        mgr.send_device_stream_binary("dev-sock-1".into(), vec![0x99, 0x01])
            .is_err()
    );
    // Reject device stream input on non-device-stream socket.
    assert!(
        mgr.send_device_stream_input(
            "machine-sock-1".into(),
            FfiDeviceStreamInput::Tap { x: 0.5, y: 0.5 }
        )
        .is_err()
    );

    let dev_frames = mgr.drain_test_outbound_frames("dev-sock-1");
    assert_eq!(dev_frames.len(), 2);
    assert!(matches!(&dev_frames[0], OutboundWsFrame::Text(t) if t.contains("\"tap\"")));
    assert!(matches!(&dev_frames[1], OutboundWsFrame::Binary(b) if b == &sim_touch));

    // Live Voice PCM16 chunks > 16 KiB across multiple WS frames and enforces speech-only + even bytes.
    let pcm_40k = vec![0x11u8; MAX_LIVE_VOICE_PCM_CHUNK_BYTES * 2 + 1024];
    let chunks = mgr
        .send_live_voice_pcm16("speech-sock-1".into(), pcm_40k)
        .expect("chunked pcm16");
    assert_eq!(chunks, 3);
    assert!(
        mgr.send_live_voice_pcm16("speech-sock-1".into(), vec![1, 2, 3])
            .is_err()
    );
    assert!(
        mgr.send_live_voice_pcm16(
            "speech-sock-1".into(),
            vec![0u8; MAX_LIVE_VOICE_PCM_BATCH_BYTES + 2]
        )
        .is_err()
    );
    assert!(
        mgr.send_live_voice_pcm16("machine-sock-1".into(), vec![0u8; 64])
            .is_err()
    );

    mgr.send_live_voice_control(
        "speech-sock-1".into(),
        json!({ "kind": "interrupt", "sessionId": "s1" }).to_string(),
    )
    .expect("live voice control");
    assert!(
        mgr.send_live_voice_control("speech-sock-1".into(), "not json".into())
            .is_err()
    );
    assert!(
        mgr.send_live_voice_control("machine-sock-1".into(), r#"{"kind":"stop"}"#.into())
            .is_err()
    );
}

#[test]
fn decode_inbound_binary_demux_handles_device_stream_fail_closed() {
    let mut neg = SocketNegotiationState::default();
    let term = TerminalBinaryNegotiation::default();
    let png = sample_png_bytes(400, 800);

    // Device stream passes valid PNG, D1, and 0x82/0x83 control frames.
    let (ok_png, _) = decode_inbound_binary_frame(
        &mut neg,
        &term,
        "ds",
        false,
        true,
        &png,
        &PassThroughBinaryProcessor,
    );
    assert!(matches!(ok_png, InboundBinaryOutcome::PassThroughBinary(_)));

    // Truncated D1 fails closed with 1002.
    let (bad_d1, _) = decode_inbound_binary_frame(
        &mut neg,
        &term,
        "ds",
        false,
        true,
        b"D1\x01\x00short",
        &PassThroughBinaryProcessor,
    );
    assert!(matches!(
        bad_d1,
        InboundBinaryOutcome::Reject {
            close_code: 1002,
            ..
        }
    ));

    // Unrecognized binary on device stream fails closed with 1003.
    let (bad_unk, _) = decode_inbound_binary_frame(
        &mut neg,
        &term,
        "ds",
        false,
        true,
        b"UNKNOWN_MAGIC",
        &PassThroughBinaryProcessor,
    );
    assert!(matches!(
        bad_unk,
        InboundBinaryOutcome::Reject {
            close_code: 1003,
            ..
        }
    ));

    // Oversize (> 8 MiB) binary on device stream fails closed with 1009.
    let huge = vec![0xFFu8; (8 * 1024 * 1024) + 1];
    let (bad_huge, _) = decode_inbound_binary_frame(
        &mut neg,
        &term,
        "ds",
        false,
        true,
        &huge,
        &PassThroughBinaryProcessor,
    );
    assert!(matches!(
        bad_huge,
        InboundBinaryOutcome::Reject {
            close_code: 1009,
            ..
        }
    ));
}

#[test]
fn send_live_voice_pcm16_rejects_multi_chunk_batch_atomically_on_queue_full() {
    use goat2_mobile_transport::pen::client::MAX_OUTBOUND_QUEUE_FRAMES;

    let mgr = PenTransportManager::new(PenTransportConfig::default()).expect("manager");
    mgr.insert_test_active_slot("speech-full", true);
    // Fill queue to MAX_OUTBOUND_QUEUE_FRAMES - 1 so a 3-chunk PCM16 batch cannot fit.
    for _ in 0..(MAX_OUTBOUND_QUEUE_FRAMES - 1) {
        mgr.send_live_voice_control("speech-full".into(), r#"{"kind":"ping"}"#.into())
            .expect("fill");
    }
    let before = mgr.stats().total_frames_out;
    let err = mgr
        .send_live_voice_pcm16(
            "speech-full".into(),
            vec![0x11u8; MAX_LIVE_VOICE_PCM_CHUNK_BYTES * 2 + 1024],
        )
        .expect_err("must reject without partial write");
    assert!(matches!(err, PenTransportError::QueueFull { .. }));
    assert_eq!(mgr.stats().total_frames_out, before);
    let drained = mgr.drain_test_outbound_frames("speech-full");
    assert_eq!(drained.len(), MAX_OUTBOUND_QUEUE_FRAMES - 1);
    assert!(
        drained
            .iter()
            .all(|f| matches!(f, OutboundWsFrame::Text(_)))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn active_ws_session_delivers_binary_device_stream_frames_and_rejects_bad_magic() {
    struct CaptureListener {
        binaries: Arc<Mutex<Vec<Vec<u8>>>>,
        closed: Arc<tokio::sync::Notify>,
        close_code: Arc<Mutex<Option<u16>>>,
    }
    impl PenSocketListener for CaptureListener {
        fn on_open(&self, _: String, _: u64, _: PenPathKind) -> Result<(), PenListenerError> {
            Ok(())
        }
        fn on_text_frame(&self, _: String, _: u64, _: String) -> Result<(), PenListenerError> {
            Ok(())
        }
        fn on_binary_frame(
            &self,
            _: String,
            _: u64,
            data: Vec<u8>,
        ) -> Result<(), PenListenerError> {
            self.binaries.lock().unwrap().push(data);
            Ok(())
        }
        fn on_close(&self, event: PenCloseEvent) -> Result<(), PenListenerError> {
            *self.close_code.lock().unwrap() = Some(event.code);
            self.closed.notify_waiters();
            Ok(())
        }
    }

    let listener_tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener_tcp.local_addr().unwrap();
    let png = sample_png_bytes(320, 640);
    let png_server = png.clone();
    let server = tokio::spawn(async move {
        let (stream, _) = listener_tcp.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        ws.send(WsMessage::Binary(png_server.into())).await.unwrap();
        ws.send(WsMessage::Binary(b"BAD_MAGIC_BYTES".to_vec().into()))
            .await
            .unwrap();
        let _ = ws.next().await;
    });

    let (client_ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}"))
        .await
        .unwrap();
    let mgr = PenTransportManager::new(PenTransportConfig::default()).unwrap();
    let binaries = Arc::new(Mutex::new(Vec::new()));
    let closed = Arc::new(tokio::sync::Notify::new());
    let close_code = Arc::new(Mutex::new(None));
    let capture = Arc::new(CaptureListener {
        binaries: Arc::clone(&binaries),
        closed: Arc::clone(&closed),
        close_code: Arc::clone(&close_code),
    });

    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let (redial_tx, redial_rx) = tokio::sync::watch::channel(false);
    let slot = Arc::new(super::manager::SocketSlot {
        socket_id: "ws-ds-live".into(),
        generation: 1,
        is_speech: false,
        is_device_stream: true,
        listener: capture,
        phase: Mutex::new(super::manager::SlotPhase::Active),
        path_kind: Mutex::new(PenPathKind::Direct),
        callback_gate: Mutex::new(super::callback_dispatch::CallbackOrderGate::default()),
        closed: std::sync::atomic::AtomicBool::new(false),
        cancel: Arc::new(tokio::sync::Notify::new()),
        canceled_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        cancel_tx,
        cancel_rx,
        outbound: Arc::new(goat2_mobile_transport::pen::client::BoundedOutboundQueue::new()),
        outbound_write_lock: Mutex::new(()),
        negotiation: Arc::new(Mutex::new(SocketNegotiationState::default())),
        terminal_binary: Mutex::new(TerminalBinaryNegotiation::default()),
        inbound: Arc::default(),
        relay: Mutex::new(None),
        redial_tx,
        redial_rx,
        terminal: Mutex::new(None),
    });
    {
        let inner = mgr.debug_inner();
        let mut st = inner.state.lock().unwrap();
        st.slots.insert("ws-ds-live".into(), Arc::clone(&slot));
        st.active_sockets += 1;
    }

    run_active_ws_session(mgr.debug_inner(), slot, client_ws, None).await;
    let _ = server.await;
    assert_eq!(binaries.lock().unwrap().as_slice(), &[png]);
    assert_eq!(*close_code.lock().unwrap(), Some(1003));
}
