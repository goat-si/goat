// macOS only: the click below uses screenshot-relative points, which the host refuses with
// "unsupported" off macOS (desktop/target_points.rs UNSUPPORTED_NON_MAC_POINTS).
#[cfg(target_os = "macos")]
#[tokio::test]
async fn live_cursor_hub_drives_fd3_overlay_with_owner_point_settings_and_nonfatal_run_end() {
    let rig = DriverRig::helper_with(desk_with(Some(AppAnswer::AlwaysAllow)), |dir| {
        format!(
            r#"
        start_overlay_watcher(log_path={overlay_log:?})
        if name in ("set_agent_cursor_theme", "set_agent_cursor_motion", "set_agent_cursor_badge", "set_agent_cursor_enabled"):
            reply_err(req_id, {{"status": "refused", "refusal": {{"code": "facility_unavailable", "facility": "macos_cursor_overlay", "message": "macOS agent cursor overlay is unavailable"}}}}, "unavailable"); handled = True
        elif name == "get_window_state":
            reply_win(req_id, bounds={{"x": 0, "y": 0, "width": 400, "height": 200}}, shot=True); handled = True
"#,
            overlay_log = dir.join("overlay.jsonl").display().to_string(),
        )
    });
    let overlay_log = rig.dir.path().join("overlay.jsonl");
    let hub = crate::cursor::CursorHub::new();
    let phases = hub.phases();
    CuaAppEngine::attach_cursor_hub(&rig.engine, &hub, phases.clone());
    let (settings_tx, settings_rx) =
        tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
    rig.engine.attach_settings(settings_rx);

    bind_textedit(&rig.engine, &rig.log).await;
    rig.engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("screenshot");
    rig.engine
        .call(bound_ctx(), AppMethod::Click, json!({"x": 0.5, "y": 0.5}))
        .await
        .expect("click");

    settings_tx
        .send(goat2_contracts::HostSettings {
            cursor_window_border: false,
            cursor_name_label: goat2_contracts::CursorNameLabel::Always,
            ..Default::default()
        })
        .unwrap();

    let cmds_after_settings = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let cmds = read_overlay_cmds(&overlay_log);
            if cmds.iter().any(|c| {
                c["op"] == "show"
                    && c["showCursor"] == true
                    && c["showBorder"] == false
                    && c["showNameLabel"] == true
            }) {
                return cmds;
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("live settings toggle reached fd 3");

    assert!(
        cmds_after_settings
            .iter()
            .any(|c| c["op"] == "hide" && c["reason"] == "capture")
    );
    let acting = cmds_after_settings
        .iter()
        .find(|c| c["op"] == "show" && c["phase"] == "acting")
        .expect("acting");
    assert!(acting["identity"]["sequence"].as_u64().unwrap_or(0) >= 1);
    assert!(acting["point"]["fx"].as_f64().is_some() && acting["point"]["fy"].as_f64().is_some());
    assert_eq!(
        (&acting["showCursor"], &acting["showBorder"]),
        (&json!(true), &json!(true))
    );
    let resting = cmds_after_settings
        .iter()
        .find(|c| c["op"] == "show" && c["phase"] == "resting" && c["identity"].is_object())
        .expect("resting");
    assert!(
        resting["identity"]["sequence"].as_u64().unwrap()
            > acting["identity"]["sequence"].as_u64().unwrap()
    );
    assert_eq!(resting["point"], acting["point"]);

    phases.finish_run("run-1");
    let final_cmds = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let cmds = read_overlay_cmds(&overlay_log);
            if cmds
                .iter()
                .any(|c| c["op"] == "hide" && c["phase"] == "hidden" && c["identity"].is_object())
            {
                return cmds;
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("finish_run scoped hide reached fd 3");
    let run_hide = final_cmds
        .iter()
        .rev()
        .find(|c| c["op"] == "hide" && c["identity"].is_object())
        .expect("run hide");
    assert_eq!(
        (&run_hide["reason"], &run_hide["phase"]),
        (&json!("idle"), &json!("hidden"))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn bind_only_and_post_screenshot_cleanup_hide_fd3_when_cursor_hub_wired() {
    let rig = DriverRig::helper_with(desk_with(Some(AppAnswer::AlwaysAllow)), |dir| {
        format!(
            r#"
        start_overlay_watcher(log_path={overlay_log:?})
        if name == "get_window_state":
            reply_win(req_id, bounds={{"x": 0, "y": 0, "width": 400, "height": 200}}, shot=True); handled = True
"#,
            overlay_log = dir.join("overlay.jsonl").display().to_string(),
        )
    });
    let overlay_log = rig.dir.path().join("overlay.jsonl");
    let hub = crate::cursor::CursorHub::new();
    let phases = hub.phases();
    CuaAppEngine::attach_cursor_hub(&rig.engine, &hub, phases.clone());

    // Case A: Bind-only -> finish_cursor_run("run-1") emits idle hide.
    bind_textedit(&rig.engine, &rig.log).await;
    let count_before_run_end = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let cmds = read_overlay_cmds(&overlay_log);
            if cmds.iter().any(|c| c["op"] == "show") {
                return cmds.len();
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("bind_app show landed on fd 3");

    phases.finish_run("run-1");
    rig.engine.finish_cursor_run("run-1");
    let cmds_a = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let cmds = read_overlay_cmds(&overlay_log);
            if cmds.len() > count_before_run_end
                && cmds[count_before_run_end..]
                    .iter()
                    .any(|c| c["op"] == "hide" && c["reason"] == "idle")
            {
                return cmds;
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("bind-only idle hide");
    assert!(
        cmds_a[count_before_run_end..]
            .iter()
            .any(|c| c["op"] == "hide" && c["reason"] == "idle")
    );

    // Case B: Bind + Screenshot -> EndForeground emits idle hide.
    rig.engine
        .call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        )
        .await
        .expect("second bind");
    rig.engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("screenshot");
    let count_before_end_fg = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let cmds = read_overlay_cmds(&overlay_log);
            if cmds.last().is_some_and(|c| c["op"] == "show") {
                return cmds.len();
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("post-screenshot restore show");

    rig.engine
        .call(bound_ctx(), AppMethod::EndForeground, json!({}))
        .await
        .expect("end_foreground");
    let cmds_b = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let cmds = read_overlay_cmds(&overlay_log);
            if cmds.len() > count_before_end_fg
                && cmds[count_before_end_fg..]
                    .iter()
                    .any(|c| c["op"] == "hide" && c["reason"] == "idle")
            {
                return cmds;
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("post-screenshot EndForeground idle hide");
    assert!(
        cmds_b[count_before_end_fg..]
            .iter()
            .any(|c| c["op"] == "hide" && c["reason"] == "idle")
    );
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bind_overlay_reads_live_settings_under_overlay_bridge_lock() {
    let rig = DriverRig::helper_with(desk_with(Some(AppAnswer::AlwaysAllow)), |dir| {
        format!(
            "\n        start_overlay_watcher(log_path={:?})\n",
            dir.join("overlay.jsonl").display().to_string()
        )
    });
    let overlay_log = rig.dir.path().join("overlay.jsonl");
    let (settings_tx, settings_rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings {
        show_agent_cursor: false,
        cursor_window_border: true,
        ..Default::default()
    });
    rig.engine.attach_settings(settings_rx);
    bind_textedit(&rig.engine, &rig.log).await;

    let count_before_race = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let cmds = read_overlay_cmds(&overlay_log);
            if cmds.iter().any(|c| c["op"] == "show") {
                return cmds.len();
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("initial bind show landed");

    // Hold overlay_bridge while concurrent bind/show starts, disable border, then release.
    let bridge_guard = rig.engine.overlay_bridge.lock().unwrap();
    let entered = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (entered_clone, engine_clone) = (entered.clone(), rig.engine.clone());
    let show_thread = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async move {
            let inner = engine_clone.inner.lock().await;
            let driver = inner.driver.as_ref().expect("live driver");
            entered_clone.store(true, std::sync::atomic::Ordering::Release);
            engine_clone.show_overlay_for_with_point(
                driver,
                Some(&ThreadId::new("t1")),
                Some("run-1"),
                7,
                42,
                "com.apple.TextEdit",
                "thinking",
                None,
                None,
                Some("TextEdit"),
            );
        });
    });

    let wait_enter = std::time::Instant::now();
    while !entered.load(std::sync::atomic::Ordering::Acquire) {
        assert!(wait_enter.elapsed() < Duration::from_secs(5));
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        std::thread::sleep(Duration::from_millis(2));
    }
    // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
    std::thread::sleep(Duration::from_millis(20));

    settings_tx
        .send(goat2_contracts::HostSettings {
            show_agent_cursor: false,
            cursor_window_border: false,
            ..Default::default()
        })
        .unwrap();
    let wait_cfg = std::time::Instant::now();
    while rig.engine.cursor_config().cursor_window_border {
        assert!(wait_cfg.elapsed() < Duration::from_secs(5));
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(bridge_guard);
    show_thread.join().expect("show thread finished");

    {
        let inner = rig.engine.inner.lock().await;
        assert_eq!(
            inner
                .driver
                .as_ref()
                .unwrap()
                .send_overlay_and_wait(json!({"op": "barrier"}), Duration::from_secs(5))
                .await,
            OverlayHideOutcome::Confirmed
        );
    }
    let after_cmds = read_overlay_cmds(&overlay_log);
    let raced = &after_cmds[count_before_race..];
    assert!(
        !raced.iter().any(|c| c["op"] == "show"),
        "stale show emitted: {raced:?}"
    );
    assert!(
        raced.iter().any(|c| c["op"] == "hide"),
        "hide missing: {raced:?}"
    );
}

#[tokio::test]
async fn live_frames_engine_gate_enforces_narrowed_full_access_activity_and_exact_target() {
    use super::super::live_frames::{
        FrameGate, LiveControlProvider, LiveTargetInfo, PreviewFrameWatch, ViewerAsk, frame_gate,
    };
    use super::super::private_mode::DisplayMaskPolicy;
    use goat2_contracts::PreviewFrameNoPicture;
    use std::sync::atomic::Ordering::SeqCst;

    let desk = Arc::new(Desk::default());
    desk.full_access.store(true, SeqCst);
    let engine = Arc::new(CuaAppEngine::new(None, None, desk.clone()));
    let thread = ThreadId::new("t-narrow");
    let mut call_ctx = ctx(None, None);
    call_ctx.thread = thread.clone();

    {
        let mut inner = engine.inner.lock().await;
        engine
            .approved(&mut inner, &call_ctx, "com.apple.notes")
            .await
            .expect("FullAccess admits lowercase");
    }
    let record_win = |window_id, title: &str| {
        engine.record_live_target(LiveTargetInfo {
            thread_id: thread.clone(),
            pid: 555,
            window_id,
            app_id: "com.apple.notes".into(),
            bundle_id: Some("com.apple.notes".into()),
            app_name: Some("Notes".into()),
            window_title: Some(title.into()),
            updated_at_ms: now_ms(),
        });
    };
    record_win(99, "Draft");
    engine.activity_handle().touch_session(&thread);

    let watch = PreviewFrameWatch {
        thread_id: thread.clone(),
        bundle_id: Some("com.apple.notes".into()),
        target: Some("Notes".into()),
        ask: ViewerAsk::clamped(Some(480), Some(500)),
    };
    let mask = DisplayMaskPolicy::default_security(true);
    let gate_of = |w: &PreviewFrameWatch| {
        let provider = EngineLiveControlProvider(engine.clone());
        let w = w.clone();
        let mask = &mask;
        async move {
            let mut s = provider.snapshot(&w).await;
            s.frames_supported = true;
            frame_gate(&s, mask)
        }
    };

    match gate_of(&watch).await {
        FrameGate::Open {
            pid: 555,
            window_id: 99,
            apps,
            ..
        } => assert_eq!(apps, Some(vec!["com.apple.notes".to_owned()])),
        other => panic!("expected scoped Open gate, got {other:?}"),
    }

    // Narrowing runtime_mode away from FullAccess immediately closes capture.
    desk.full_access.store(false, SeqCst);
    assert_eq!(
        gate_of(&watch).await,
        FrameGate::Closed(PreviewFrameNoPicture::AppNotApproved)
    );

    // Mid-run untrusted steer (active_run_full_access -> Some(false)) closes BOTH live frames & control.
    desk.full_access.store(true, SeqCst);
    *desk.active_run_full_access_override.lock().unwrap() = Some(true);
    let control = EngineDesktopLiveControlProvider(engine.clone());
    assert!(
        crate::cua::live_control::DesktopLiveControlProvider::resolve_admitted_target(
            &control, &thread
        )
        .await
        .is_ok()
    );
    *desk.active_run_full_access_override.lock().unwrap() = Some(false);
    assert_eq!(
        gate_of(&watch).await,
        FrameGate::Closed(PreviewFrameNoPicture::AppNotApproved)
    );
    assert_eq!(
        crate::cua::live_control::DesktopLiveControlProvider::resolve_admitted_target(
            &control, &thread
        )
        .await
        .unwrap_err()
        .code,
        "not_allowed"
    );
    *desk.active_run_full_access_override.lock().unwrap() = None;

    // Expiring CUA activity closes capture with Stopped.
    engine.activity_handle().clear_thread(&thread);
    assert_eq!(
        gate_of(&watch).await,
        FrameGate::Closed(PreviewFrameNoPicture::Stopped)
    );

    // Unmatched named target returns WindowUnknown.
    engine.activity_handle().touch_session(&thread);
    let wrong = PreviewFrameWatch {
        thread_id: thread.clone(),
        bundle_id: None,
        target: Some("Safari".into()),
        ask: ViewerAsk::clamped(Some(480), Some(500)),
    };
    assert_eq!(
        gate_of(&wrong).await,
        FrameGate::Closed(PreviewFrameNoPicture::WindowUnknown)
    );

    // Second window + promotion follows promoted window.
    record_win(100, "Second Window");
    assert_eq!(
        engine.resolve_live_target(&watch).map(|t| t.window_id),
        Some(100)
    );
    engine.promote_live_target(&thread, 555, 99);
    assert_eq!(
        engine.resolve_live_target(&watch).map(|t| t.window_id),
        Some(99)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn live_frames_observe_promotes_bound_window_before_driver_dispatch() {
    use super::super::live_frames::{PreviewFrameWatch, ViewerAsk};

    let rig = DriverRig::helper_with(desk_with(Some(AppAnswer::AlwaysAllow)), |dir| {
        format!(
            r#"
        if name == "list_windows":
            reply_ok(req_id, {{
                "windows": [
                    {{"pid": 42, "window_id": 7, "title": "Window A", "app_name": "TextEdit", "bundle_id": "com.apple.TextEdit", "bounds": {{"x": 0, "y": 0, "width": 400, "height": 300}}, "is_on_screen": True}},
                    {{"pid": 42, "window_id": 8, "title": "Window B", "app_name": "TextEdit", "bundle_id": "com.apple.TextEdit", "bounds": {{"x": 20, "y": 20, "width": 400, "height": 300}}, "is_on_screen": True}}
                ], "count": 2, "authoritative_window_ids": [7, 8]
            }}); handled = True
        elif name == "get_window_state" and args.get("window_id") == 8:
            open({pending:?}, "w").write("held")
            while not os.path.exists({release:?}):
                time.sleep(0.01)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
            reply_err(req_id, {{"status": "refused", "refusal": {{"code": "busy", "message": "simulated observe failure"}}}}, "busy"); handled = True
"#,
            pending = dir.join("observe-pending").display().to_string(),
            release = dir.join("observe-release").display().to_string(),
        )
    });
    let (pending, release) = (
        rig.dir.path().join("observe-pending"),
        rig.dir.path().join("observe-release"),
    );

    wait_fake_driver_startup(
        &rig.log,
        rig.engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 8}),
        ),
    )
    .await
    .expect("bind B");
    rig.engine
        .call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        )
        .await
        .expect("bind A");

    let watch = PreviewFrameWatch {
        thread_id: startup_ctx().thread,
        bundle_id: Some("com.apple.TextEdit".into()),
        target: Some("TextEdit".into()),
        ask: ViewerAsk::clamped(Some(480), Some(500)),
    };
    assert_eq!(
        rig.engine.resolve_live_target(&watch).map(|t| t.window_id),
        Some(7)
    );

    let observe_ctx = startup_ctx_from(ctx(
        Some(AppBinding {
            pid: 42,
            window_id: 8,
        }),
        Some(
            json!({"id": "win-b", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1}),
        ),
    ));
    let eng = rig.engine.clone();
    let observe_task = tokio::spawn(async move {
        eng.call(observe_ctx, AppMethod::GetWindowState, json!({}))
            .await
    });

    tokio::time::timeout(Duration::from_secs(10), async {
        while !pending.exists() {
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fake driver did not receive observe for B");
    assert_eq!(
        rig.engine.resolve_live_target(&watch).map(|t| t.window_id),
        Some(8)
    );

    std::fs::write(&release, b"go").unwrap();
    let err = tokio::time::timeout(Duration::from_secs(5), observe_task)
        .await
        .expect("join timeout")
        .expect("join")
        .expect_err("error");
    assert!(!err.code().is_empty());
    assert_eq!(
        rig.engine.resolve_live_target(&watch).map(|t| t.window_id),
        Some(8)
    );
}
