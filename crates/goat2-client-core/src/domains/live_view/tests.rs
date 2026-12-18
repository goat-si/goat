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
fn privacy_curtain_fails_closed_across_init_stale_frames_and_invalid_metadata() {
    let mut store = LiveViewStore::new("env-1");
    let opened = store
        .open_session(
            "lv-1",
            LiveViewTargetKind::PhoneDevice,
            "ios-sim-1",
            LiveViewAccessMode::Control,
        )
        .expect("open");

    assert_eq!(
        opened.privacy_curtain,
        PrivacyCurtainState::Engaged {
            reason: PrivacyCurtainReason::AwaitingVerification
        }
    );
    assert!(opened.telemetry.frame_redacted);

    // Clear frame 1 lifts curtain; acquire lease.
    let t1 = store
        .ingest_frame_telemetry("lv-1", clear_frame(1, 1_000))
        .expect("clear 1");
    assert!(!t1.frame_redacted);
    store
        .apply_control_lease(
            "lv-1",
            ControlLease {
                holder: ControlLeaseHolder::LocalOperator,
                lease_id: Some("lease-1".into()),
                granted_at_ms: 1_000,
                expires_at_ms: 20_000,
            },
        )
        .expect("lease");

    // P1-1 regression: curtained seq 3 followed by stale clear seq 2 MUST stay curtained!
    let mut curtained3 = clear_frame(3, 1_300);
    curtained3.curtain_engaged = Some(true);
    curtained3.curtain_reason = Some(PrivacyCurtainReason::SecureField);
    store
        .ingest_frame_telemetry("lv-1", curtained3)
        .expect("curtained 3");
    let stale2 = store
        .ingest_frame_telemetry("lv-1", clear_frame(2, 1_200))
        .expect("stale clear 2");
    assert_eq!(stale2.last_frame_seq, 3);
    assert_eq!(stale2.frames_dropped, 1);
    assert!(stale2.frame_redacted);
    assert_eq!(
        store.session("lv-1").expect("s").privacy_curtain,
        PrivacyCurtainState::Engaged {
            reason: PrivacyCurtainReason::SecureField
        }
    );
    assert!(matches!(
        store.prepare_input_action(
            "lv-1",
            LiveViewInputAction::Tap { x: 100.0, y: 100.0 },
            1_400
        ),
        Err(LiveViewDomainError::PrivacyCurtainActive { .. })
    ));

    // P1-2 regression: clear seq 4, then zero-width frame with missing privacy signal MUST fail closed!
    store
        .ingest_frame_telemetry("lv-1", clear_frame(4, 1_500))
        .expect("clear 4");
    assert!(!store.session("lv-1").expect("s").telemetry.frame_redacted);
    let mut bad_frame = clear_frame(5, 1_600);
    bad_frame.frame_width = 0;
    bad_frame.curtain_engaged = None;
    assert!(matches!(
        store.ingest_frame_telemetry("lv-1", bad_frame),
        Err(LiveViewDomainError::InvalidFrameMetadata { .. })
    ));
    assert!(store.session("lv-1").expect("s").telemetry.frame_redacted);
    assert!(matches!(
        store.prepare_input_action(
            "lv-1",
            LiveViewInputAction::Tap { x: 100.0, y: 100.0 },
            1_700
        ),
        Err(LiveViewDomainError::PrivacyCurtainActive { .. })
    ));
}

#[test]
fn malformed_restrictive_frame_advances_watermark_and_delayed_lease_replay_is_fenced() {
    let mut store = LiveViewStore::new("env-1");
    store
        .open_session(
            "lv-2",
            LiveViewTargetKind::PhoneDevice,
            "ios-sim-2",
            LiveViewAccessMode::Control,
        )
        .expect("open");
    store
        .ingest_frame_telemetry("lv-2", clear_frame(1, 1_000))
        .expect("clear 1");
    store
        .apply_control_lease(
            "lv-2",
            ControlLease {
                holder: ControlLeaseHolder::LocalOperator,
                lease_id: Some("lease-pre-pause".into()),
                granted_at_ms: 1_000,
                expires_at_ms: 20_000,
            },
        )
        .expect("lease");

    // R2-P1-1 regression: malformed zero-width curtained seq 4 advances privacy watermark;
    // delayed valid clear seq 3 MUST NOT reopen curtain!
    let mut malformed4 = clear_frame(4, 1_400);
    malformed4.frame_width = 0;
    malformed4.curtain_engaged = Some(true);
    malformed4.curtain_reason = Some(PrivacyCurtainReason::SecureField);
    assert!(matches!(
        store.ingest_frame_telemetry("lv-2", malformed4),
        Err(LiveViewDomainError::InvalidFrameMetadata { .. })
    ));
    let delayed3 = store
        .ingest_frame_telemetry("lv-2", clear_frame(3, 1_300))
        .expect("delayed clear 3 dropped");
    assert!(delayed3.frame_redacted);
    assert_eq!(delayed3.frames_dropped, 1);
    assert!(matches!(
        store.prepare_input_action("lv-2", LiveViewInputAction::Tap { x: 10.0, y: 10.0 }, 1_500),
        Err(LiveViewDomainError::PrivacyCurtainActive { .. })
    ));
    // Newer verified clear seq 5 lifts curtain cleanly.
    let clear5 = store
        .ingest_frame_telemetry("lv-2", clear_frame(5, 1_500))
        .expect("clear 5");
    assert!(!clear5.frame_redacted);

    // R2-P1-2 regression: pause revokes `lease-pre-pause`; replaying it while paused OR after resume fails!
    store
        .set_session_status("lv-2", LiveViewSessionStatus::Paused)
        .expect("pause");
    assert!(matches!(
        store.apply_control_lease(
            "lv-2",
            ControlLease {
                holder: ControlLeaseHolder::LocalOperator,
                lease_id: Some("lease-pre-pause".into()),
                granted_at_ms: 1_000,
                expires_at_ms: 20_000,
            },
        ),
        Err(LiveViewDomainError::SessionInactive { .. })
    ));
    store
        .set_session_status("lv-2", LiveViewSessionStatus::Streaming)
        .expect("resume");
    assert!(matches!(
        store.apply_control_lease(
            "lv-2",
            ControlLease {
                holder: ControlLeaseHolder::LocalOperator,
                lease_id: Some("lease-pre-pause".into()),
                granted_at_ms: 1_000,
                expires_at_ms: 20_000,
            },
        ),
        Err(LiveViewDomainError::LeaseExpired { .. })
    ));
    assert!(matches!(
        store.prepare_input_action("lv-2", LiveViewInputAction::Tap { x: 10.0, y: 10.0 }, 1_600),
        Err(LiveViewDomainError::ControlLeaseRequired { .. })
    ));
}

#[test]
fn host_lease_transfer_and_65_revocations_never_permit_stale_lease_replay() {
    let mut store = LiveViewStore::new("env-1");
    store
        .open_session(
            "lv-3",
            LiveViewTargetKind::DesktopApp,
            "win-3",
            LiveViewAccessMode::Control,
        )
        .expect("open");
    store
        .ingest_frame_telemetry("lv-3", clear_frame(1, 1_000))
        .expect("clear");

    // R3-P1 regression A: grant LocalOperator A -> host transfers to Agent B -> replaying A fails!
    let lease_a = ControlLease {
        holder: ControlLeaseHolder::LocalOperator,
        lease_id: Some("lease-A".into()),
        granted_at_ms: 1_000,
        expires_at_ms: 50_000,
    };
    store
        .apply_control_lease("lv-3", lease_a.clone())
        .expect("grant A");
    store
        .apply_control_lease(
            "lv-3",
            ControlLease {
                holder: ControlLeaseHolder::Agent,
                lease_id: Some("lease-B".into()),
                granted_at_ms: 2_000,
                expires_at_ms: 50_000,
            },
        )
        .expect("host transfer to Agent B");
    assert!(matches!(
        store.prepare_input_action("lv-3", LiveViewInputAction::Tap { x: 10.0, y: 10.0 }, 2_100),
        Err(LiveViewDomainError::ControlLeaseRequired { .. })
    ));
    assert!(matches!(
        store.apply_control_lease("lv-3", lease_a.clone()),
        Err(LiveViewDomainError::LeaseExpired { .. })
    ));

    // R3-P1 regression B: grant LocalOperator C -> host transfers to None -> replaying C fails!
    let lease_c = ControlLease {
        holder: ControlLeaseHolder::LocalOperator,
        lease_id: Some("lease-C".into()),
        granted_at_ms: 3_000,
        expires_at_ms: 50_000,
    };
    store
        .apply_control_lease("lv-3", lease_c.clone())
        .expect("grant C");
    store
        .apply_control_lease("lv-3", ControlLease::default())
        .expect("host clears to None");
    assert!(matches!(
        store.apply_control_lease("lv-3", lease_c.clone()),
        Err(LiveViewDomainError::LeaseExpired { .. })
    ));

    // R3-P1 regression C: after 70 revocations (> MAX_REVOKED_LEASES=64),
    // replaying earlier unexpired revoked lease A or C STILL fails via monotonic grant floor!
    for idx in 0..70u64 {
        let granted = 4_000 + idx * 10;
        store
            .apply_control_lease(
                "lv-3",
                ControlLease {
                    holder: ControlLeaseHolder::LocalOperator,
                    lease_id: Some(format!("zzz-lease-{idx:03}")),
                    granted_at_ms: granted,
                    expires_at_ms: 100_000,
                },
            )
            .expect("grant loop");
        store
            .build_release_control_request("lv-3")
            .expect("release loop");
    }
    assert!(matches!(
        store.apply_control_lease("lv-3", lease_a),
        Err(LiveViewDomainError::LeaseExpired { .. })
    ));
    assert!(matches!(
        store.apply_control_lease("lv-3", lease_c),
        Err(LiveViewDomainError::LeaseExpired { .. })
    ));
    // A brand-new lease with a newer timestamp still succeeds cleanly.
    store
        .apply_control_lease(
            "lv-3",
            ControlLease {
                holder: ControlLeaseHolder::LocalOperator,
                lease_id: Some("lease-fresh".into()),
                granted_at_ms: 10_000,
                expires_at_ms: 100_000,
            },
        )
        .expect("fresh lease succeeds");
}

#[test]
fn telemetry_tracks_fps_drops_stale_and_emits_access_mode_change() {
    let mut store = LiveViewStore::new("env-1");
    store
        .open_session(
            "lv-1",
            LiveViewTargetKind::DesktopApp,
            "win-42",
            LiveViewAccessMode::Control,
        )
        .expect("open");

    // P2 regression: Control -> ViewOnly downgrade without active lease emits AccessModeChanged.
    let before = store.revision();
    store
        .set_access_mode("lv-1", LiveViewAccessMode::ViewOnly)
        .expect("downgrade");
    assert!(store.revision() > before);

    for i in 1..=5 {
        store
            .ingest_frame_telemetry("lv-1", clear_frame(i, 1_000 + i * 100))
            .expect("frame");
    }
    let tel = &store.session("lv-1").expect("s").telemetry;
    assert_eq!(tel.frames_received, 5);
    assert_eq!(tel.estimated_fps_x10, 100);
    assert_eq!(tel.frames_dropped, 0);

    assert_eq!(
        store.build_acquire_control_request("lv-1"),
        Err(LiveViewDomainError::AccessModeDenied {
            session_id: "lv-1".into(),
            mode: LiveViewAccessMode::ViewOnly,
        })
    );
}

#[test]
fn lease_lifecycle_pause_invalidation_clamping_and_full_debug_redaction() {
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

    // P1-4 regression: LocalOperator lease without non-empty lease_id is rejected!
    for bad_id in [None, Some("   ".to_owned())] {
        assert!(matches!(
            store.apply_control_lease(
                "lv-b",
                ControlLease {
                    holder: ControlLeaseHolder::LocalOperator,
                    lease_id: bad_id,
                    granted_at_ms: 1_000,
                    expires_at_ms: 5_000,
                },
            ),
            Err(LiveViewDomainError::InvalidFrameMetadata { .. })
        ));
    }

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

    // P1-3 regression: Debug formatting of KeyPress & ValidatedLiveViewInput NEVER leaks keystrokes or text!
    let prepared_text = store
        .prepare_input_action(
            "lv-b",
            LiveViewInputAction::TextInput {
                text: "hunter2_secret_password".into(),
            },
            2_000,
        )
        .expect("text input");
    let text_dbg = format!("{prepared_text:?}");
    assert!(!text_dbg.contains("hunter2"));

    let prepared_key = store
        .prepare_input_action(
            "lv-b",
            LiveViewInputAction::KeyPress {
                key: "SecretKeyName".into(),
                down: true,
            },
            2_050,
        )
        .expect("key press");
    let key_dbg = format!("{prepared_key:?}");
    assert!(!key_dbg.contains("SecretKeyName"));

    // P1-4 regression: Pause -> Resume clears operator lease so input requires reacquisition!
    store
        .set_session_status("lv-b", LiveViewSessionStatus::Paused)
        .expect("pause");
    store
        .set_session_status("lv-b", LiveViewSessionStatus::Streaming)
        .expect("resume");
    assert!(matches!(
        store.prepare_input_action("lv-b", LiveViewInputAction::Tap { x: 10.0, y: 10.0 }, 2_100),
        Err(LiveViewDomainError::ControlLeaseRequired { .. })
    ));

    // Re-acquire lease and verify clamping + NaN rejection + expiry.
    store
        .apply_control_lease(
            "lv-b",
            ControlLease {
                holder: ControlLeaseHolder::LocalOperator,
                lease_id: Some("lease-8".into()),
                granted_at_ms: 2_200,
                expires_at_ms: 5_000,
            },
        )
        .expect("lease 2");
    let clamped = store
        .prepare_input_action(
            "lv-b",
            LiveViewInputAction::Tap {
                x: -50.0,
                y: 9_999.0,
            },
            2_500,
        )
        .expect("clamped tap");
    assert!(clamped.was_clamped);
    assert_eq!(
        clamped.clamped_action,
        LiveViewInputAction::Tap { x: 0.0, y: 800.0 }
    );
    assert!(matches!(
        store.prepare_input_action(
            "lv-b",
            LiveViewInputAction::Tap {
                x: f64::NAN,
                y: 10.0
            },
            2_600
        ),
        Err(LiveViewDomainError::InvalidInputAction { .. })
    ));
    assert_eq!(
        store.prepare_input_action("lv-b", LiveViewInputAction::Tap { x: 10.0, y: 10.0 }, 5_000),
        Err(LiveViewDomainError::LeaseExpired {
            session_id: "lv-b".into()
        })
    );
}
