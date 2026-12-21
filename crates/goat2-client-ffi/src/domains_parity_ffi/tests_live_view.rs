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
