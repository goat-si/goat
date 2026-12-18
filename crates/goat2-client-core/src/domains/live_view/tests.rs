//! Deterministic unit tests for the `live_view` domain store.

use super::*;

fn clear_frame(seq: u64, captured_at_ms: u64) -> LiveViewFrameTelemetryInput {
    LiveViewFrameTelemetryInput {
        seq,
        frame_width: 960,
        frame_height: 600,
        viewport_width: 1280,
        viewport_height: 800,
        captured_at_ms,
        age_ms: 15,
        curtain_engaged: Some(false),
        curtain_reason: None,
    }
}

#[test]
fn privacy_curtain_fails_closed_on_init_unknown_signal_and_engaged_state() {
    let mut store = LiveViewStore::new("env-1");
    let opened = store
        .open_session(
            "lv-1",
            LiveViewTargetKind::PhoneDevice,
            "ios-sim-1",
            LiveViewAccessMode::Control,
        )
        .expect("open");

    // Newly opened session starts fail-closed until host confirms clear.
    assert_eq!(
        opened.privacy_curtain,
        PrivacyCurtainState::Engaged {
            reason: PrivacyCurtainReason::AwaitingVerification
        }
    );
    assert!(opened.telemetry.frame_redacted);

    // Frame with missing privacy signal (`None`) MUST fail closed!
    let mut ambiguous = clear_frame(1, 1_000);
    ambiguous.curtain_engaged = None;
    let t1 = store
        .ingest_frame_telemetry("lv-1", ambiguous)
        .expect("ingest ambiguous");
    assert!(t1.frame_redacted);
    assert_eq!(
        store.session("lv-1").expect("s").privacy_curtain,
        PrivacyCurtainState::Engaged {
            reason: PrivacyCurtainReason::Unknown
        }
    );
    assert!(matches!(
        store.build_acquire_control_request("lv-1"),
        Err(LiveViewDomainError::PrivacyCurtainActive { .. })
    ));

    // Explicit clear frame lifts curtain and exposes picture.
    let t2 = store
        .ingest_frame_telemetry("lv-1", clear_frame(2, 1_100))
        .expect("ingest clear");
    assert!(!t2.frame_redacted);
    assert_eq!(
        store.session("lv-1").expect("s").privacy_curtain,
        PrivacyCurtainState::Clear
    );

    // Secure field engages curtain immediately and blocks inputs even with active lease.
    store
        .apply_control_lease(
            "lv-1",
            ControlLease {
                holder: ControlLeaseHolder::LocalOperator,
                lease_id: Some("lease-1".into()),
                granted_at_ms: 1_100,
                expires_at_ms: 10_000,
            },
        )
        .expect("lease");
    store
        .set_privacy_curtain(
            "lv-1",
            PrivacyCurtainState::Engaged {
                reason: PrivacyCurtainReason::SecureField,
            },
        )
        .expect("engage curtain");
    assert!(store.session("lv-1").expect("s").telemetry.frame_redacted);
    assert_eq!(
        store.prepare_input_action(
            "lv-1",
            LiveViewInputAction::Tap { x: 100.0, y: 200.0 },
            1_200
        ),
        Err(LiveViewDomainError::PrivacyCurtainActive {
            session_id: "lv-1".into(),
            reason: PrivacyCurtainReason::SecureField,
        })
    );
}

#[test]
fn telemetry_tracks_fps_and_drops_out_of_order_frames() {
    let mut store = LiveViewStore::new("env-1");
    store
        .open_session(
            "lv-1",
            LiveViewTargetKind::DesktopApp,
            "win-42",
            LiveViewAccessMode::ViewOnly,
        )
        .expect("open");

    // 5 frames at 100ms intervals => 10.0 fps => estimated_fps_x10 == 100.
    for i in 1..=5 {
        store
            .ingest_frame_telemetry("lv-1", clear_frame(i, 1_000 + i * 100))
            .expect("frame");
    }
    let tel = &store.session("lv-1").expect("s").telemetry;
    assert_eq!(tel.frames_received, 5);
    assert_eq!(tel.estimated_fps_x10, 100);
    assert_eq!(tel.frames_dropped, 0);

    // Out-of-order seq=4 is dropped without corrupting last_frame_seq.
    store
        .ingest_frame_telemetry("lv-1", clear_frame(4, 1_600))
        .expect("stale frame");
    let tel = &store.session("lv-1").expect("s").telemetry;
    assert_eq!(tel.frames_dropped, 1);
    assert_eq!(tel.last_frame_seq, 5);

    // ViewOnly denies acquiring control.
    assert_eq!(
        store.build_acquire_control_request("lv-1"),
        Err(LiveViewDomainError::AccessModeDenied {
            session_id: "lv-1".into(),
            mode: LiveViewAccessMode::ViewOnly,
        })
    );
}

#[test]
fn operator_lease_validation_input_clamping_and_text_redaction() {
    let mut store = LiveViewStore::new("env-1");
    store
        .open_session(
            "lv-b",
            LiveViewTargetKind::BrowserTab,
            "tab-7",
            LiveViewAccessMode::Control,
        )
        .expect("open");
    store
        .ingest_frame_telemetry("lv-b", clear_frame(1, 1_000))
        .expect("clear");

    // Without lease, input is refused.
    assert!(matches!(
        store.prepare_input_action("lv-b", LiveViewInputAction::Tap { x: 10.0, y: 10.0 }, 1_100),
        Err(LiveViewDomainError::ControlLeaseRequired { .. })
    ));

    let acq = store
        .build_acquire_control_request("lv-b")
        .expect("acquire");
    assert_eq!(acq.method, "live_view.control.acquire");
    store
        .apply_control_lease(
            "lv-b",
            ControlLease {
                holder: ControlLeaseHolder::LocalOperator,
                lease_id: Some("lease-7".into()),
                granted_at_ms: 1_100,
                expires_at_ms: 5_000,
            },
        )
        .expect("lease");

    // Out-of-bounds coordinates are clamped cleanly to viewport (1280 x 800).
    let clamped = store
        .prepare_input_action(
            "lv-b",
            LiveViewInputAction::Tap {
                x: -50.0,
                y: 9_999.0,
            },
            2_000,
        )
        .expect("clamped tap");
    assert!(clamped.was_clamped);
    assert_eq!(
        clamped.clamped_action,
        LiveViewInputAction::Tap { x: 0.0, y: 800.0 }
    );

    // NaN coordinates fail closed.
    assert!(matches!(
        store.prepare_input_action(
            "lv-b",
            LiveViewInputAction::Tap {
                x: f64::NAN,
                y: 10.0
            },
            2_000
        ),
        Err(LiveViewDomainError::InvalidInputAction { .. })
    ));

    // Text input Debug output NEVER leaks keystrokes.
    let secret_action = LiveViewInputAction::TextInput {
        text: "hunter2_secret_password".into(),
    };
    let debug_str = format!("{secret_action:?}");
    assert!(!debug_str.contains("hunter2"));
    assert!(debug_str.contains("<23 bytes>"));

    // Control characters (other than \n, \r, \t) rejected.
    assert!(matches!(
        store.prepare_input_action(
            "lv-b",
            LiveViewInputAction::TextInput {
                text: "abc\x00def".into()
            },
            2_100
        ),
        Err(LiveViewDomainError::InvalidInputAction { .. })
    ));

    // Browser history navigate allowed on BrowserTab.
    assert!(
        store
            .prepare_input_action(
                "lv-b",
                LiveViewInputAction::HistoryNavigate { back: true },
                2_200
            )
            .is_ok()
    );

    // Expired lease fails closed and clears lease holder to None.
    assert_eq!(
        store.prepare_input_action("lv-b", LiveViewInputAction::Tap { x: 10.0, y: 10.0 }, 5_000),
        Err(LiveViewDomainError::LeaseExpired {
            session_id: "lv-b".into()
        })
    );
    assert_eq!(
        store.session("lv-b").expect("s").control_lease.holder,
        ControlLeaseHolder::None
    );
}
