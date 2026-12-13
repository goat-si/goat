use super::*;

#[tokio::test]
async fn held_observe_across_release_untainted_begin_window_and_overlapping_clear_protection() {
    let target = CommandTarget::with_epoch(DEVICE, 7);

    // 1) R2-P1-4 + R2-P1-5: Ambiguous TouchBegin installs pending-release taint BEFORE awaiting
    //    TouchCancel (zero untainted interval), AND an observe() started BEFORE TouchCancel
    //    completes whose response arrives AFTER release MUST NOT clear taint!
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
    srv.state.block_touch_cancel.store(true, Ordering::SeqCst);
    let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&srv.sock));
    assert_eq!(
        adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );

    let swipe_adapter = Arc::clone(&adapter);
    let swipe_target = target.clone();
    let swipe_task = tokio::spawn(async move {
        swipe_adapter
            .swipe_with_options(
                swipe_target,
                SwipeRequest {
                    start_x: 200.0,
                    start_y: 700.0,
                    end_x: 200.0,
                    end_y: 250.0,
                    duration_ms: 120,
                    motion: SwipeMotion::Place,
                    edge: DigitizerEdge::None,
                },
            )
            .await
    });

    // Wait until TouchCancel is actively in flight on the fake sidecar.
    tokio::time::timeout(Duration::from_secs(2), srv.touch_cancel_entered_rx.recv())
        .await
        .expect("timed out waiting for TouchCancel entry")
        .unwrap();

    // While TouchCancel is still in flight, session MUST ALREADY be tainted (zero untainted window),
    // and any concurrent mutating act is serialized behind the lock and refused tainted_session!
    assert!(adapter.is_tainted(DEVICE).await.unwrap());
    let act_adapter = Arc::clone(&adapter);
    let act_target = target.clone();
    let concurrent_act_task = tokio::spawn(async move {
        act_adapter
            .act(
                act_target,
                PhoneCommand::PressKey {
                    key: "Return".to_owned(),
                },
            )
            .await
    });
    tokio::task::yield_now().await;
    assert!(
        srv.state.act_calls.lock().unwrap().is_empty(),
        "concurrent act must never dispatch while TouchCancel is in flight"
    );

    // Start an observe() BEFORE TouchCancel finishes and hold its response across release.
    srv.state
        .hold_next_interactive_observe
        .store(true, Ordering::SeqCst);
    let obs_adapter = Arc::clone(&adapter);
    let obs_target = target.clone();
    let held_obs_task = tokio::spawn(async move { obs_adapter.observe(obs_target).await });
    tokio::time::timeout(Duration::from_secs(2), srv.observe_held_rx.recv())
        .await
        .expect("timed out waiting for held observe")
        .unwrap();

    // Now unblock TouchCancel and let the ambiguous swipe and serialized concurrent act finish!
    srv.state.block_touch_cancel.store(false, Ordering::SeqCst);
    srv.state.unblock_touch_cancel.notify_waiters();
    let swipe_res = swipe_task.await.unwrap();
    assert_eq!(swipe_res.verdict, CommandVerdict::Unverifiable);
    let concurrent_act = concurrent_act_task.await.unwrap();
    assert_eq!(concurrent_act.verdict, CommandVerdict::Refused);
    assert_eq!(
        concurrent_act.error_code.as_deref(),
        Some("tainted_session")
    );
    assert!(concurrent_act.nothing_sent);
    assert!(srv.state.act_calls.lock().unwrap().is_empty());

    // Now let the held observe() response arrive AFTER release completed!
    srv.state.release_held_observe.notify_waiters();
    let held_obs = held_obs_task.await.unwrap();
    assert_eq!(held_obs.verdict, CommandVerdict::Confirmed);
    let held_snap = held_obs.snapshot_id.unwrap();

    // Held observe started BEFORE release MUST be rejected with StaleSnapshot!
    let stale_err = adapter
        .clear_taint(DEVICE, &held_snap)
        .await
        .expect_err("observation started before TouchCancel completion must not clear taint");
    assert!(
        matches!(stale_err, PhoneError::StaleSnapshot { .. }),
        "expected StaleSnapshot for held pre-release observe, got {stale_err:?}"
    );
    assert!(adapter.is_tainted(DEVICE).await.unwrap());

    // 2) R3-P1-1: A newer taint with pending_release: None MUST NOT discard an older unconfirmed
    //    contact release!
    let mut srv2 = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: false,
            atomic_swipe_secure_screening: true,
            background_observe: true,
        },
        true,
    );
    srv2.state.touch_cancel_fail.store(true, Ordering::SeqCst);
    let adapter2 = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&srv2.sock));
    assert_eq!(
        adapter2.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let (_tx1, rx1) = tokio::sync::watch::channel(Some(Err(())));
    adapter2.mark_adapter_tainted_with_release(
        DEVICE,
        Some(crate::adapter::PendingContactRelease {
            status: rx1,
            control_epoch: 7,
            contact_id: 1,
            expected_fg: Some("com.example.shop".to_owned()),
            expected_peer: None,
            use_sidecar: true,
        }),
    );
    // Newer taint without its own release (e.g., an in-flight act returning Unknown) MUST preserve
    // the outstanding pending release!
    adapter2.mark_adapter_tainted_with_release(DEVICE, None);

    let obs_after_merge = adapter2.observe(target.clone()).await;
    let snap_after_merge = obs_after_merge.snapshot_id.unwrap();
    let preserved_err = adapter2
        .clear_taint(DEVICE, &snap_after_merge)
        .await
        .expect_err("newer taint without release must preserve older unconfirmed release");
    assert!(matches!(preserved_err, PhoneError::TaintedSession { .. }));
    assert!(adapter2.is_tainted(DEVICE).await.unwrap());

    // 3) R3-P1-2: Two concurrent clear_taint calls serialize release retries via per-device lock:
    //    only ONE TouchCancel retry enters at a time (never a duplicate late cancel).
    srv2.state.touch_cancel_fail.store(false, Ordering::SeqCst);
    srv2.state.block_touch_cancel.store(true, Ordering::SeqCst);
    // Drain prior cancel notifications from step 2.
    while srv2.touch_cancel_entered_rx.try_recv().is_ok() {}
    while srv2.touch_cancel_rx.try_recv().is_ok() {}

    let c1_adapter = Arc::clone(&adapter2);
    let c2_adapter = Arc::clone(&adapter2);
    let s1 = snap_after_merge.clone();
    let s2 = snap_after_merge.clone();
    let c1 = tokio::spawn(async move { c1_adapter.clear_taint(DEVICE, &s1).await });
    let c2 = tokio::spawn(async move { c2_adapter.clear_taint(DEVICE, &s2).await });

    // Wait for the first clear_taint's TouchCancel to enter the fake sidecar.
    tokio::time::timeout(Duration::from_secs(2), srv2.touch_cancel_entered_rx.recv())
        .await
        .expect("first clear_taint should issue TouchCancel")
        .unwrap();
    tokio::task::yield_now().await;
    // Second concurrent clear_taint MUST be queued on device_recovery_lock (no second TouchCancel).
    assert!(
        srv2.touch_cancel_entered_rx.try_recv().is_err(),
        "concurrent clear_taint must not send a second parallel TouchCancel"
    );

    srv2.state.block_touch_cancel.store(false, Ordering::SeqCst);
    srv2.state.unblock_touch_cancel.notify_waiters();
    let _ = c1.await.unwrap();
    let _ = c2.await.unwrap();
    // Exactly 1 TouchCancel retry was issued across both concurrent clear_taint calls!
    assert!(srv2.touch_cancel_rx.try_recv().is_ok());
    assert!(
        srv2.touch_cancel_rx.try_recv().is_err(),
        "second clear_taint must not issue a redundant late TouchCancel after first confirmed release"
    );

    // Fresh post-release observe clears taint cleanly.
    let final_obs = adapter2.observe(target).await;
    adapter2
        .clear_taint(DEVICE, &final_obs.snapshot_id.unwrap())
        .await
        .expect("fresh post-release observation clears taint");
    assert!(!adapter2.is_tainted(DEVICE).await.unwrap());
}

#[tokio::test]
async fn mid_probe_daemon_replacement_fails_closed_without_inheriting_old_caps() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("mid-probe.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let sock_for_srv = sock.clone();

    // First listener accepts "status", replaces the socket file on disk with a brand-new
    // legacy listener BEFORE replying `{ foregroundBinding: true }`, simulating a mid-probe swap.
    let swap_done = Arc::new(Notify::new());
    let swap_done_srv = Arc::clone(&swap_done);
    let legacy_acts = Arc::new(Mutex::new(Vec::<Value>::new()));
    let legacy_acts_srv = Arc::clone(&legacy_acts);

    let srv_task = tokio::spawn(async move {
        if let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) > 0 {
                let req: Value = serde_json::from_str(line.trim()).unwrap();
                let id = req["id"].clone();
                // Replace the socket inode BEFORE replying with the old daemon's capabilities!
                drop(listener);
                let _ = std::fs::remove_file(&sock_for_srv);
                let legacy_listener = UnixListener::bind(&sock_for_srv).unwrap();
                let acts_ref = Arc::clone(&legacy_acts_srv);
                tokio::spawn(async move {
                    while let Ok((s, _)) = legacy_listener.accept().await {
                        let (rh, mut wh) = s.into_split();
                        let mut r = BufReader::new(rh);
                        let mut l = String::new();
                        if r.read_line(&mut l).await.unwrap_or(0) == 0 {
                            continue;
                        }
                        let rq: Value = serde_json::from_str(l.trim()).unwrap();
                        let rid = rq["id"].clone();
                        let resp = match rq["method"].as_str().unwrap_or("") {
                            "status" => json!({
                                "id": rid,
                                "ok": true,
                                "result": { "status": "ready", "capabilities": { "foregroundBinding": false } }
                            }),
                            "act" => {
                                acts_ref.lock().unwrap().push(rq["params"].clone());
                                json!({ "id": rid, "ok": true, "result": { "verdict": "confirmed", "effect": "done", "snapshotId": null, "errorCode": null, "nothingSent": false, "detail": {} } })
                            }
                            _ => {
                                json!({ "id": rid, "ok": false, "error": { "code": "method_not_found", "message": "unknown" } })
                            }
                        };
                        let mut b = serde_json::to_vec(&resp).unwrap();
                        b.push(b'\n');
                        let _ = wh.write_all(&b).await;
                    }
                });
                swap_done_srv.notify_waiters();
                let old_reply = json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "status": "ready",
                        "capabilities": {
                            "foregroundBinding": true,
                            "dispatchSecurityGuard": true
                        }
                    }
                });
                let mut out = serde_json::to_vec(&old_reply).unwrap();
                out.push(b'\n');
                let _ = write_half.write_all(&out).await;
                let _ = write_half.flush().await;
            }
        }
    });

    let strict =
        Goat2PhoneAdapter::with_sidecar_socket(&sock).with_require_device_foreground_binding(true);
    let target = CommandTarget::with_epoch(DEVICE, 7);
    let res = strict
        .act(
            target,
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(res.verdict, CommandVerdict::Refused);
    assert_eq!(
        res.error_code.as_deref(),
        Some("foreground_binding_unsupported"),
        "mid-probe daemon swap must fail closed instead of attaching old capabilities to replacement"
    );
    assert!(res.nothing_sent);
    assert!(legacy_acts.lock().unwrap().is_empty());
    srv_task.abort();
}

#[tokio::test]
async fn swipe_rechecks_newly_appeared_secure_box_and_first_legacy_tap_fails_closed() {
    let target = CommandTarget::with_epoch(DEVICE, 7);

    // 1) R2-P1-6: Initial observe() has NO secure boxes. Before atomic Place and default Flick
    //    swipes (dispatchSecurityGuard: false), a password box appears in the same app. The fresh
    //    probe discovers it and act(Swipe) MUST refuse with policy_denied (0 act RPCs).
    let srv_box = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            atomic_swipe_secure_screening: false,
            background_observe: true,
        },
        true,
    );
    let box_adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv_box.sock);
    assert_eq!(
        box_adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );

    // Secure box appears after caller's last observe(), inside the same app.
    srv_box
        .state
        .include_secure_box
        .store(true, Ordering::SeqCst);

    for (motion, edge) in [
        (SwipeMotion::Place, DigitizerEdge::Bottom),
        (SwipeMotion::Flick, DigitizerEdge::None),
    ] {
        let refused = box_adapter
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
        assert_eq!(refused.verdict, CommandVerdict::Refused);
        assert_eq!(
            refused.error_code.as_deref(),
            Some("policy_denied"),
            "fresh probe discovering a new secure box must block crossing {motion:?} swipe before act"
        );
        assert!(refused.nothing_sent);
    }
    assert!(srv_box.state.act_calls.lock().unwrap().is_empty());

    // 2) R2-P2-1: Tap as the FIRST action after observe() on a true legacy daemon
    //    (backgroundObserve: false, ignores background: true and advances ring to snap_0002)
    //    fails closed with stale_snapshot: the host sends the snapshot the caller saw and the
    //    daemon refuses it before any input.
    let srv_legacy = spawn_fake_sidecar(FakeCaps::default(), false);
    let legacy_adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv_legacy.sock);
    let obs = legacy_adapter.observe(target.clone()).await;
    assert_eq!(obs.verdict, CommandVerdict::Confirmed);
    assert_eq!(
        obs.snapshot_id.as_ref().map(SnapshotId::as_str),
        Some("snap_0001")
    );
    let first_tap = legacy_adapter
        .act(
            target.clone(),
            PhoneCommand::Tap {
                ref_id: "@e1".to_owned(),
                snapshot_id: None,
            },
        )
        .await;
    assert_eq!(first_tap.verdict, CommandVerdict::Refused);
    assert_eq!(
        first_tap.error_code.as_deref(),
        Some("stale_snapshot"),
        "first tap after unnegotiated legacy probe advances ring must fail closed"
    );
    assert!(first_tap.nothing_sent);
    let acts = srv_legacy.state.act_calls.lock().unwrap().clone();
    assert_eq!(acts.len(), 1, "{acts:?}");
    assert_eq!(acts[0]["command"]["snapshotId"], json!("snap_0001"));

    // 3) R2-P2-2: Fast-path sidecar (foregroundBinding + dispatchSecurityGuard) enforces same-bundle
    //    lock & secure-screen transitions at dispatch!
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
    let fast_adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv_fast.sock);
    assert_eq!(
        fast_adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    srv_fast.state.locked.store(true, Ordering::SeqCst);
    let locked_at_dispatch = fast_adapter
        .act(
            target.clone(),
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(locked_at_dispatch.verdict, CommandVerdict::Refused);
    assert_eq!(
        locked_at_dispatch.error_code.as_deref(),
        Some("device_locked")
    );
    assert!(locked_at_dispatch.nothing_sent);

    srv_fast.state.locked.store(false, Ordering::SeqCst);
    srv_fast.state.secure_screen.store(true, Ordering::SeqCst);
    let secure_at_dispatch = fast_adapter
        .act(
            target,
            PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
        )
        .await;
    assert_eq!(secure_at_dispatch.verdict, CommandVerdict::Refused);
    assert_eq!(
        secure_at_dispatch.error_code.as_deref(),
        Some("secure_screen_detected")
    );
    assert!(secure_at_dispatch.nothing_sent);
}

#[tokio::test]
async fn dispatch_socket_verifies_peer_identity_before_writing_and_blocks_post_probe_swap() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("bound-dispatch.sock");
    let target = CommandTarget::with_epoch(DEVICE, 7);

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
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    assert_eq!(
        adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    // Probe and capture srv1's verified peer identity.
    let (_, srv1_peer) = adapter.sidecar_capabilities_with_peer().await;
    let srv1_peer = srv1_peer.expect("verified capability probe must yield peer identity");

    // Replace socket at the same path with a legacy daemon AFTER verification and BEFORE dispatch.
    drop(srv1);
    let _ = std::fs::remove_file(&sock);
    let srv2 = spawn_fake_sidecar_at(sock.clone(), None, FakeCaps::default(), true);

    let err = adapter
        .sidecar_transport()
        .act_with_foreground_bound(
            &target,
            &PhoneCommand::PressKey {
                key: "Return".to_owned(),
            },
            Some("com.example.shop"),
            Some(srv1_peer),
        )
        .await
        .expect_err("bound dispatch must refuse before writing when socket identity changed");
    assert!(
        matches!(err, PhoneError::ControlLocked(_)),
        "expected ControlLocked before writing to replacement daemon, got {err:?}"
    );
    assert!(
        srv2.state.act_calls.lock().unwrap().is_empty(),
        "replacement daemon must not receive a single written byte when expected_peer mismatches"
    );
}

#[tokio::test]
async fn paced_move_rechecks_newly_appeared_secure_box_and_fast_path_live_input_enforces_lock() {
    let target = CommandTarget::with_epoch(DEVICE, 7);

    // 1) R3-P1-4: Without atomicSwipeSecureScreening, a secure box appearing after the 1st
    //    TouchMove on a crossing trajectory MUST be detected by the 2nd TouchMove's live probe
    //    and abort BEFORE sending the 2nd TouchMove!
    let srv_box = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: false,
            atomic_swipe_secure_screening: false,
            background_observe: true,
        },
        true,
    );
    srv_box
        .state
        .secure_box_after_n_moves
        .store(1, Ordering::SeqCst);
    let adapter_box = Goat2PhoneAdapter::with_sidecar_socket(&srv_box.sock);
    assert_eq!(
        adapter_box.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let aborted = adapter_box
        .swipe_with_options(
            target.clone(),
            SwipeRequest {
                start_x: 20.0,
                start_y: 70.0,
                end_x: 220.0,
                end_y: 70.0,
                duration_ms: 120,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::None,
            },
        )
        .await;
    assert_eq!(aborted.verdict, CommandVerdict::Unverifiable);
    assert!(adapter_box.is_tainted(DEVICE).await.unwrap());
    let live_box = srv_box.state.live_input_calls.lock().unwrap().clone();
    assert_eq!(
        live_box
            .iter()
            .filter(|e| e["event"]["type"] == "touchMove")
            .count(),
        1,
        "2nd TouchMove must not be sent after live probe detects a newly appeared secure box: {live_box:?}"
    );
    assert!(live_box.iter().any(|e| e["event"]["type"] == "touchCancel"));

    // 2) Fast-path live_input (fg_binding + dispatchSecurityGuard + atomicSwipeSecureScreening):
    //    same-bundle lock after 1st TouchMove is enforced by the sidecar's live_input handler at
    //    dispatch, aborting the gesture, cancelling touch, and tainting!
    let srv_fast = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: false,
            atomic_swipe_secure_screening: true,
            background_observe: true,
        },
        true,
    );
    srv_fast.state.lock_after_n_moves.store(1, Ordering::SeqCst);
    let adapter_fast = Goat2PhoneAdapter::with_sidecar_socket(&srv_fast.sock);
    assert_eq!(
        adapter_fast.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    let fast_aborted = adapter_fast
        .swipe_with_options(
            target,
            SwipeRequest {
                start_x: 200.0,
                start_y: 700.0,
                end_x: 200.0,
                end_y: 250.0,
                duration_ms: 120,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::None,
            },
        )
        .await;
    assert_eq!(fast_aborted.verdict, CommandVerdict::Unverifiable);
    assert!(adapter_fast.is_tainted(DEVICE).await.unwrap());
    let live_fast = srv_fast.state.live_input_calls.lock().unwrap().clone();
    assert!(
        live_fast
            .iter()
            .any(|e| e["event"]["type"] == "touchCancel"),
        "fast-path live_input lock refusal must cancel touch: {live_fast:?}"
    );
}

#[tokio::test]
async fn r4_batch_swipe_screening_local_batch_lock_and_bound_touch_cancel() {
    use crate::BatchActionRequest;
    let target = CommandTarget::with_epoch(DEVICE, 7);

    // 1) R4-P1-1: Local in-process batch respects per-device recovery lock & adapter taint.
    let (local_adapter, _driver) = Goat2PhoneAdapter::with_mock_default();
    let local_id = local_adapter.default_device_id().await.unwrap();
    let lease = local_adapter.claim_control(&local_id, "op").await.unwrap();
    let (_tx_l, rx_l) = tokio::sync::watch::channel(Some(Err(())));
    local_adapter.mark_adapter_tainted_with_release(
        &local_id,
        Some(crate::adapter::PendingContactRelease {
            status: rx_l,
            control_epoch: lease.control_epoch,
            contact_id: 1,
            expected_fg: None,
            expected_peer: None,
            use_sidecar: false,
        }),
    );
    let local_batch = local_adapter
        .act_batch(
            CommandTarget::with_epoch(&local_id, lease.control_epoch),
            BatchActionRequest::new(vec![PhoneCommand::Button {
                button: "home".to_owned(),
            }]),
        )
        .await;
    assert_eq!(local_batch.final_verdict, CommandVerdict::Refused);
    assert_eq!(
        local_batch.receipts[0].error_code.as_deref(),
        Some("tainted_session")
    );

    // 2) R4-P1-2: Sidecar batch containing a Swipe step on a daemon without
    //    atomicSwipeSecureScreening routes step-by-step via `act` and refuses a crossing swipe
    //    after discovering a newly appeared secure box (0 swipe `act` RPCs sent).
    let srv_batch = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            atomic_swipe_secure_screening: false,
            background_observe: true,
        },
        true,
    );
    let batch_adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv_batch.sock);
    assert_eq!(
        batch_adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    srv_batch
        .state
        .include_secure_box
        .store(true, Ordering::SeqCst);
    let batch_res = batch_adapter
        .act_batch(
            target.clone(),
            BatchActionRequest::new(vec![
                PhoneCommand::PressKey {
                    key: "Return".to_owned(),
                },
                PhoneCommand::Swipe {
                    start_x: 20,
                    start_y: 70,
                    end_x: 220,
                    end_y: 70,
                    duration_ms: 200,
                    motion: SwipeMotion::Place,
                    edge: DigitizerEdge::Bottom,
                },
            ]),
        )
        .await;
    assert_eq!(batch_res.final_verdict, CommandVerdict::Refused);
    assert_eq!(batch_res.completed_steps, 1);
    assert_eq!(
        batch_res.receipts[1].error_code.as_deref(),
        Some("policy_denied")
    );
    assert!(
        !srv_batch
            .state
            .act_calls
            .lock()
            .unwrap()
            .iter()
            .any(|a| a["command"]["type"] == "swipe"),
        "crossing swipe inside batch must be blocked before hitting sidecar"
    );

    // 3) R4-P1-4: Replacement daemon CANNOT falsely confirm TouchCancel for an aborted gesture
    //    that started on the original daemon instance; taint MUST remain retained!
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("cancel-bound.sock");
    let srv1 = spawn_fake_sidecar_at(
        sock.clone(),
        None,
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: false,
            atomic_swipe_secure_screening: true,
            background_observe: true,
        },
        true,
    );
    srv1.state.block_touch_move.store(true, Ordering::SeqCst);
    let cancel_adapter = Goat2PhoneAdapter::with_sidecar_socket(&sock);
    assert_eq!(
        cancel_adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );

    let move_notified = srv1.state.touch_move_notify.notified();
    let srv2: FakeSidecar;
    {
        let swipe_fut = cancel_adapter.swipe_with_options(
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
        );
        tokio::pin!(swipe_fut);
        tokio::select! {
            _ = &mut swipe_fut => panic!("swipe unexpectedly completed while blocked"),
            _ = move_notified => {}
        }
        // Swap daemon on disk BEFORE dropping swipe_fut so TouchCancelGuard targets srv1's
        // verified peer identity, NOT the replacement srv2!
        drop(srv1);
        let _ = std::fs::remove_file(&sock);
        srv2 = spawn_fake_sidecar_at(
            sock.clone(),
            None,
            FakeCaps {
                fg_binding: true,
                dispatch_security_guard: true,
                atomic_swipe: false,
                atomic_swipe_secure_screening: true,
                background_observe: true,
            },
            true,
        );
    }

    assert!(cancel_adapter.is_tainted(DEVICE).await.unwrap());
    let fresh_obs = cancel_adapter.observe(target.clone()).await;
    let fresh_snap = fresh_obs.snapshot_id.unwrap();
    let err = cancel_adapter
        .clear_taint(DEVICE, &fresh_snap)
        .await
        .expect_err(
            "replacement daemon must not be accepted as TouchCancel confirmation for old instance",
        );
    assert!(
        matches!(err, PhoneError::TaintedSession { .. }),
        "expected TaintedSession when original daemon cannot confirm cancel, got {err:?}"
    );
    assert!(
        srv2.state.live_input_calls.lock().unwrap().is_empty(),
        "replacement daemon must never receive a TouchCancel bound to the old daemon instance"
    );

    // 4) Fake sidecar advertising atomicSwipeSecureScreening: true enforces trajectory screening at dispatch.
    let srv_screen = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            atomic_swipe_secure_screening: true,
            background_observe: true,
        },
        true,
    );
    let screen_adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv_screen.sock);
    assert_eq!(
        screen_adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    srv_screen
        .state
        .include_secure_box
        .store(true, Ordering::SeqCst);
    let screen_refused = screen_adapter
        .swipe_with_options(
            target,
            SwipeRequest {
                start_x: 20.0,
                start_y: 70.0,
                end_x: 220.0,
                end_y: 70.0,
                duration_ms: 200,
                motion: SwipeMotion::Place,
                edge: DigitizerEdge::Bottom,
            },
        )
        .await;
    assert_eq!(screen_refused.verdict, CommandVerdict::Refused);
    assert_eq!(screen_refused.error_code.as_deref(), Some("policy_denied"));
    assert!(screen_refused.nothing_sent);
}
