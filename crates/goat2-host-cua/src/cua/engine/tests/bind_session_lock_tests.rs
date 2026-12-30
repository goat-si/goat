#[cfg(unix)]
#[tokio::test]
async fn screen_binding_cua_bind_by_mention_id_resolves_and_preserves_approval_gate() {
    let rig = DriverRig::helper("", desk_with(Some(AppAnswer::Deny)));
    let mut call_ctx = ctx(None, None);
    call_ctx.binding_hints = crate::screen::ScreenBindingHints::from_context_records(&[
        goat2_contracts::ComposerContextRecord::Window {
            mention_id: "win_te".into(),
            app_bundle_id: "com.apple.TextEdit".into(),
            window_id: "7".into(),
            app_name: Some("TextEdit".into()),
            window_title: Some("Notes".into()),
        },
        goat2_contracts::ComposerContextRecord::App {
            mention_id: "app_te".into(),
            app_bundle_id: "com.apple.TextEdit".into(),
            name: Some("TextEdit".into()),
        },
    ]);

    for (args, expected) in [
        (json!({"mentionId": "win_missing"}), "unsupported"),
        (
            json!({"mentionId": "win_te", "bundleId": "com.evil.Other"}),
            "invalid_argument",
        ),
        (
            json!({"mentionId": "win_te", "windowId": 999}),
            "invalid_argument",
        ),
        (json!({"mentionId": "win_te"}), "app_denied"),
    ] {
        let err = rig
            .engine
            .call(call_ctx.clone(), AppMethod::BindApp, args.clone())
            .await
            .unwrap_err();
        assert_eq!(err.code(), expected, "{args}");
        assert!(err.nothing_sent(), "{args}");
    }

    *rig.desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
    call_ctx.run_id = RunId::new("run-2");
    let bound = rig
        .engine
        .call(
            call_ctx.clone(),
            AppMethod::BindApp,
            json!({"mentionId": "win_te"}),
        )
        .await
        .expect("approved window mentionId");
    assert_eq!(bound.value["binding"]["windowId"], json!(7));

    assert_eq!(
        rig.engine
            .call(
                call_ctx.clone(),
                AppMethod::BindApp,
                json!({"mentionId": "app_te", "bundleId": "com.other.App", "window_id": 7})
            )
            .await
            .unwrap_err()
            .code(),
        "invalid_argument"
    );
    let bound_app = rig
        .engine
        .call(
            call_ctx,
            AppMethod::BindApp,
            json!({"mentionId": "app_te", "window_id": 7}),
        )
        .await
        .expect("approved app mentionId");
    assert_eq!(bound_app.value["binding"]["windowId"], json!(7));
}

#[cfg(unix)]
#[tokio::test]
async fn screenshot_waits_for_overlay_hide_ack_before_get_window_state_and_does_not_hang_on_timeout()
 {
    let rig = DriverRig::helper_with(desk_with(Some(AppAnswer::AlwaysAllow)), |dir| {
        let ack_mode = dir.join("ack.mode");
        std::fs::write(&ack_mode, "delay\n").unwrap();
        format!(
            r#"
        if not hasattr(log_event, "_ack_started"):
            log_event._ack_started = True
            def watch_overlay_ack():
                try:
                    ov_fd = overlay_fd()
                    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as ov:
                        open({ready:?}, "w").write("ready\n")
                        fail_once_done = False
                        for ov_line in ov:
                            msg = json.loads(ov_line); seq = msg.get("seq", 0)
                            if msg.get("command", {{}}).get("op") == "hide" and seq > 0:
                                mode = open({ack_mode:?}).read().strip()
                                if mode == "delay":
                                    time.sleep(0.02)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
                                    open({events_log:?}, "a").write(json.dumps({{"event": "ack_sent", "seq": seq, "t": time.monotonic()}}) + "\n")
                                    os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                                elif mode == "negative":
                                    os.write(ov_fd, (json.dumps({{"ack": seq, "ok": False}}) + "\n").encode())
                                elif mode == "close":
                                    os.close(ov_fd); return
                                elif mode == "fail_once":
                                    if not fail_once_done:
                                        fail_once_done = True
                                        os.write(ov_fd, (json.dumps({{"ack": seq, "ok": False}}) + "\n").encode())
                                    else:
                                        open({events_log:?}, "a").write(json.dumps({{"event": "retry_ack_sent", "seq": seq, "t": time.monotonic()}}) + "\n")
                                        os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                except Exception: pass
            threading.Thread(target=watch_overlay_ack, daemon=True).start()
        if name == "get_window_state":
            if args.get("include_screenshot"):
                open({events_log:?}, "a").write(json.dumps({{"event": "get_window_state", "t": time.monotonic()}}) + "\n")
            reply_win(req_id, bounds={{"x": 0, "y": 0, "w": 400, "h": 300}}, shot=True); handled = True
"#,
            ready = dir.join("ack.ready").display().to_string(),
            ack_mode = ack_mode.display().to_string(),
            events_log = dir.join("timing.jsonl").display().to_string(),
        )
    });
    let (events_log, ready_file, ack_mode) = (
        rig.dir.path().join("timing.jsonl"),
        rig.dir.path().join("ack.ready"),
        rig.dir.path().join("ack.mode"),
    );
    let events_seen = Arc::new(std::sync::Mutex::new(Vec::<
        goat2_host_screen::cursor::CursorPhaseEvent,
    >::new()));
    let sink = events_seen.clone();
    rig.engine
        .set_cursor_phases(ScreenCursorPhases::new(move |event| {
            sink.lock().unwrap().push(event)
        }));
    *rig.engine.overlay_hide_ack_timeout.write().unwrap() = Duration::from_secs(2);

    bind_textedit(&rig.engine, &rig.log).await;
    let wait_ready = std::time::Instant::now();
    while !ready_file.exists() {
        assert!(wait_ready.elapsed() < Duration::from_secs(10));
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // 1. Delayed ack completes before get_window_state.
    rig.engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("delayed ack");
    let events = read_jsonl(&events_log);
    assert!(
        events
            .iter()
            .position(|e| e["event"] == "ack_sent")
            .unwrap()
            < events
                .iter()
                .position(|e| e["event"] == "get_window_state")
                .unwrap()
    );

    // 2. Negative ack retries once before capturing.
    std::fs::write(&ack_mode, "fail_once\n").unwrap();
    rig.engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("retry succeeds");
    let after_retry = read_jsonl(&events_log);
    assert!(after_retry.iter().any(|e| e["event"] == "retry_ack_sent"));
    let shot_count_before_silent = after_retry
        .iter()
        .filter(|e| e["event"] == "get_window_state")
        .count();

    // 3. Silent timeout fails closed (cursor_hide_unconfirmed) without calling get_window_state.
    *rig.engine.overlay_hide_ack_timeout.write().unwrap() = Duration::from_millis(80);
    std::fs::write(&ack_mode, "silent\n").unwrap();
    let started = std::time::Instant::now();
    let err = rig
        .engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect_err("timeout");
    assert_eq!(
        (err.code(), err.effect()),
        ("cursor_hide_unconfirmed", Effect::NotSent)
    );
    assert!(
        started.elapsed() >= Duration::from_millis(120)
            && started.elapsed() < Duration::from_secs(5)
    );
    assert_eq!(
        read_jsonl(&events_log)
            .iter()
            .filter(|e| e["event"] == "get_window_state")
            .count(),
        shot_count_before_silent
    );

    // 4. Negative ack / closed channel also refuse without pausing cursor or capturing.
    rig.engine
        .call(bound_ctx(), AppMethod::GetAccessibilityTree, json!({}))
        .await
        .expect("activate cursor");
    let tracked = events_seen.lock().unwrap().len();
    assert!(tracked > 0);
    for mode in ["negative", "close"] {
        std::fs::write(&ack_mode, format!("{mode}\n")).unwrap();
        assert_eq!(
            rig.engine
                .call(bound_ctx(), AppMethod::Screenshot, json!({}))
                .await
                .unwrap_err()
                .code(),
            "cursor_hide_unconfirmed"
        );
        assert!(
            !events_seen.lock().unwrap()[tracked..]
                .iter()
                .any(|e| e.hide_reason == Some(CursorHideReason::Capture))
        );
    }
    assert_eq!(
        read_jsonl(&events_log)
            .iter()
            .filter(|e| e["event"] == "get_window_state")
            .count(),
        shot_count_before_silent
    );
}

#[cfg(unix)]
#[tokio::test]
async fn fd3_human_input_never_pauses_engine_or_interrupts_the_helper() {
    let rig = DriverRig::bound_helper_with(AppAnswer::AlwaysAllow, |dir| {
        let overlay_dir = dir.join("overlays");
        std::fs::create_dir_all(&overlay_dir).unwrap();
        format!(
            r#"
        if not hasattr(log_event, "_hi_started"):
            log_event._hi_started = True
            def watch_overlay():
                try:
                    ov_fd = overlay_fd()
                    per_pid_log = os.path.join({overlay_dir:?}, f"overlay-{{os.getpid()}}.jsonl")
                    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as ov:
                        open({ready:?}, "w").write(str(os.getpid()))
                        for ov_line in ov:
                            open(per_pid_log, "a").write(ov_line)
                            msg = json.loads(ov_line); seq = msg.get("seq", 0)
                            if msg.get("command", {{}}).get("op") == "barrier_goatcua1" and seq > 0:
                                os.write(ov_fd, (json.dumps({{"humanInput": {{"source": "pointer", "ageMs": 5, "userData": {tag}}}}}) + "\n").encode())
                                os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                except Exception: pass
            def watch_hi():
                while not os.path.exists({trigger:?}):
                    time.sleep(0.01)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
                os.write(overlay_fd(), (json.dumps({{"humanInput": {{"source": "pointer", "ageMs": 5}}}}) + "\n").encode())
                open({sent:?}, "w").close()
            threading.Thread(target=watch_overlay, daemon=True).start()
            threading.Thread(target=watch_hi, daemon=True).start()
"#,
            overlay_dir = overlay_dir.display().to_string(),
            ready = dir.join("hi.ready").display().to_string(),
            trigger = dir.join("hi-real.trigger").display().to_string(),
            sent = dir.join("hi-real.sent").display().to_string(),
            tag = super::super::driver::DRIVER_EVENT_USER_DATA_TAG,
        )
    })
    .await;
    let (overlay_dir, ready, trigger_real, sent_real) = (
        rig.dir.path().join("overlays"),
        rig.dir.path().join("hi.ready"),
        rig.dir.path().join("hi-real.trigger"),
        rig.dir.path().join("hi-real.sent"),
    );

    let wait_ready = std::time::Instant::now();
    while !ready.exists()
        || std::fs::read_to_string(&ready).ok()
            != std::fs::read_to_string(rig.log.with_extension("initialize-ready")).ok()
    {
        assert!(wait_ready.elapsed() < Duration::from_secs(10));
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    rig.engine
        .call(bound_ctx(), AppMethod::PressKey, json!({"key": "a"}))
        .await
        .expect("press_key");

    let send_barrier = || async {
        let inner = rig.engine.inner.lock().await;
        inner
            .driver
            .as_ref()
            .unwrap()
            .send_overlay_and_wait(json!({"op": "barrier_goatcua1"}), Duration::from_secs(5))
            .await
    };
    assert_eq!(send_barrier().await, OverlayHideOutcome::Confirmed);
    assert!(!rig.engine.pause().is_paused());

    std::fs::write(&trigger_real, "go\n").unwrap();
    let wait_sent = std::time::Instant::now();
    while !sent_real.exists() {
        assert!(wait_sent.elapsed() < Duration::from_secs(10));
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(send_barrier().await, OverlayHideOutcome::Confirmed);
    assert!(!rig.engine.pause().is_paused());
    let interrupted = std::fs::read_dir(&overlay_dir)
        .unwrap()
        .flatten()
        .flat_map(|e| read_jsonl(&e.path()))
        .any(|e| e["command"]["op"] == "hide" && e["command"]["reason"] == "human_input");
    assert!(!interrupted);
}

#[cfg(unix)]
#[tokio::test]
async fn fd3_person_stop_triggers_during_bound_session_without_input_lease() {
    let rig = DriverRig::bound_helper_with(AppAnswer::AlwaysAllow, |dir| {
        format!(
            r#"
        if not hasattr(log_event, "_bound_esc_started"):
            log_event._bound_esc_started = True
            def watch_esc():
                open({ready:?}, "w").write("ready\n")
                while not os.path.exists({trigger:?}):
                    time.sleep(0.01)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
                os.write(overlay_fd(), b'{{"personStop":"person_panic_chord"}}\n')
            threading.Thread(target=watch_esc, daemon=True).start()
        if name == "get_window_state":
            reply_win(req_id, bounds={{"x": 0, "y": 0, "w": 400, "h": 300}}); handled = True
"#,
            ready = dir.join("esc.ready").display().to_string(),
            trigger = dir.join("esc.trigger").display().to_string(),
        )
    })
    .await;
    let (ready, trigger) = (
        rig.dir.path().join("esc.ready"),
        rig.dir.path().join("esc.trigger"),
    );
    rig.engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    assert_eq!(
        rig.engine
            .active_until
            .load(std::sync::atomic::Ordering::Acquire),
        0
    );

    let wait_ready = std::time::Instant::now();
    while !ready.exists() {
        assert!(wait_ready.elapsed() < Duration::from_secs(10));
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    std::fs::write(&trigger, "go\n").unwrap();
    let wait_stop = std::time::Instant::now();
    while !rig.engine.is_emergency_stopped() {
        assert!(wait_stop.elapsed() < Duration::from_secs(5));
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn session_lock_halts_sessions_invalidates_readiness_and_unlock_preserves_emergency_stop() {
    let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
    let thread = ThreadId::new("t");

    *engine.ready.lock().unwrap() = Some((std::time::Instant::now(), AppReadiness::Ready));
    if super::super::status::serves() {
        assert_eq!(engine.readiness(&thread).await, AppReadiness::Ready);
    }
    engine.invalidate_readiness();
    assert!(engine.ready.lock().unwrap().is_none());

    *engine.ready.lock().unwrap() = Some((std::time::Instant::now(), AppReadiness::Ready));
    engine
        .on_session_lock(true, &["screen_locked".to_owned()])
        .await;
    assert!(engine.ready.lock().unwrap().is_none());
    assert_eq!(
        engine.readiness(&thread).await,
        AppReadiness::NotReady {
            code: "screen_locked",
            next_step: "The screen is locked. Ask the person to unlock the screen, then observe and call again.",
        }
    );
    let err = engine
        .call(ctx(None, None), AppMethod::ListApps, json!({}))
        .await
        .expect_err("locked");
    assert_eq!(err.code(), "screen_locked");
    assert!(err.nothing_sent());
    let state = engine.cua_activity_state();
    assert!(state.session_locked && !state.active);

    engine
        .on_session_lock(false, &["screen_unlocked".to_owned()])
        .await;
    assert!(!engine.is_session_locked() && engine.ready.lock().unwrap().is_none());

    let _ = engine.emergency_stop_esc().await;
    assert!(engine.is_emergency_stopped());
    engine
        .on_session_lock(true, &["screen_locked".to_owned()])
        .await;
    engine
        .on_session_lock(false, &["screen_unlocked".to_owned()])
        .await;
    assert!(engine.is_emergency_stopped());
}

#[tokio::test]
async fn refusal_paused_records_resume_card_for_cross_thread_resume() {
    struct PauseDuringRunActiveDesk {
        pause: std::sync::Mutex<Option<Arc<std::sync::Mutex<ScreenPause>>>>,
        asked_resume: std::sync::Mutex<Vec<(ThreadId, RunId, i64)>>,
    }
    #[async_trait]
    impl ApprovalDesk for PauseDuringRunActiveDesk {
        async fn ask(&self, _: &ThreadId, _: &RunId, _: &str) -> Result<(), ()> {
            Ok(())
        }
        async fn answer(&self, _: &ThreadId, _: &RunId, _: &str) -> Option<AppAnswer> {
            Some(AppAnswer::AlwaysAllow)
        }
        async fn run_active(&self, _: &ThreadId) -> bool {
            if let Some(pause) = self.pause.lock().unwrap().as_ref() {
                pause.lock().unwrap().hold_for_person(now_ms());
            }
            false
        }
        async fn ask_resume(
            &self,
            thread: &ThreadId,
            run: &RunId,
            paused_at: i64,
        ) -> Result<(), ()> {
            self.asked_resume
                .lock()
                .unwrap()
                .push((thread.clone(), run.clone(), paused_at));
            Ok(())
        }
    }

    let desk = Arc::new(PauseDuringRunActiveDesk {
        pause: std::sync::Mutex::new(None),
        asked_resume: std::sync::Mutex::new(Vec::new()),
    });
    let engine = CuaAppEngine::new(None, None, desk.clone());
    *desk.pause.lock().unwrap() = Some(engine.pause.clone());
    engine
        .record_test_lease(&ThreadId::new("other-thread"))
        .await;
    assert!(engine.pause().paused_at().is_none());

    let mut inner = engine.inner.lock().await;
    let err = engine
        .gate(&mut inner, &ctx(None, None), &AppNeed::Every, now_ms())
        .await
        .expect_err("paused");
    assert_eq!(err.code(), "screen_paused");
    let paused_at = engine.pause().paused_at().expect("paused during gate");
    assert_eq!(
        desk.asked_resume.lock().unwrap().as_slice(),
        &[(ThreadId::new("thread-a"), RunId::new("run-1"), paused_at)]
    );
    assert!(inner.resume_cards.iter().any(|(at, t, r)| *at == paused_at
        && t == &ThreadId::new("thread-a")
        && r == &RunId::new("run-1")));
}

#[test]
fn retina_2x_drag_cursor_math_uses_window_points_not_double_scaled_pixels() {
    let mut bound = BoundWindow::new(
        json!({"id": "app-1", "kind": "app", "generation": 1}),
        42,
        7,
        "com.apple.TextEdit".into(),
    );
    let basis = super::super::desktop::frames::Rect {
        x: 0.0,
        y: 0.0,
        w: 800.0,
        h: 600.0,
    };
    bound.window_bounds = Some(basis);
    bound.latest_screenshot = Some(super::super::desktop::target_points::ScreenshotBasis {
        region_id: "full".into(),
        basis,
        pixel_width: 1600.0,
        pixel_height: 1200.0,
        delivered: None,
        scale: 2.0,
        capture_id: Some("cap-retina".into()),
        point_basis: None,
        point_basis_missing: None,
    });

    let args: Map<String, Value> = serde_json::from_value(
        json!({"from_x": 400.0, "from_y": 300.0, "to_x": 1200.0, "to_y": 900.0}),
    )
    .unwrap();
    let mut forwarded = args.clone();
    let token_of = |_el: &Map<String, Value>| None;
    let state = pointer_state_for(&bound, true, &token_of);
    let ptr = apply_desktop_pointer_args("drag", &args, &mut forwarded, &state).expect("drag");
    assert_eq!(
        (&forwarded["coordinate_space"], ptr.window_point),
        (&json!("window_points"), Some((600.0, 450.0)))
    );
    let pts = cua_action_points("drag", &forwarded, ptr.window_point, Some(&bound), None);
    assert_eq!(pts.len(), 2);
    assert!(!pts[0].1 && (pts[0].0.fx - 0.25).abs() < 1e-6 && (pts[0].0.fy - 0.25).abs() < 1e-6);
    assert!(pts[1].1 && (pts[1].0.fx - 0.75).abs() < 1e-6 && (pts[1].0.fy - 0.75).abs() < 1e-6);

    let wp_args: Map<String, Value> = serde_json::from_value(json!({"coordinate_space": "window_points", "from_x": 200.0, "from_y": 150.0, "to_x": 600.0, "to_y": 450.0})).unwrap();
    let mut wp_forwarded = wp_args.clone();
    let wp_ptr = apply_desktop_pointer_args("drag", &wp_args, &mut wp_forwarded, &state)
        .expect("window_points drag");
    let wp_pts = cua_action_points("drag", &wp_forwarded, wp_ptr.window_point, None, None);
    assert!((wp_pts[0].0.fx - 0.25).abs() < 1e-6 && (wp_pts[0].0.fy - 0.25).abs() < 1e-6);
    assert!((wp_pts[1].0.fx - 0.75).abs() < 1e-6 && (wp_pts[1].0.fy - 0.75).abs() < 1e-6);
}
