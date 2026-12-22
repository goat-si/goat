use super::*;

async fn check_live_transport_taint(text: String) {
    let srv = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            background_observe: true,
            ..Default::default()
        },
        true,
    );
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv.sock);
    let target = CommandTarget::with_epoch(DEVICE, 7);
    let old = adapter.observe(target.clone()).await.snapshot_id.unwrap();
    srv.state.live_input_busy.store(true, Ordering::SeqCst);
    let err = adapter
        .send_live_input(DEVICE, 7, crate::LiveInputEvent::Text { text })
        .await
        .unwrap_err();
    assert!(
        matches!(err, PhoneError::Transport(ref msg) if msg.contains("accessibility_busy")),
        "{err:?}"
    );
    assert!(adapter.is_tainted(DEVICE).await.unwrap());
    assert!(matches!(
        adapter.clear_taint(DEVICE, &old).await,
        Err(PhoneError::StaleSnapshot { .. })
    ));
    let next = || {
        adapter.send_live_input(
            DEVICE,
            7,
            crate::LiveInputEvent::Text {
                text: "next".into(),
            },
        )
    };
    assert!(matches!(
        next().await,
        Err(PhoneError::TaintedSession { .. })
    ));
    assert_eq!(srv.state.live_input_calls.lock().unwrap().len(), 1);
    let blocked = adapter
        .act(
            target.clone(),
            PhoneCommand::Button {
                button: "home".into(),
            },
        )
        .await;
    assert_eq!(blocked.error_code.as_deref(), Some("tainted_session"));
    assert!(srv.state.act_calls.lock().unwrap().is_empty());
    let fresh = adapter.observe(target).await.snapshot_id.unwrap();
    adapter.clear_taint(DEVICE, &fresh).await.unwrap();
    assert_eq!(next().await.unwrap(), ActionEffect::Done);
}

#[tokio::test]
async fn live_transport_taints_single_event() {
    check_live_transport_taint("single".into()).await;
}

#[tokio::test]
async fn live_busy_taints_unless_the_sidecar_proves_nothing_was_dispatched() {
    for (dispatched, tainted) in [(Some(false), false), (Some(true), true), (None, true)] {
        let srv = spawn_fake_sidecar(
            FakeCaps {
                fg_binding: true,
                dispatch_security_guard: true,
                background_observe: true,
                ..Default::default()
            },
            true,
        );
        let adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv.sock);
        adapter.observe(CommandTarget::with_epoch(DEVICE, 7)).await;
        srv.state.live_input_busy.store(true, Ordering::SeqCst);
        *srv.state.live_input_busy_dispatched.lock().unwrap() = dispatched;
        let err = adapter
            .send_live_input(DEVICE, 7, crate::LiveInputEvent::Text { text: "a".into() })
            .await
            .unwrap_err();
        assert_eq!(
            matches!(err, PhoneError::Busy { .. }),
            !tainted,
            "{dispatched:?}: {err:?}"
        );
        assert_eq!(
            adapter.is_tainted(DEVICE).await.unwrap(),
            tainted,
            "{dispatched:?}"
        );
    }
}

#[tokio::test]
async fn live_transport_taints_first_chunk() {
    check_live_transport_taint("x".repeat(crate::chunked_typing::MAX_UTF16_CHUNK_UNITS + 1)).await;
}

#[tokio::test]
async fn aborted_live_input_swipe_taints_live_generation_and_serializes_recovery() {
    let mut srv = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: false,
            atomic_swipe_secure_screening: true,
            background_observe: true,
        },
        true,
    );
    srv.state.block_touch_move.store(true, Ordering::SeqCst);
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv.sock);
    let target = CommandTarget::with_epoch(DEVICE, 7);

    let obs1 = adapter.observe(target.clone()).await;
    assert_eq!(obs1.verdict, CommandVerdict::Confirmed);
    assert_eq!(
        obs1.snapshot_id.as_ref().map(SnapshotId::as_str),
        Some("snap_0001")
    );

    let move_notified = srv.state.touch_move_notify.notified();
    let concurrent_snap: SnapshotId;
    {
        let swipe_fut = adapter.swipe_with_options(
            target.clone(),
            SwipeRequest {
                start_x: 200.0,
                start_y: 700.0,
                end_x: 200.0,
                end_y: 250.0,
                duration_ms: 300,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::None,
            },
        );
        tokio::pin!(swipe_fut);
        tokio::select! {
            _ = &mut swipe_fut => panic!("swipe unexpectedly completed while TouchMove was blocked"),
            _ = move_notified => {}
        }
        // Take a concurrent observation DURING the gesture BEFORE dropping swipe_fut.
        let obs_during = adapter.observe(target.clone()).await;
        assert_eq!(obs_during.verdict, CommandVerdict::Confirmed);
        concurrent_snap = obs_during.snapshot_id.unwrap();
        assert_eq!(concurrent_snap.as_str(), "snap_0002");
        // Now drop swipe_fut while armed!
    }

    assert!(
        adapter.is_tainted(DEVICE).await.unwrap(),
        "dropping in-flight swipe must taint synchronously"
    );
    // Retained channel guarantees zero lost-notification window even if Drop spawned early.
    let cancel_ev = tokio::time::timeout(Duration::from_secs(2), srv.touch_cancel_rx.recv())
        .await
        .expect("timed out waiting for RAII TouchCancel")
        .expect("touch_cancel channel closed");
    assert_eq!(cancel_ev["event"]["type"], json!("touchCancel"));
    srv.state.unblock_touch_move.notify_waiters();

    // Concurrent observation taken before cancellation MUST NOT clear taint!
    let stale_err = adapter
        .clear_taint(DEVICE, &concurrent_snap)
        .await
        .expect_err("pre-cancellation concurrent observation must not clear taint");
    assert!(
        matches!(stale_err, PhoneError::StaleSnapshot { .. }),
        "expected StaleSnapshot, got {stale_err:?}"
    );
    assert!(adapter.is_tainted(DEVICE).await.unwrap());

    // Fresh observation taken AFTER confirmed TouchCancel clears taint cleanly.
    let obs_after = adapter.observe(target).await;
    assert_eq!(obs_after.verdict, CommandVerdict::Confirmed);
    let post_snap = obs_after.snapshot_id.unwrap();
    adapter
        .clear_taint(DEVICE, &post_snap)
        .await
        .expect("post-release observation must clear taint");
    assert!(!adapter.is_tainted(DEVICE).await.unwrap());
}

#[tokio::test]
async fn unknown_touch_begin_attempts_cancel_and_retains_taint_until_release_confirmed() {
    let mut srv = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: false,
            atomic_swipe_secure_screening: true,
            background_observe: true,
        },
        true,
    );
    srv.state.touch_begin_unknown.store(true, Ordering::SeqCst);
    srv.state.touch_cancel_fail.store(true, Ordering::SeqCst);
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv.sock);
    let target = CommandTarget::with_epoch(DEVICE, 7);

    assert_eq!(
        adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let res = adapter
        .swipe_with_options(
            target.clone(),
            SwipeRequest {
                start_x: 200.0,
                start_y: 700.0,
                end_x: 200.0,
                end_y: 250.0,
                duration_ms: 200,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::None,
            },
        )
        .await;
    assert_eq!(res.verdict, CommandVerdict::Unverifiable);
    assert!(adapter.is_tainted(DEVICE).await.unwrap());

    // Ambiguous TouchBegin MUST attempt TouchCancel immediately.
    let first_cancel = tokio::time::timeout(Duration::from_secs(2), srv.touch_cancel_rx.recv())
        .await
        .expect("TouchBegin Unknown must attempt TouchCancel")
        .unwrap();
    assert_eq!(first_cancel["event"]["type"], json!("touchCancel"));

    // While TouchCancel continues to fail, clear_taint MUST retain taint even with a new snapshot.
    let obs_while_stuck = adapter.observe(target.clone()).await;
    let stuck_snap = obs_while_stuck.snapshot_id.unwrap();
    let retained_err = adapter
        .clear_taint(DEVICE, &stuck_snap)
        .await
        .expect_err("taint must remain when contact release cannot be confirmed");
    assert!(
        matches!(retained_err, PhoneError::TaintedSession { .. }),
        "expected TaintedSession while release unconfirmed, got {retained_err:?}"
    );
    assert!(adapter.is_tainted(DEVICE).await.unwrap());

    // Once TouchCancel succeeds, retry inside clear_taint confirms release, rejects pre-release
    // snapshot, and accepts a post-release observation.
    srv.state.touch_cancel_fail.store(false, Ordering::SeqCst);
    let pre_release_err = adapter
        .clear_taint(DEVICE, &stuck_snap)
        .await
        .expect_err("snapshot captured before release confirmation must be rejected");
    assert!(matches!(pre_release_err, PhoneError::StaleSnapshot { .. }));
    assert!(adapter.is_tainted(DEVICE).await.unwrap());

    let obs_post_release = adapter.observe(target).await;
    let post_snap = obs_post_release.snapshot_id.unwrap();
    adapter
        .clear_taint(DEVICE, &post_snap)
        .await
        .expect("post-release observation clears taint once release confirmed");
    assert!(!adapter.is_tainted(DEVICE).await.unwrap());
}

#[tokio::test]
async fn dispatch_security_guard_vs_same_bundle_lock_secure_and_custom_policy() {
    // 1) Sidecar with BOTH foregroundBinding + dispatchSecurityGuard skips redundant observes
    //    and preserves snapshot across consecutive taps & keys, while still running custom PolicyGuard.
    struct DenyPressKeyPolicy;
    impl PolicyGuard for DenyPressKeyPolicy {
        fn profile_name(&self) -> &str {
            "deny_press_key_test"
        }
        fn evaluate(&self, ctx: &PolicyContext) -> PolicyDecision {
            if ctx.method == "phone.pressKey" {
                return PolicyDecision::Deny {
                    code: "custom_policy_denied".to_owned(),
                    reason: "pressKey blocked by custom host policy".to_owned(),
                };
            }
            PolicyDecision::Allow
        }
    }

    let srv_fast = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            atomic_swipe_secure_screening: true,
            background_observe: true,
        },
        true,
    );
    let fast_adapter = Goat2PhoneAdapter::new(Goat2PhoneConfig {
        sidecar: crate::SidecarConfig::attach_socket(&srv_fast.sock),
        policy_guard: Some(Arc::new(DenyPressKeyPolicy)),
        ..Goat2PhoneConfig::default()
    });
    let target = CommandTarget::with_epoch(DEVICE, 7);

    let obs = fast_adapter.observe(target.clone()).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);
    assert_eq!(
        obs.snapshot_id.as_ref().map(SnapshotId::as_str),
        Some("snap_0001")
    );
    for _ in 0..4 {
        let tap = fast_adapter
            .act(
                target.clone(),
                PhoneCommand::Tap {
                    ref_id: "@e1".to_owned(),
                    snapshot_id: None,
                },
            )
            .await;
        assert_eq!(tap.verdict, CommandVerdict::Confirmed);
    }
    assert_eq!(srv_fast.state.observe_calls.lock().unwrap().len(), 1);
    assert_eq!(srv_fast.state.act_calls.lock().unwrap().len(), 4);
    assert!(
        srv_fast
            .state
            .act_calls
            .lock()
            .unwrap()
            .iter()
            .all(|a| a["expectedForegroundBundle"] == json!("com.example.shop"))
    );

    // Custom PolicyGuard still blocks pressKey on the same bundle without hitting the wire.
    let custom_denied = fast_adapter
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(custom_denied.verdict, CommandVerdict::Refused);
    assert_eq!(
        custom_denied.error_code.as_deref(),
        Some("custom_policy_denied")
    );
    assert!(custom_denied.nothing_sent);
    assert_eq!(srv_fast.state.act_calls.lock().unwrap().len(), 4);

    // 2) Sidecar with foregroundBinding: true ONLY (dispatchSecurityGuard: false):
    //    MUST still catch same-bundle transitions to locked or secureScreenDetected before act!
    let srv_fg_only = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: false,
            atomic_swipe: false,
            atomic_swipe_secure_screening: false,
            background_observe: true,
        },
        true,
    );
    let fg_only = Goat2PhoneAdapter::with_sidecar_socket(&srv_fg_only.sock);
    assert_eq!(
        fg_only.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );

    // Same bundle ("com.example.shop"), but phone locks!
    srv_fg_only.state.locked.store(true, Ordering::SeqCst);
    let locked_act = fg_only
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(locked_act.verdict, CommandVerdict::Refused);
    assert_eq!(locked_act.error_code.as_deref(), Some("device_locked"));
    assert!(locked_act.nothing_sent);
    assert!(srv_fg_only.state.act_calls.lock().unwrap().is_empty());

    // Unlock, then same bundle presents a secure screen!
    srv_fg_only.state.locked.store(false, Ordering::SeqCst);
    srv_fg_only
        .state
        .secure_screen
        .store(true, Ordering::SeqCst);
    let sec_act = fg_only
        .act(
            target,
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(sec_act.verdict, CommandVerdict::Refused);
    assert_eq!(
        sec_act.error_code.as_deref(),
        Some("secure_screen_detected")
    );
    assert!(sec_act.nothing_sent);
    assert!(srv_fg_only.state.act_calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn background_observe_negotiation_and_legacy_desync_fail_closed() {
    let target = CommandTarget::with_epoch(DEVICE, 7);

    // 1) Sidecar advertising capabilities.backgroundObserve: true preserves snapshotId & cover tree.
    let srv_bg = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: false,
            dispatch_security_guard: false,
            atomic_swipe: false,
            atomic_swipe_secure_screening: false,
            background_observe: true,
        },
        true,
    );
    let adapter_bg = Goat2PhoneAdapter::with_sidecar_socket(&srv_bg.sock);
    let obs = adapter_bg.observe(target.clone()).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);
    assert_eq!(
        obs.snapshot_id.as_ref().map(SnapshotId::as_str),
        Some("snap_0001")
    );
    for _ in 0..3 {
        let tap = adapter_bg
            .act(
                target.clone(),
                PhoneCommand::Tap {
                    ref_id: "@e1".to_owned(),
                    snapshot_id: None,
                },
            )
            .await;
        assert_eq!(
            tap.verdict,
            CommandVerdict::Confirmed,
            "backgroundObserve: true must preserve snap_0001: {tap:?}"
        );
    }
    assert_eq!(
        adapter_bg
            .cached_snapshot_id(DEVICE)
            .as_ref()
            .map(SnapshotId::as_str),
        Some("snap_0001")
    );
    let probes = srv_bg.state.observe_calls.lock().unwrap().clone();
    assert!(
        probes[1..]
            .iter()
            .all(|p| p.get("background").and_then(Value::as_bool) == Some(true))
    );

    // Legacy foreground drift refuses AND blind retry without re-observe STILL refuses.
    *srv_bg.state.live_bundle.lock().unwrap() = Some("com.example.other".to_owned());
    let drifted = adapter_bg
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(drifted.verdict, CommandVerdict::Refused);
    assert_eq!(drifted.error_code.as_deref(), Some("foreground_changed"));
    let blind_retry = adapter_bg
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(blind_retry.verdict, CommandVerdict::Refused);
    assert_eq!(
        blind_retry.error_code.as_deref(),
        Some("foreground_changed")
    );

    // 2) True legacy sidecar (backgroundObserve: false AND ignores `background: true`, advancing
    //    its interactive ring to snap_0002): the host keeps the snapshot the caller saw (it cannot
    //    tell this daemon from one that honored the flag without advertising it) and the daemon,
    //    which checks every snapshot ID it receives, refuses the one it no longer holds.
    let srv_legacy = spawn_fake_sidecar(FakeCaps::default(), false);
    let adapter_legacy = Goat2PhoneAdapter::with_sidecar_socket(&srv_legacy.sock);
    let legacy_obs = adapter_legacy.observe(target.clone()).await;
    assert_eq!(legacy_obs.verdict, CommandVerdict::Confirmed);
    let snap1 = legacy_obs.snapshot_id.unwrap();
    assert_eq!(snap1.as_str(), "snap_0001");

    // Pre-key probe advances the legacy daemon ring to snap_0002; the host still holds snap_0001.
    let key = adapter_legacy
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(key.verdict, CommandVerdict::Confirmed);
    assert_eq!(
        adapter_legacy.cached_snapshot_id(DEVICE).as_ref(),
        Some(&snap1),
        "a foreground probe never replaces the snapshot the caller saw"
    );
    // A cover recheck reads that snapshot's own tree, as with a negotiated sidecar.
    let recheck = adapter_legacy.recheck_covered_ref_tap(
        DEVICE,
        "@e1",
        Some(&snap1),
        &json!({ "reason": "target center point is obscured by an overlapping UI element" }),
    );
    assert!(matches!(recheck, CoverRecheck::Clear { .. }), "{recheck:?}");
    let next_tap = adapter_legacy
        .act(
            target,
            PhoneCommand::Tap {
                ref_id: "@e1".to_owned(),
                snapshot_id: None,
            },
        )
        .await;
    assert_eq!(next_tap.verdict, CommandVerdict::Refused);
    assert_eq!(
        next_tap.error_code.as_deref(),
        Some("stale_snapshot"),
        "the daemon refuses the snapshot its ring no longer holds: {next_tap:?}"
    );
    assert!(next_tap.nothing_sent);
    let acts = srv_legacy.state.act_calls.lock().unwrap().clone();
    let taps: Vec<_> = acts
        .iter()
        .filter(|a| a["command"]["type"] == "tap")
        .map(|a| a["command"]["snapshotId"].clone())
        .collect();
    assert_eq!(taps, [json!("snap_0001")]);
}

/// agent-iphone up to v0.1.0-alpha.13 advertised no capabilities (no `status` method, a bare
/// `ping`), and the pinned v0.1.0-alpha.14 still does not advertise `backgroundObserve`; both
/// honor `background: true`: the probe answers with its own snapshot ID and leaves
/// the interactive one alone. Clearing the caller's snapshot after that probe refused every ref
/// tap and fill as `stale_snapshot`, even right after a fresh observe. The caller's snapshot stays
/// bound and the daemon, which checks every snapshot ID it receives, decides whether it is stale.
#[tokio::test]
async fn unadvertised_sidecar_honoring_background_probe_keeps_ref_taps_and_fills_working() {
    let target = CommandTarget::with_epoch(DEVICE, 7);
    let srv = spawn_fake_sidecar(FakeCaps::default(), true);
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv.sock);
    for round in 1..=2 {
        let obs = adapter.observe(target.clone()).await;
        assert_eq!(obs.verdict, CommandVerdict::Confirmed);
        let snap = obs.snapshot_id.expect("observe snapshot");
        assert_eq!(snap.as_str(), format!("snap_{round:04}"));
        let tap = adapter
            .act(
                target.clone(),
                PhoneCommand::Tap {
                    ref_id: "@e1".to_owned(),
                    snapshot_id: None,
                },
            )
            .await;
        assert_eq!(
            tap.verdict,
            CommandVerdict::Confirmed,
            "round {round}: {tap:?}"
        );
        let fill = adapter
            .act(
                target.clone(),
                PhoneCommand::Fill {
                    ref_id: "@e1".to_owned(),
                    text: "hello".to_owned(),
                    snapshot_id: None,
                },
            )
            .await;
        assert_eq!(
            fill.verdict,
            CommandVerdict::Confirmed,
            "round {round}: {fill:?}"
        );
        assert_eq!(
            adapter
                .cached_snapshot_id(DEVICE)
                .as_ref()
                .map(SnapshotId::as_str),
            Some(snap.as_str())
        );
    }
    let acts = srv.state.act_calls.lock().unwrap().clone();
    let sent: Vec<_> = acts
        .iter()
        .map(|a| {
            (
                a["command"]["type"].as_str().unwrap_or("").to_owned(),
                a["command"]["snapshotId"].as_str().unwrap_or("").to_owned(),
            )
        })
        .collect();
    assert_eq!(
        sent,
        [
            ("tap", "snap_0001"),
            ("fill", "snap_0001"),
            ("tap", "snap_0002"),
            ("fill", "snap_0002"),
        ]
        .map(|(t, s)| (t.to_owned(), s.to_owned()))
    );
    let probes = srv.state.observe_calls.lock().unwrap().clone();
    assert!(
        probes
            .iter()
            .filter(|p| p.get("background").and_then(Value::as_bool) == Some(true))
            .count()
            >= 4,
        "every mutation ran a background foreground probe: {probes:?}"
    );
}

#[tokio::test]
async fn capability_cache_invalidates_on_sidecar_replacement_downgrade_and_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("replaceable.sock");
    let target = CommandTarget::with_epoch(DEVICE, 7);

    // 1) Start binding-capable daemon -> strict adapter succeeds.
    let srv1 = spawn_fake_sidecar_at(
        sock.clone(),
        None,
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            atomic_swipe_secure_screening: true,
            background_observe: true,
        },
        true,
    );
    let strict =
        Goat2PhoneAdapter::with_sidecar_socket(&sock).with_require_device_foreground_binding(true);
    assert_eq!(
        strict.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let ok1 = strict
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(ok1.verdict, CommandVerdict::Confirmed);
    assert_eq!(srv1.state.act_calls.lock().unwrap().len(), 1);

    // 2) Replace daemon at the same socket path with a legacy daemon (DOWNGRADE: fg_binding=false).
    drop(srv1);
    let _ = std::fs::remove_file(&sock);
    let srv2 = spawn_fake_sidecar_at(sock.clone(), None, FakeCaps::default(), true);

    let downgraded = strict
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(downgraded.verdict, CommandVerdict::Refused);
    assert_eq!(
        downgraded.error_code.as_deref(),
        Some("foreground_binding_unsupported"),
        "downgraded sidecar replacement must invalidate cached foregroundBinding capability"
    );
    assert!(downgraded.nothing_sent);
    assert!(srv2.state.act_calls.lock().unwrap().is_empty());

    // 3) Replace daemon again with a binding-capable daemon (UPGRADE: fg_binding=true).
    drop(srv2);
    let _ = std::fs::remove_file(&sock);
    let srv3 = spawn_fake_sidecar_at(
        sock.clone(),
        None,
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            atomic_swipe_secure_screening: true,
            background_observe: true,
        },
        true,
    );

    let upgraded = strict
        .act(
            target,
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(
        upgraded.verdict,
        CommandVerdict::Confirmed,
        "upgraded sidecar replacement must invalidate cached false capability: {upgraded:?}"
    );
    assert_eq!(srv3.state.act_calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn swipe_crossing_secure_box_and_unimplemented_nondefault_swipe_fail_closed() {
    let target = CommandTarget::with_epoch(DEVICE, 7);

    // 1) Swipe whose start (20, 70) and end (220, 70) are both OUTSIDE secure box (50..170, 50..90)
    //    but whose segment crosses the secure box MUST be refused on atomic, paced, and flick paths.
    let srv_atomic = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            atomic_swipe_secure_screening: true,
            background_observe: true,
        },
        true,
    );
    srv_atomic
        .state
        .include_secure_box
        .store(true, Ordering::SeqCst);
    let atomic_adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv_atomic.sock);
    assert_eq!(
        atomic_adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );

    for (motion, edge) in [
        (SwipeMotion::Place, DigitizerEdge::Bottom),
        (SwipeMotion::Flick, DigitizerEdge::None),
    ] {
        let crossing = atomic_adapter
            .swipe_with_options(
                target.clone(),
                SwipeRequest {
                    start_x: 20.0,
                    start_y: 70.0,
                    end_x: 220.0,
                    end_y: 70.0,
                    duration_ms: 200,
                    motion,
                    edge,
                },
            )
            .await;
        assert_eq!(crossing.verdict, CommandVerdict::Refused);
        assert_eq!(crossing.error_code.as_deref(), Some("policy_denied"));
        assert!(crossing.nothing_sent);
    }
    assert!(srv_atomic.state.act_calls.lock().unwrap().is_empty());

    // Paced fallback path also blocks crossing gestures before TouchBegin.
    let srv_paced = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: false,
            atomic_swipe_secure_screening: true,
            background_observe: true,
        },
        true,
    );
    srv_paced
        .state
        .include_secure_box
        .store(true, Ordering::SeqCst);
    let paced_adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv_paced.sock);
    assert_eq!(
        paced_adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let paced_crossing = paced_adapter
        .swipe_with_options(
            target.clone(),
            SwipeRequest {
                start_x: 20.0,
                start_y: 70.0,
                end_x: 220.0,
                end_y: 70.0,
                duration_ms: 200,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::None,
            },
        )
        .await;
    assert_eq!(paced_crossing.verdict, CommandVerdict::Refused);
    assert_eq!(paced_crossing.error_code.as_deref(), Some("policy_denied"));
    assert!(paced_crossing.nothing_sent);
    assert!(srv_paced.state.live_input_calls.lock().unwrap().is_empty());

    // 2) Legacy sidecar without atomicSwipeMotionEdge where live_input is unimplemented MUST
    //    refuse Place/edge honestly (`unimplemented`) instead of silently dropping motion/edge.
    let srv_unimpl = spawn_fake_sidecar(FakeCaps::default(), true);
    srv_unimpl
        .state
        .live_input_unimplemented
        .store(true, Ordering::SeqCst);
    let unimpl_adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv_unimpl.sock);
    assert_eq!(
        unimpl_adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let refused = unimpl_adapter
        .swipe_with_options(
            target,
            SwipeRequest {
                start_x: 200.0,
                start_y: 700.0,
                end_x: 200.0,
                end_y: 250.0,
                duration_ms: 200,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::Bottom,
            },
        )
        .await;
    assert_eq!(refused.verdict, CommandVerdict::Refused);
    assert_eq!(refused.error_code.as_deref(), Some("unimplemented"));
    assert!(refused.nothing_sent);
    assert!(
        srv_unimpl.state.act_calls.lock().unwrap().is_empty(),
        "unsupported Place/edge must not silently fall back to legacy act(swipe)"
    );
}
