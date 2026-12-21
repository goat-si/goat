//! Unit tests for `DeviceStreamSessionHandle` in `domains_parity_ffi/live_view.rs`.

use std::sync::Arc;

use super::*;
use crate::pen_transport_ffi::device_stream_binary::{
    IOS_SIM_TAG_INPUT_ADMITTED, IOS_SIM_TAG_SCREEN_CONFIG,
};
use crate::pen_transport_ffi::{
    FfiDeviceStreamButton, FfiDeviceStreamInput, PenTransportConfig, PenTransportManager,
};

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

#[test]
fn device_stream_session_handle_enforces_access_mode_curtain_and_ingests_frames() {
    let mgr = PenTransportManager::new(PenTransportConfig::default()).expect("manager");
    mgr.insert_test_device_stream_slot("ds-handle-1");
    let handle = DeviceStreamSessionHandle::new(
        Arc::clone(&mgr),
        FfiDeviceStreamSessionConfig {
            environment_id: "env-1".into(),
            device_id: "SIM-UDID-1".into(),
            host_id: "local".into(),
            platform: "ios".into(),
            access_mode: FfiLiveViewAccessMode::ViewOnly,
        },
    )
    .expect("handle");
    assert_eq!(
        handle.ws_path().expect("ws_path"),
        "/ws/device-stream?device=SIM-UDID-1&hostId=local&platform=ios"
    );

    handle.attach_test_socket("ds-handle-1");
    // ViewOnly blocks input.
    assert!(
        handle
            .send_input(FfiDeviceStreamInput::Tap { x: 0.5, y: 0.5 })
            .is_err()
    );

    // Switching to Control allows input; privacy curtain blocks it again.
    handle
        .set_access_mode(FfiLiveViewAccessMode::Control)
        .expect("control");
    handle
        .send_input(FfiDeviceStreamInput::Tap { x: 0.5, y: 0.5 })
        .expect("tap allowed");
    handle
        .set_privacy_curtain(FfiPrivacyCurtainState::Engaged {
            reason: FfiPrivacyCurtainReason::SecureField,
        })
        .expect("engage curtain");
    assert!(
        handle
            .send_input(FfiDeviceStreamInput::Button {
                button: FfiDeviceStreamButton::Home
            })
            .is_err()
    );

    // Clear curtain via control text frame + ingest serve-sim screen config + binary PNG.
    handle
        .ingest_text_frame(r#"{"privacyCurtain":false,"inputReady":true}"#.into())
        .expect("clear curtain");
    let mut cfg = vec![IOS_SIM_TAG_SCREEN_CONFIG];
    cfg.extend_from_slice(br#"{"width":393,"height":852,"orientation":"portrait"}"#);
    assert!(
        handle
            .ingest_binary_frame(cfg)
            .expect("screen cfg")
            .is_none()
    );
    assert!(
        handle
            .ingest_binary_frame(vec![IOS_SIM_TAG_INPUT_ADMITTED])
            .expect("input admitted")
            .is_none()
    );
    let img = handle
        .ingest_binary_frame(sample_png_bytes(393, 852))
        .expect("png")
        .expect("some frame");
    assert_eq!(img.seq, 1);
    assert_eq!(img.width, 393);
    assert_eq!(img.height, 852);

    let stats = handle.stats().expect("stats");
    assert_eq!(stats.state, FfiDeviceStreamSessionState::Streaming);
    assert_eq!(stats.frames_received, 1);
    assert_eq!(stats.inputs_sent, 1);
    assert!(stats.input_ready);
}

#[test]
fn device_stream_adapter_fences_stale_generations_contains_panics_and_rolls_back_open() {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::pen_transport_ffi::{PenCloseEvent, PenOpenOptions, PenPathKind};

    struct RecordingListener {
        opens: AtomicUsize,
        frames: AtomicUsize,
        closes: AtomicUsize,
        controls: Mutex<Vec<String>>,
        panic_on_control: bool,
    }
    impl DeviceStreamListener for RecordingListener {
        fn on_open(&self, _: PenPathKind) -> Result<(), FfiDeviceStreamListenerError> {
            self.opens.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn on_image_frame(
            &self,
            _: crate::pen_transport_ffi::FfiDeviceStreamBinaryFrame,
        ) -> Result<(), FfiDeviceStreamListenerError> {
            self.frames.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn on_control_event(&self, event_json: String) -> Result<(), FfiDeviceStreamListenerError> {
            if self.panic_on_control {
                panic!("boom in foreign listener");
            }
            self.controls.lock().unwrap().push(event_json);
            Ok(())
        }
        fn on_input_ready(&self, _: bool) -> Result<(), FfiDeviceStreamListenerError> {
            Ok(())
        }
        fn on_close(&self, _: PenCloseEvent) -> Result<(), FfiDeviceStreamListenerError> {
            self.closes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    let mgr = PenTransportManager::new(PenTransportConfig::default()).expect("manager");
    let handle = DeviceStreamSessionHandle::new(
        Arc::clone(&mgr),
        FfiDeviceStreamSessionConfig {
            environment_id: "env-1".into(),
            device_id: "SIM-1".into(),
            host_id: "local".into(),
            platform: "ios".into(),
            access_mode: FfiLiveViewAccessMode::Control,
        },
    )
    .expect("handle");

    let listener = Arc::new(RecordingListener {
        opens: AtomicUsize::new(0),
        frames: AtomicUsize::new(0),
        closes: AtomicUsize::new(0),
        controls: Mutex::new(Vec::new()),
        panic_on_control: false,
    });

    // open() rejects non-device-stream ws_path and rolls back cleanly on Pen open_socket error.
    let bad_opts = PenOpenOptions {
        socket_id: "ds-bad".into(),
        generation: 1,
        node_id: "node-1".into(),
        remote_noise_pub_b64: "invalid".into(),
        local_noise_key_b64: "invalid".into(),
        local_sign_key_b64: String::new(),
        relays: vec![],
        fallback_relays: vec![],
        direct: vec![],
        service: "goat".into(),
        ws_path: "/ws/device-stream".into(),
        timeout_ms: 1000,
    };
    assert!(
        handle
            .open(
                bad_opts,
                Arc::clone(&listener) as Arc<dyn DeviceStreamListener>
            )
            .is_err()
    );
    assert_eq!(
        handle.stats().unwrap().state,
        FfiDeviceStreamSessionState::Idle
    );

    // Generation 2 is active with privacy curtain engaged; stale generation 1 callbacks MUST NOT
    // clear privacy curtain, mutate frames, or fire listener callbacks.
    handle.attach_test_socket_gen("ds-gen2", 2);
    handle
        .set_privacy_curtain(FfiPrivacyCurtainState::Engaged {
            reason: FfiPrivacyCurtainReason::SecureField,
        })
        .expect("engage curtain");

    let adapter = handle.test_adapter(Arc::clone(&listener) as Arc<dyn DeviceStreamListener>);
    adapter
        .on_open("ds-gen2".into(), 1, PenPathKind::Direct)
        .expect("stale open ignored");
    adapter
        .on_text_frame(
            "ds-gen2".into(),
            1,
            r#"{"privacyCurtain":false,"inputReady":true}"#.into(),
        )
        .expect("stale text ignored");
    adapter
        .on_binary_frame("ds-gen2".into(), 1, sample_png_bytes(100, 200))
        .expect("stale binary ignored");

    assert_eq!(listener.opens.load(Ordering::SeqCst), 0);
    assert_eq!(listener.frames.load(Ordering::SeqCst), 0);
    assert!(listener.controls.lock().unwrap().is_empty());
    assert_eq!(
        handle.stats().unwrap().privacy_curtain,
        FfiPrivacyCurtainState::Engaged {
            reason: FfiPrivacyCurtainReason::SecureField
        }
    );

    // Matching generation 2 delivers frame cleanly.
    adapter
        .on_binary_frame("ds-gen2".into(), 2, sample_png_bytes(390, 844))
        .expect("gen2 binary");
    assert_eq!(listener.frames.load(Ordering::SeqCst), 1);

    // Stale generation 1 on_close MUST NOT invoke listener.on_close while generation 2 is active.
    adapter
        .on_close(PenCloseEvent {
            socket_id: "ds-gen1".into(),
            generation: 1,
            code: 1000,
            reason: "stale_close".into(),
            clean: true,
            refusal_reason: None,
            error: None,
        })
        .expect("stale close suppressed");
    assert_eq!(listener.closes.load(Ordering::SeqCst), 0);
    assert_eq!(
        handle.stats().unwrap().state,
        FfiDeviceStreamSessionState::Streaming
    );

    // Local close() followed by matching generation 2 on_close delivers exactly once (and
    // duplicate on_close for the same generation is suppressed).
    mgr.insert_test_active_slot("ds-gen2", false);
    handle.close("user_closed".into()).expect("local close");
    adapter
        .on_close(PenCloseEvent {
            socket_id: "ds-gen2".into(),
            generation: 2,
            code: 1000,
            reason: "user_closed".into(),
            clean: true,
            refusal_reason: None,
            error: None,
        })
        .expect("matching close delivered");
    adapter
        .on_close(PenCloseEvent {
            socket_id: "ds-gen2".into(),
            generation: 2,
            code: 1000,
            reason: "duplicate_close".into(),
            clean: true,
            refusal_reason: None,
            error: None,
        })
        .expect("duplicate close suppressed");
    assert_eq!(listener.closes.load(Ordering::SeqCst), 1);

    // Listener panic is contained as Err(PenListenerError::Failed) without unwinding.
    handle.attach_test_socket_gen("ds-gen3", 3);
    let panicking = Arc::new(RecordingListener {
        opens: AtomicUsize::new(0),
        frames: AtomicUsize::new(0),
        closes: AtomicUsize::new(0),
        controls: Mutex::new(Vec::new()),
        panic_on_control: true,
    });
    let panic_adapter = handle.test_adapter(panicking);
    assert!(
        panic_adapter
            .on_text_frame("ds-gen3".into(), 3, r#"{"inputReady":true}"#.into())
            .is_err()
    );
}
