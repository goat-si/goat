use super::*;

#[tokio::test]
async fn r5_mid_gesture_peer_pinning_batch_swap_fallback_and_live_segment_screening() {
    let target = CommandTarget::with_epoch(DEVICE, 7);

    // 1) R5-P1-2 (fast path): Replacing the daemon mid-gesture MUST fail closed on the next
    //    TouchMove without sending any event to the replacement daemon, and keep release-gated taint.
    {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("mid-gesture-fast.sock");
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
        let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock));
        assert_eq!(
            adapter.observe(target.clone()).await.verdict,
            CommandVerdict::Confirmed
        );

        let move_notified = srv1.state.touch_move_notify.notified();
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
                        duration_ms: 200,
                        motion: SwipeMotion::Place,
                        edge: DigitizerEdge::None,
                    },
                )
                .await
        });

        tokio::time::timeout(Duration::from_secs(2), move_notified)
            .await
            .expect("timed out waiting for first TouchMove on srv1");

        // Replace socket with srv2 BEFORE unblocking move #1 so move #2 sees the replacement peer.
        let _ = std::fs::remove_file(&sock);
        let srv2 = spawn_fake_sidecar_at(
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
        srv1.state.block_touch_move.store(false, Ordering::SeqCst);
        srv1.state.unblock_touch_move.notify_waiters();

        let receipt = tokio::time::timeout(Duration::from_secs(3), swipe_task)
            .await
            .expect("swipe task timed out after mid-gesture swap")
            .unwrap();
        assert_eq!(receipt.verdict, CommandVerdict::Unverifiable);
        assert_eq!(receipt.error_code.as_deref(), Some("swipe_effect_unknown"));
        assert!(adapter.is_tainted(DEVICE).await.unwrap());
        assert!(
            srv2.state.live_input_calls.lock().unwrap().is_empty(),
            "replacement daemon must receive zero live_input events from a gesture begun on srv1"
        );
        // Release cannot be confirmed against srv2; taint stays locked.
        let fresh_snap = adapter.observe(target.clone()).await.snapshot_id.unwrap();
        let err = adapter
            .clear_taint(DEVICE, &fresh_snap)
            .await
            .expect_err("srv2 must not confirm release for srv1's contact");
        assert!(matches!(err, PhoneError::TaintedSession { .. }));
        drop(srv1);
    }

    // 2) R5-P1-2 (fallback path without dispatchSecurityGuard): Same mid-gesture peer pinning.
    {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("mid-gesture-fallback.sock");
        let srv1 = spawn_fake_sidecar_at(
            sock.clone(),
            None,
            FakeCaps {
                fg_binding: true,
                dispatch_security_guard: false,
                atomic_swipe: false,
                atomic_swipe_secure_screening: false,
                background_observe: true,
            },
            true,
        );
        srv1.state.block_touch_move.store(true, Ordering::SeqCst);
        let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock));
        assert_eq!(
            adapter.observe(target.clone()).await.verdict,
            CommandVerdict::Confirmed
        );

        let move_notified = srv1.state.touch_move_notify.notified();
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
                        duration_ms: 200,
                        motion: SwipeMotion::Place,
                        edge: DigitizerEdge::None,
                    },
                )
                .await
        });

        tokio::time::timeout(Duration::from_secs(2), move_notified)
            .await
            .expect("timed out waiting for first fallback TouchMove on srv1");

        let _ = std::fs::remove_file(&sock);
        let srv2 = spawn_fake_sidecar_at(
            sock.clone(),
            None,
            FakeCaps {
                fg_binding: true,
                dispatch_security_guard: false,
                atomic_swipe: false,
                atomic_swipe_secure_screening: false,
                background_observe: true,
            },
            true,
        );
        srv1.state.block_touch_move.store(false, Ordering::SeqCst);
        srv1.state.unblock_touch_move.notify_waiters();

        let receipt = tokio::time::timeout(Duration::from_secs(3), swipe_task)
            .await
            .expect("fallback swipe task timed out after mid-gesture swap")
            .unwrap();
        assert_eq!(receipt.verdict, CommandVerdict::Unverifiable);
        assert!(adapter.is_tainted(DEVICE).await.unwrap());
        assert!(
            srv2.state.live_input_calls.lock().unwrap().is_empty(),
            "replacement daemon must receive zero fallback live_input events from srv1's gesture"
        );
        drop(srv1);
    }

    // 3) R5-P1-1: Daemon A advertising atomicSwipeSecureScreening is replaced by Daemon B without
    //    it BETWEEN the batch capability check and foreground verification. Batch MUST fall back
    //    to stepwise screening instead of dispatching the raw batch to Daemon B!
    {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("batch-swap.sock");
        let mut srv1 = spawn_fake_sidecar_at(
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
        let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock));
        assert_eq!(
            adapter.observe(target.clone()).await.verdict,
            CommandVerdict::Confirmed
        );

        // Hold per-device recovery lock so act_batch finishes its initial swipe_atomic_peer
        // capability probe on srv1 and then pauses right before verify_sidecar_mutation_foreground.
        let lock = adapter.device_recovery_lock(DEVICE);
        let held_guard = lock.lock().await;

        let batch_adapter = Arc::clone(&adapter);
        let batch_target = target.clone();
        let batch_task = tokio::spawn(async move {
            batch_adapter
                .act_batch(
                    batch_target,
                    crate::BatchActionRequest::new(vec![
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
                .await
        });

        // Wait deterministically until act_batch's initial capability probe finishes on srv1
        // and populates `sidecar_caps` before parking on `device_recovery_lock`.
        tokio::time::timeout(Duration::from_secs(2), srv1.status_rx.recv())
            .await
            .expect("timed out waiting for act_batch capability probe on srv1")
            .unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !adapter.has_cached_sidecar_caps() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("timed out waiting for srv1 capabilities to be cached by act_batch");

        // Replace srv1 with srv2 (no atomicSwipeSecureScreening, active secure box at 50..170,50..90).
        drop(srv1);
        let _ = std::fs::remove_file(&sock);
        let srv2 = spawn_fake_sidecar_at(
            sock.clone(),
            None,
            FakeCaps {
                fg_binding: true,
                dispatch_security_guard: true,
                atomic_swipe: true,
                atomic_swipe_secure_screening: false,
                background_observe: true,
            },
            true,
        );
        srv2.state.include_secure_box.store(true, Ordering::SeqCst);

        // Release the lock: act_batch sees peer mismatch vs swipe_atomic_peer and falls back stepwise.
        drop(held_guard);
        let batch_res = tokio::time::timeout(Duration::from_secs(3), batch_task)
            .await
            .expect("act_batch task timed out")
            .unwrap();
        assert_eq!(batch_res.final_verdict, CommandVerdict::Refused);
        assert_eq!(batch_res.total_steps, 2);
        assert_eq!(batch_res.completed_steps, 1);
        assert_eq!(batch_res.receipts.len(), 2);
        assert_eq!(
            batch_res.receipts[1].error_code.as_deref(),
            Some("policy_denied")
        );
        assert!(
            srv2.state.batch_calls.lock().unwrap().is_empty(),
            "daemon B without atomicSwipeSecureScreening must never receive an unscreened raw batch"
        );
        assert!(
            !srv2
                .state
                .act_calls
                .lock()
                .unwrap()
                .iter()
                .any(|a| a["command"]["type"] == "swipe"),
            "stepwise fallback must block crossing swipe before hitting daemon B"
        );
    }

    // 4) Fake sidecar live_input segment screening: send a direct TouchBegin at (20,70) and a
    //    single TouchMove to (220,70). BOTH wire endpoints lie strictly outside secure box
    //    (50..170, 50..90), yet the segment crosses it and MUST be denied at dispatch.
    {
        let srv_live = spawn_fake_sidecar(
            FakeCaps {
                fg_binding: true,
                dispatch_security_guard: true,
                atomic_swipe: false,
                atomic_swipe_secure_screening: true,
                background_observe: true,
            },
            true,
        );
        let live_adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv_live.sock);
        assert_eq!(
            live_adapter.observe(target.clone()).await.verdict,
            CommandVerdict::Confirmed
        );
        srv_live
            .state
            .include_secure_box
            .store(true, Ordering::SeqCst);
        let begin_effect = live_adapter
            .send_live_input(
                DEVICE,
                7,
                crate::LiveInputEvent::TouchBegin {
                    contact_id: 1,
                    x: 20.0,
                    y: 70.0,
                    edge: DigitizerEdge::None,
                },
            )
            .await
            .expect("TouchBegin outside secure box should succeed");
        assert_eq!(begin_effect, ActionEffect::Done);

        let move_err = live_adapter
            .send_live_input(
                DEVICE,
                7,
                crate::LiveInputEvent::TouchMove {
                    contact_id: 1,
                    x: 220.0,
                    y: 70.0,
                },
            )
            .await
            .expect_err("single TouchMove crossing secure box with outside endpoints must fail");
        assert!(
            move_err.to_string().contains("secure box"),
            "expected segment secure-box denial in live_input, got {move_err:?}"
        );

        let calls = srv_live.state.live_input_calls.lock().unwrap();
        assert_eq!(calls.len(), 2, "expected exact begin + single move on wire");
        assert_eq!(calls[0]["event"]["type"], "touchBegin");
        assert_eq!(calls[0]["event"]["x"], 20.0);
        assert_eq!(calls[0]["event"]["y"], 70.0);
        assert_eq!(calls[1]["event"]["type"], "touchMove");
        assert_eq!(calls[1]["event"]["x"], 220.0);
        assert_eq!(calls[1]["event"]["y"], 70.0);
    }
}

/// A secure box from the caller's last observation stops screening swipes once a fresh probe shows
/// a complete element tree without it, on the default flick and the atomic place paths alike. A
/// probe without an element tree cannot prove the box is gone and keeps it, a box that comes back
/// is caught again, and after an app switch the refusal names the switch, not the old box.
#[tokio::test]
async fn a_cleared_probe_drops_a_stale_secure_box_and_an_incomplete_probe_keeps_it() {
    let target = CommandTarget::with_epoch(DEVICE, 7);
    let crossing = |motion, edge| SwipeRequest {
        start_x: 20.0,
        start_y: 70.0,
        end_x: 220.0,
        end_y: 70.0,
        duration_ms: 200,
        motion,
        edge,
    };
    let srv = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            atomic_swipe_secure_screening: false,
            background_observe: true,
        },
        true,
    );
    srv.state.include_secure_box.store(true, Ordering::SeqCst);
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv.sock);
    assert_eq!(
        adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );

    // The password screen is gone, but the probe carries no element tree: the box stays.
    srv.state.include_secure_box.store(false, Ordering::SeqCst);
    srv.state.omit_bg_elements.store(true, Ordering::SeqCst);
    let kept = adapter
        .swipe_with_options(
            target.clone(),
            crossing(SwipeMotion::Flick, DigitizerEdge::None),
        )
        .await;
    assert_eq!(
        kept.error_code.as_deref(),
        Some("screen_not_readable"),
        "{kept:?}"
    );
    assert!(kept.nothing_sent);

    // A complete probe without a secure element clears the stale box.
    srv.state.omit_bg_elements.store(false, Ordering::SeqCst);
    for (motion, edge) in [
        (SwipeMotion::Flick, DigitizerEdge::None),
        (SwipeMotion::Place, DigitizerEdge::Bottom),
    ] {
        let sent = adapter
            .swipe_with_options(target.clone(), crossing(motion, edge))
            .await;
        assert_eq!(
            sent.verdict,
            CommandVerdict::Confirmed,
            "{motion:?} swipe after a cleared probe: {sent:?}"
        );
    }
    assert_eq!(srv.state.act_calls.lock().unwrap().len(), 2);

    // The box comes back without a new observe(): the next probe screens it again.
    srv.state.include_secure_box.store(true, Ordering::SeqCst);
    let again = adapter
        .swipe_with_options(
            target.clone(),
            crossing(SwipeMotion::Flick, DigitizerEdge::None),
        )
        .await;
    assert_eq!(
        again.error_code.as_deref(),
        Some("policy_denied"),
        "{again:?}"
    );
    assert_eq!(srv.state.act_calls.lock().unwrap().len(), 2);

    // Another app comes to the front: the swipe is refused for the switch, so the agent re-observes.
    srv.state.include_secure_box.store(false, Ordering::SeqCst);
    *srv.state.live_bundle.lock().unwrap() = Some("com.example.mail".to_owned());
    let switched = adapter
        .swipe_with_options(
            target.clone(),
            crossing(SwipeMotion::Flick, DigitizerEdge::None),
        )
        .await;
    assert_eq!(
        switched.error_code.as_deref(),
        Some("foreground_changed"),
        "{switched:?}"
    );
    assert_eq!(srv.state.act_calls.lock().unwrap().len(), 2);
}

/// Completeness flags must be explicit booleans: a string or null `truncated` /
/// `elementsMalformed`, or an element whose `isSecure` is null or missing, cannot prove that no
/// secure element is hidden. A tree with explicit `false` flags and boolean `isSecure` is complete.
#[test]
fn secure_box_completeness_needs_explicit_boolean_flags() {
    use crate::swipe::parse_cached_observation;
    let receipt = |detail: Value| crate::CommandReceipt {
        verdict: CommandVerdict::Confirmed,
        effect: ActionEffect::Done,
        snapshot_id: None,
        error_code: None,
        nothing_sent: false,
        detail,
    };
    let field = |is_secure: Value| {
        let mut el = json!({ "role": "text_field", "label": "Name",
            "bounds": { "x": 0.0, "y": 0.0, "width": 10.0, "height": 10.0 } });
        if !is_secure.is_null() {
            el["isSecure"] = is_secure;
        }
        el
    };
    let complete = |detail: Value| parse_cached_observation(&receipt(detail)).secure_boxes_complete;

    assert!(complete(
        json!({ "elements": [field(json!(false))], "truncated": false })
    ));
    assert!(complete(json!({ "elements": [field(json!(true))] })));
    for (name, detail) in [
        (
            "truncated string",
            json!({ "elements": [field(json!(false))], "truncated": "true" }),
        ),
        (
            "truncated null",
            json!({ "elements": [field(json!(false))], "truncated": null }),
        ),
        (
            "malformed string",
            json!({ "elements": [field(json!(false))], "elementsMalformed": "yes" }),
        ),
        (
            "isSecure null",
            json!({ "elements": [{ "role": "text_field", "isSecure": null,
            "bounds": { "x": 0.0, "y": 0.0, "width": 10.0, "height": 10.0 } }] }),
        ),
        (
            "isSecure missing",
            json!({ "elements": [field(Value::Null)] }),
        ),
    ] {
        assert!(
            !complete(detail),
            "{name} must not count as a complete tree"
        );
    }
}

/// A swipe that needs fresh secure boxes is refused when the probe cannot account for every
/// element (no tree, a null entry, a malformed isSecure flag, a truncated tree): an unread
/// element could be a password field that just appeared. Nothing is sent, crossing or not.
#[tokio::test]
async fn an_incomplete_probe_refuses_swipes_and_never_clears_a_known_secure_box() {
    let target = CommandTarget::with_epoch(DEVICE, 7);
    let swipe = |start_y: f64| SwipeRequest {
        start_x: 20.0,
        start_y,
        end_x: 220.0,
        end_y: start_y,
        duration_ms: 200,
        motion: SwipeMotion::Flick,
        edge: DigitizerEdge::None,
    };
    let srv = spawn_fake_sidecar(
        FakeCaps {
            fg_binding: true,
            dispatch_security_guard: true,
            atomic_swipe: true,
            atomic_swipe_secure_screening: false,
            background_observe: true,
        },
        true,
    );
    srv.state.include_secure_box.store(true, Ordering::SeqCst);
    let adapter = Goat2PhoneAdapter::with_sidecar_socket(&srv.sock);
    assert_eq!(
        adapter.observe(target.clone()).await.verdict,
        CommandVerdict::Confirmed
    );
    srv.state.include_secure_box.store(false, Ordering::SeqCst);

    let null_entry = json!([null]);
    let bad_flag = json!([{
        "elementRef": { "snapshotId": "bg", "refId": "@e1" },
        "role": "secure_text_field", "label": "Password", "isSecure": "yes",
        "bounds": { "x": 50.0, "y": 50.0, "width": 120.0, "height": 40.0 }
    }]);
    let null_flag = json!([{
        "elementRef": { "snapshotId": "bg", "refId": "@e1" },
        "role": "secure_text_field", "label": "Password", "isSecure": null,
        "bounds": { "x": 50.0, "y": 50.0, "width": 120.0, "height": 40.0 }
    }]);
    let no_flag = json!([{
        "elementRef": { "snapshotId": "bg", "refId": "@e1" },
        "role": "secure_text_field", "label": "Password",
        "bounds": { "x": 50.0, "y": 50.0, "width": 120.0, "height": 40.0 }
    }]);
    let cases: [(&str, Option<Value>, bool); 5] = [
        ("null entry", Some(null_entry), false),
        ("malformed isSecure", Some(bad_flag), false),
        ("null isSecure", Some(null_flag), false),
        ("missing isSecure", Some(no_flag), false),
        ("truncated", None, true),
    ];
    for (name, elements, truncated) in cases {
        *srv.state.bg_elements_override.lock().unwrap() = elements;
        srv.state.bg_truncated.store(truncated, Ordering::SeqCst);
        // y = 70 crosses the box observed earlier; y = 300 crosses nothing known.
        for y in [70.0, 300.0] {
            let refused = adapter.swipe_with_options(target.clone(), swipe(y)).await;
            assert_eq!(
                refused.error_code.as_deref(),
                Some("screen_not_readable"),
                "{name}, y {y}: {refused:?}"
            );
            assert_eq!(refused.verdict, CommandVerdict::Refused, "{name}");
            assert_eq!(refused.effect, ActionEffect::NotSent, "{name}");
            assert_eq!(refused.detail["code"], json!("screen_not_readable"));
            assert!(refused.nothing_sent, "{name}");
        }
    }
    assert!(srv.state.act_calls.lock().unwrap().is_empty());

    // A complete probe afterwards still sees the earlier box was never cleared by those probes:
    // only now, with the whole tree read and no secure element on it, the crossing swipe goes.
    *srv.state.bg_elements_override.lock().unwrap() = None;
    srv.state.bg_truncated.store(false, Ordering::SeqCst);
    let sent = adapter
        .swipe_with_options(target.clone(), swipe(70.0))
        .await;
    assert_eq!(sent.verdict, CommandVerdict::Confirmed, "{sent:?}");
    assert_eq!(srv.state.act_calls.lock().unwrap().len(), 1);
}
