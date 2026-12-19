#[tokio::test]
async fn disabling_computer_use_tears_down_state_bumps_epoch_drops_activity_and_closes_gate() {
    use std::sync::atomic::Ordering;

    let desk = Arc::new(Desk::default());
    let engine = Arc::new(CuaAppEngine::new(None, None, desk));
    let (tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
    engine.attach_settings(rx);

    let thread = ThreadId::new("disable-teardown-thread");
    let run = RunId::new("run-disable-1");
    let mut activity_rx = engine.watch_cua_activity();

    // Populate active lease, foreground lease, pending approval, resume card, live targets,
    // cursor badge, and in-flight call counter.
    {
        let mut inner = engine.inner.lock().await;
        inner.leases.record_use(
            &thread,
            &AppNeed::App {
                pid: 42,
                window_id: 7,
                app: Some("com.apple.TextEdit".into()),
            },
            now_ms(),
        );
        inner
            .foreground_window_leases
            .insert((thread.clone(), run.clone(), 7));
        inner
            .pending_approvals
            .insert((thread.clone(), "com.apple.textedit".into()));
        engine
            .pending_approval_count
            .store(inner.pending_approvals.len(), Ordering::Release);
        inner
            .resume_cards
            .push((now_ms(), thread.clone(), run.clone()));
    }
    engine.record_live_target(crate::cua::live_frames::LiveTargetInfo {
        thread_id: thread.clone(),
        pid: 42,
        window_id: 7,
        app_id: "com.apple.TextEdit".into(),
        bundle_id: Some("com.apple.TextEdit".into()),
        app_name: Some("TextEdit".into()),
        window_title: Some("Draft".into()),
        updated_at_ms: now_ms(),
    });
    engine.live_target_bounds.lock().unwrap().insert(
        (thread.clone(), 42, 7),
        crate::cua::desktop::frames::Rect {
            x: 0.0,
            y: 0.0,
            w: 400.0,
            h: 300.0,
        },
    );
    let _ = engine.set_cursor_badge_fields(3, true);
    engine.activity_handle().touch_session(&thread);
    // Simulate an in-flight call still unwinding when the feature toggle turns OFF.
    engine.in_flight_calls.fetch_add(1, Ordering::AcqRel);
    engine.publish_activity();
    assert!(
        engine.cua_activity_state().active,
        "activity should be true before disabling"
    );

    let epoch_before = engine.hard_stop_epoch.load(Ordering::SeqCst);

    // Toggle computer_use_enabled true -> false via settings watch.
    tx.send_modify(|s| {
        s.computer_use_enabled = false;
    });

    // Even BEFORE the background watch task finishes, CuaActivityState.active drops to false
    // immediately while the in-flight call is still unwinding.
    assert!(
        !engine.cua_activity_state().active,
        "CuaActivityState.active must immediately become false when disabled"
    );

    // Wait deterministically for the watch receiver to observe `active == false` / stop_for_disabled
    // to finish tearing down engine state.
    let _ = tokio::time::timeout(
        Duration::from_secs(5),
        activity_rx.wait_for(|state| !state.active),
    )
    .await
    .expect("activity watch should publish active=false");

    // Ensure stop_for_disabled completed (direct call is idempotent and ensures all async cleanup
    // has settled before asserting locked state).
    engine.stop_for_disabled().await;

    assert!(
        engine.hard_stop_epoch.load(Ordering::SeqCst) > epoch_before,
        "disabling via settings toggle / stop_for_disabled must bump hard_stop_epoch"
    );
    assert_eq!(
        engine.pending_approval_count.load(Ordering::Acquire),
        0,
        "pending_approval_count must reset to 0"
    );
    assert!(
        engine.live_targets.lock().unwrap().is_empty(),
        "live_targets must be cleared"
    );
    assert!(
        engine.live_target_bounds.lock().unwrap().is_empty(),
        "live_target_bounds must be cleared"
    );
    let cfg = engine.cursor_config();
    assert_eq!(cfg.active_bots, 1);
    assert!(!cfg.waiting_for_user);

    {
        let mut inner = engine.inner.lock().await;
        assert!(
            inner.leases.app_holders(&ThreadId::new("other"), now_ms()).is_empty(),
            "leases must be released"
        );
        assert!(
            inner.foreground_window_leases.is_empty(),
            "foreground_window_leases must be cleared"
        );
        assert!(
            inner.pending_approvals.is_empty(),
            "pending_approvals must be cleared"
        );
        assert!(
            inner.resume_cards.is_empty(),
            "resume_cards must be cleared"
        );

        // gate() must fail closed with computer_use_disabled when disabled.
        let gate_ctx = ctx(
            Some(AppBinding {
                pid: 42,
                window_id: 7,
            }),
            Some(json!({"id": "t1", "kind": "app", "environmentId": "e", "runId": "r", "turnId": "turn-1", "generation": 1})),
        );
        let err = engine
            .gate(
                &mut inner,
                &gate_ctx,
                &AppNeed::App {
                    pid: 42,
                    window_id: 7,
                    app: Some("com.apple.TextEdit".into()),
                },
                now_ms(),
            )
            .await
            .expect_err("gate must fail closed when disabled");
        assert_eq!(err.code(), "computer_use_disabled");
        assert_eq!(err.effect(), Effect::NotSent);
    }

    // Release simulated in-flight counter cleanly.
    engine.in_flight_calls.fetch_sub(1, Ordering::AcqRel);
}
