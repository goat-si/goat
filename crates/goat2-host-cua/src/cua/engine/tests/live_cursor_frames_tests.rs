// macOS only: the click below uses screenshot-relative points, which the host refuses with
// "unsupported" off macOS (desktop/target_points.rs UNSUPPORTED_NON_MAC_POINTS).
#[cfg(target_os = "macos")]
#[tokio::test]
async fn live_cursor_hub_drives_fd3_overlay_with_owner_point_settings_and_nonfatal_run_end() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let overlay_log = dir.path().join("overlay.jsonl");
    let extra = format!(
        r#"
        if not hasattr(log_event, "_overlay_started"):
            log_event._overlay_started = True
            import threading
            def watch_overlay():
                try:
                    with os.fdopen(os.dup(3), "r", buffering=1) as ov:
                        for ov_line in ov:
                            with open({overlay_log:?}, "a") as of:
                                of.write(ov_line)
                                of.flush()
                            try:
                                msg = json.loads(ov_line)
                                seq = msg.get("seq", 0)
                                if seq > 0:
                                    os.write(3, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                            except Exception:
                                pass
                except Exception:
                    pass
            threading.Thread(target=watch_overlay, daemon=True).start()
        if name in ("set_agent_cursor_theme", "set_agent_cursor_motion", "set_agent_cursor_badge", "set_agent_cursor_enabled"):
            send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{
                "status": "refused",
                "refusal": {{
                    "code": "facility_unavailable",
                    "facility": "macos_cursor_overlay",
                    "message": "macOS agent cursor overlay is unavailable"
                }}
            }}, "macOS agent cursor overlay is unavailable")}})
            handled = True
        elif name == "get_window_state":
            png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
            send({{"jsonrpc": "2.0", "id": req_id, "result": {{
                "content": [
                    {{"type": "text", "text": "window"}},
                    {{"type": "image", "data": png_b64, "mimeType": "image/png"}}
                ],
                "structuredContent": {{
                    "pid": 42,
                    "window_id": 7,
                    "window_title": "Doc",
                    "snapshot_id": "snap-1",
                    "window_bounds": {{"x": 0, "y": 0, "width": 400, "height": 200}},
                    "screenshot_width": 1,
                    "screenshot_height": 1,
                    "tree_markdown": "- [0] AXWindow \"Doc\"",
                    "elements_complete": True
                }},
                "isError": False
            }}}})
            handled = True
"#,
        overlay_log = overlay_log.display().to_string(),
    );
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        Some(bundle_id),
        &log,
        &extra,
    );
    let exe = write_fake_mcp_executable(dir.path(), "fake-helper-live-cursor", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let launch = DriverLaunch::through(helper, dir.path().join("cua"));
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));
    let hub = crate::cursor::CursorHub::new();
    let phases = hub.phases();
    CuaAppEngine::attach_cursor_hub(&engine, &hub, phases.clone());

    let (settings_tx, settings_rx) =
        tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
    engine.attach_settings(settings_rx);

    // 1. Bind a window and take a screenshot (establishing screenshot pixel dimensions).
    let _ = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind_app");

    let _ = engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("screenshot");

    // 2. Perform a click at (0.5, 0.5) on the 1x1 screenshot: fd 3 must receive scoped acting
    //    + resting with AgentCursorOwner, rising sequence, nested point {fx: 0.5, fy: 0.5},
    //    and cursor settings.
    let _ = engine
        .call(bound_ctx(), AppMethod::Click, json!({"x": 0.5, "y": 0.5}))
        .await
        .expect("click");

    // 3. Toggle settings live: cursorWindowBorder=false + cursorNameLabel=Always must keep
    //    the cursor visible with name label even though cua-driver returned facility_unavailable.
    let next_settings = goat2_contracts::HostSettings {
        cursor_window_border: false,
        cursor_name_label: goat2_contracts::CursorNameLabel::Always,
        ..Default::default()
    };
    settings_tx.send(next_settings).unwrap();

    // Wait for the border=false + showNameLabel=true redraw to land on fd 3.
    let read_overlay_cmds = || -> Vec<Value> {
        std::fs::read_to_string(&overlay_log)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .map(|entry| entry["command"].clone())
            .collect()
    };
    let cmds_after_settings = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let cmds = read_overlay_cmds();
            if cmds.iter().any(|c| {
                c["op"] == json!("show")
                    && c["showCursor"] == json!(true)
                    && c["showBorder"] == json!(false)
                    && c["showNameLabel"] == json!(true)
            }) {
                return cmds;
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("live settings toggle reached fd 3");

    // Verify capture hide used reason="capture".
    assert!(
        cmds_after_settings
            .iter()
            .any(|c| c["op"] == json!("hide") && c["reason"] == json!("capture")),
        "screenshot must send capture hide: {cmds_after_settings:?}"
    );

    // Verify scoped acting & resting commands carried AgentCursorOwner + nested point {fx, fy}.
    let acting = cmds_after_settings
        .iter()
        .find(|c| c["op"] == json!("show") && c["phase"] == json!("acting"))
        .expect("scoped acting show command");
    assert!(acting["identity"]["sequence"].as_u64().unwrap_or(0) >= 1);
    assert!(acting["point"]["fx"].as_f64().is_some());
    assert!(acting["point"]["fy"].as_f64().is_some());
    assert_eq!(acting["showCursor"], json!(true));
    assert_eq!(acting["showBorder"], json!(true));

    let resting = cmds_after_settings
        .iter()
        .find(|c| {
            c["op"] == json!("show") && c["phase"] == json!("resting") && c["identity"].is_object()
        })
        .expect("scoped resting show command");
    assert!(
        resting["identity"]["sequence"].as_u64().unwrap()
            > acting["identity"]["sequence"].as_u64().unwrap()
    );
    assert_eq!(resting["point"], acting["point"]);

    // 4. Finish the run: fd 3 must receive scoped hide with reason="idle" (never a
    //    session-fatal reason like "ended" that would kill McpNativeSession).
    phases.finish_run("run-1");
    let final_cmds = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let cmds = read_overlay_cmds();
            if cmds.iter().any(|c| {
                c["op"] == json!("hide")
                    && c["phase"] == json!("hidden")
                    && c["identity"].is_object()
            }) {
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
        .find(|c| c["op"] == json!("hide") && c["identity"].is_object())
        .expect("scoped run hide");
    assert_eq!(run_hide["reason"], json!("idle"));
    assert_eq!(run_hide["phase"], json!("hidden"));
}

#[cfg(unix)]
#[tokio::test]
async fn bind_only_and_post_screenshot_cleanup_hide_fd3_when_cursor_hub_wired() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let overlay_log = dir.path().join("overlay.jsonl");
    let extra = format!(
        r#"
        if not hasattr(log_event, "_overlay_started"):
            log_event._overlay_started = True
            import threading
            def watch_overlay():
                try:
                    with os.fdopen(os.dup(3), "r", buffering=1) as ov:
                        for ov_line in ov:
                            with open({overlay_log:?}, "a") as of:
                                of.write(ov_line)
                                of.flush()
                            try:
                                msg = json.loads(ov_line)
                                seq = msg.get("seq", 0)
                                if seq > 0:
                                    os.write(3, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                            except Exception:
                                pass
                except Exception:
                    pass
            threading.Thread(target=watch_overlay, daemon=True).start()
        if name == "get_window_state":
            png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
            send({{"jsonrpc": "2.0", "id": req_id, "result": {{
                "content": [
                    {{"type": "text", "text": "window"}},
                    {{"type": "image", "data": png_b64, "mimeType": "image/png"}}
                ],
                "structuredContent": {{
                    "pid": 42,
                    "window_id": 7,
                    "window_title": "Doc",
                    "snapshot_id": "snap-1",
                    "window_bounds": {{"x": 0, "y": 0, "width": 400, "height": 200}},
                    "screenshot_width": 1,
                    "screenshot_height": 1,
                    "tree_markdown": "- [0] AXWindow \"Doc\"",
                    "elements_complete": True
                }},
                "isError": False
            }}}})
            handled = True
"#,
        overlay_log = overlay_log.display().to_string(),
    );
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        Some(bundle_id),
        &log,
        &extra,
    );
    let exe = write_fake_mcp_executable(dir.path(), "fake-helper-bind-cleanup", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let launch = DriverLaunch::through(helper, dir.path().join("cua"));
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));
    let hub = crate::cursor::CursorHub::new();
    let phases = hub.phases();
    CuaAppEngine::attach_cursor_hub(&engine, &hub, phases.clone());

    let read_overlay_cmds = || -> Vec<Value> {
        std::fs::read_to_string(&overlay_log)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .map(|entry| entry["command"].clone())
            .collect()
    };

    // Case A: Bind-only (no click/observe) -> finish_cursor_run("run-1") MUST emit idle hide.
    let _ = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind_app");
    let count_before_run_end = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let cmds = read_overlay_cmds();
            if cmds.iter().any(|c| c["op"] == json!("show")) {
                return cmds.len();
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("bind_app show landed on fd 3");

    phases.finish_run("run-1");
    engine.finish_cursor_run("run-1");

    let cmds_a = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let cmds = read_overlay_cmds();
            if cmds.len() > count_before_run_end
                && cmds[count_before_run_end..]
                    .iter()
                    .any(|c| c["op"] == json!("hide") && c["reason"] == json!("idle"))
            {
                return cmds;
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("bind-only finish_cursor_run emitted idle hide");
    assert!(
        cmds_a[count_before_run_end..]
            .iter()
            .any(|c| c["op"] == json!("hide") && c["reason"] == json!("idle"))
    );

    // Case B: Bind + Screenshot (which pauses phase & restores panel) -> EndForeground MUST emit idle hide.
    let _ = engine
        .call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        )
        .await
        .expect("second bind_app");
    let _ = engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("screenshot");
    let count_before_end_fg = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let cmds = read_overlay_cmds();
            if cmds.last().is_some_and(|c| c["op"] == json!("show")) {
                return cmds.len();
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("post-screenshot restore show landed on fd 3");

    let _ = engine
        .call(bound_ctx(), AppMethod::EndForeground, json!({}))
        .await
        .expect("end_foreground");

    let cmds_b = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let cmds = read_overlay_cmds();
            if cmds.len() > count_before_end_fg
                && cmds[count_before_end_fg..]
                    .iter()
                    .any(|c| c["op"] == json!("hide") && c["reason"] == json!("idle"))
            {
                return cmds;
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("post-screenshot EndForeground emitted idle hide");
    assert!(
        cmds_b[count_before_end_fg..]
            .iter()
            .any(|c| c["op"] == json!("hide") && c["reason"] == json!("idle"))
    );
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bind_overlay_reads_live_settings_under_overlay_bridge_lock() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let overlay_log = dir.path().join("overlay.jsonl");
    let extra = format!(
        r#"
        if not hasattr(log_event, "_overlay_started"):
            log_event._overlay_started = True
            import threading
            def watch_overlay():
                try:
                    with os.fdopen(os.dup(3), "r", buffering=1) as ov:
                        for ov_line in ov:
                            with open({overlay_log:?}, "a") as of:
                                of.write(ov_line)
                                of.flush()
                            try:
                                msg = json.loads(ov_line)
                                seq = msg.get("seq", 0)
                                if seq > 0:
                                    os.write(3, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                            except Exception:
                                pass
                except Exception:
                    pass
            threading.Thread(target=watch_overlay, daemon=True).start()
"#,
        overlay_log = overlay_log.display().to_string(),
    );
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        Some(bundle_id),
        &log,
        &extra,
    );
    let exe = write_fake_mcp_executable(dir.path(), "fake-helper-settings-race", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let launch = DriverLaunch::through(helper, dir.path().join("cua"));
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));
    let (settings_tx, settings_rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings {
        show_agent_cursor: false,
        cursor_window_border: true,
        ..Default::default()
    });
    engine.attach_settings(settings_rx);

    // Start helper via initial bind_app with border enabled.
    let _ = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("initial bind_app");

    let read_overlay_cmds = || -> Vec<Value> {
        std::fs::read_to_string(&overlay_log)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .map(|entry| entry["command"].clone())
            .collect()
    };
    let count_before_race = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let cmds = read_overlay_cmds();
            if cmds.iter().any(|c| c["op"] == json!("show")) {
                return cmds.len();
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("initial bind show landed");

    // Force the exact race ordering:
    // 1. Hold `overlay_bridge` lock while a concurrent bind/show starts on another thread
    //    (so if `show_overlay_for_with_point` read settings before locking, it would capture
    //    `cursor_window_border == true`).
    // 2. While `overlay_bridge` is still held, turn off `cursor_window_border` in settings
    //    and wait until `engine.cursor_config()` reflects `false`.
    // 3. Release `overlay_bridge`: the parked bind/show MUST read the live disabled config
    //    under the lock and NEVER enqueue a stale `show` with `showBorder: true`.
    let bridge_guard = engine.overlay_bridge.lock().unwrap();
    let entered = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let entered_clone = entered.clone();
    let engine_clone = engine.clone();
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
    // Give the thread a brief slice to reach the `overlay_bridge.lock()` wait point.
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
    while engine.cursor_config().cursor_window_border {
        assert!(
            wait_cfg.elapsed() < Duration::from_secs(5),
            "cursor_config never observed border disable while bridge lock held"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        std::thread::sleep(Duration::from_millis(5));
    }

    drop(bridge_guard);
    show_thread.join().expect("show thread finished cleanly");

    // Flush fd 3 via an acked barrier so all commands emitted by the thread + watcher land.
    {
        let inner = engine.inner.lock().await;
        let driver = inner.driver.as_ref().expect("live driver");
        let outcome = driver
            .send_overlay_and_wait(json!({"op": "barrier"}), Duration::from_secs(5))
            .await;
        assert_eq!(outcome, OverlayHideOutcome::Confirmed);
    }

    let after_cmds = read_overlay_cmds();
    let raced = &after_cmds[count_before_race..];
    assert!(
        !raced.iter().any(|c| c["op"] == json!("show")),
        "bind/show parked on overlay_bridge must never emit a stale show after border disable: {raced:?}"
    );
    assert!(
        raced.iter().any(|c| c["op"] == json!("hide")),
        "disabling border must emit hide: {raced:?}"
    );
}

#[tokio::test]
async fn live_frames_engine_gate_enforces_narrowed_full_access_activity_and_exact_target() {
    use super::super::live_frames::{
        FrameGate, LiveControlProvider, LiveTargetInfo, PreviewFrameWatch, ViewerAsk, frame_gate,
    };
    use super::super::private_mode::DisplayMaskPolicy;

    let desk = Arc::new(Desk::default());
    desk.full_access
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let engine = Arc::new(CuaAppEngine::new(None, None, desk.clone()));
    let provider = EngineLiveControlProvider(engine.clone());
    let thread = ThreadId::new("t-narrow");
    let mut call_ctx = ctx(None, None);
    call_ctx.thread = thread.clone();

    // FullAccess auto-admits a lowercase bundle ID on a person-started run without inserting
    // an explicit grant into `live_approved`.
    {
        let mut inner = engine.inner.lock().await;
        engine
            .approved(&mut inner, &call_ctx, "com.apple.notes")
            .await
            .expect("FullAccess must admit lowercase bundle id");
    }
    engine.record_live_target(LiveTargetInfo {
        thread_id: thread.clone(),
        pid: 555,
        window_id: 99,
        app_id: "com.apple.notes".into(),
        bundle_id: Some("com.apple.notes".into()),
        app_name: Some("Notes".into()),
        window_title: Some("Draft".into()),
        updated_at_ms: now_ms(),
    });
    engine.activity_handle().touch_session(&thread);

    let watch = PreviewFrameWatch {
        thread_id: thread.clone(),
        bundle_id: Some("com.apple.notes".into()),
        target: Some("Notes".into()),
        ask: ViewerAsk::clamped(Some(480), Some(500)),
    };
    let mask = DisplayMaskPolicy::default_security(true);

    // Open while FullAccess + live CUA session hold, strictly scoped to the bound admitted app
    // (never an unrestricted `None` wildcard).
    let mut snap = provider.snapshot(&watch).await;
    snap.frames_supported = true;
    match frame_gate(&snap, &mask) {
        FrameGate::Open {
            pid,
            window_id,
            apps,
            ..
        } => {
            assert_eq!(pid, 555);
            assert_eq!(window_id, 99);
            assert_eq!(apps, Some(vec!["com.apple.notes".to_owned()]));
        }
        other => panic!("expected strictly-scoped Open gate, got {other:?}"),
    }

    // Narrowing runtime_mode away from FullAccess during the run MUST immediately close
    // capture with AppNotApproved because no explicit app grant was given.
    desk.full_access
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let mut narrowed = provider.snapshot(&watch).await;
    narrowed.frames_supported = true;
    assert_eq!(
        frame_gate(&narrowed, &mask),
        FrameGate::Closed(goat2_contracts::PreviewFrameNoPicture::AppNotApproved)
    );

    // Restore FullAccess, then simulate a mid-run untrusted steer (`active_run_full_access`
    // flipping to `Some(false)`) WITHOUT any subsequent `engine.call`: BOTH live preview frames
    // AND live control admission MUST immediately fail closed!
    desk.full_access
        .store(true, std::sync::atomic::Ordering::SeqCst);
    *desk.active_run_full_access_override.lock().unwrap() = Some(true);
    let control = EngineDesktopLiveControlProvider(engine.clone());
    assert!(
        crate::cua::live_control::DesktopLiveControlProvider::resolve_admitted_target(
            &control, &thread
        )
        .await
        .is_ok(),
        "live control must admit while active_run_full_access is Some(true)"
    );
    *desk.active_run_full_access_override.lock().unwrap() = Some(false);
    let mut steered = provider.snapshot(&watch).await;
    steered.frames_supported = true;
    assert_eq!(
        frame_gate(&steered, &mask),
        FrameGate::Closed(goat2_contracts::PreviewFrameNoPicture::AppNotApproved),
        "live frames must immediately close when active_run_full_access flips to Some(false)"
    );
    let control_err =
        crate::cua::live_control::DesktopLiveControlProvider::resolve_admitted_target(
            &control, &thread,
        )
        .await
        .expect_err("live control must immediately fail closed after untrusted steer");
    assert_eq!(control_err.code, "not_allowed");
    *desk.active_run_full_access_override.lock().unwrap() = None;

    // Restore FullAccess, then expire CUA activity while the thread run is still open:
    // capture MUST stop so it never outlives the activity that arms physical Esc.
    desk.full_access
        .store(true, std::sync::atomic::Ordering::SeqCst);
    engine.activity_handle().clear_thread(&thread);
    let mut idle = provider.snapshot(&watch).await;
    idle.frames_supported = true;
    assert_eq!(
        frame_gate(&idle, &mask),
        FrameGate::Closed(goat2_contracts::PreviewFrameNoPicture::Stopped)
    );

    // Re-arm activity and ask for an explicitly named target ("Safari") that matches no
    // binding: must resolve to WindowUnknown, never silently pick the sole bound window.
    engine.activity_handle().touch_session(&thread);
    let wrong_label_watch = PreviewFrameWatch {
        thread_id: thread.clone(),
        bundle_id: None,
        target: Some("Safari".into()),
        ask: ViewerAsk::clamped(Some(480), Some(500)),
    };
    let mut wrong_label = provider.snapshot(&wrong_label_watch).await;
    wrong_label.frames_supported = true;
    assert_eq!(
        frame_gate(&wrong_label, &mask),
        FrameGate::Closed(goat2_contracts::PreviewFrameNoPicture::WindowUnknown)
    );

    // Bind a second window (window_id=100) in the same app, then promote window 99 as the
    // latest admitted call target: preview selection must follow window 99, not stay on 100.
    engine.record_live_target(LiveTargetInfo {
        thread_id: thread.clone(),
        pid: 555,
        window_id: 100,
        app_id: "com.apple.notes".into(),
        bundle_id: Some("com.apple.notes".into()),
        app_name: Some("Notes".into()),
        window_title: Some("Second Window".into()),
        updated_at_ms: now_ms(),
    });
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

    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let pending = dir.path().join("observe-pending");
    let release = dir.path().join("observe-release");
    let extra = format!(
        r#"
        if name == "list_windows":
            send({{"jsonrpc": "2.0", "id": req_id, "result": {{
                "content": [{{"type": "text", "text": "windows"}}],
                "structuredContent": {{
                    "windows": [
                        {{"pid": 42, "window_id": 7, "title": "Window A", "app_name": "TextEdit", "bundle_id": "com.apple.TextEdit", "bounds": {{"x": 0, "y": 0, "width": 400, "height": 300}}, "is_on_screen": True}},
                        {{"pid": 42, "window_id": 8, "title": "Window B", "app_name": "TextEdit", "bundle_id": "com.apple.TextEdit", "bounds": {{"x": 20, "y": 20, "width": 400, "height": 300}}, "is_on_screen": True}}
                    ],
                    "count": 2,
                    "authoritative_window_ids": [7, 8]
                }},
                "isError": False
            }}}})
            handled = True
        elif name == "get_window_state" and args.get("window_id") == 8:
            with open({pending:?}, "w") as f:
                f.write("held")
            while not os.path.exists({release:?}):
                time.sleep(0.01)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
            send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{
                "status": "refused",
                "refusal": {{"code": "busy", "message": "simulated observe failure"}}
            }}, "simulated observe failure")}})
            handled = True
"#,
        pending = pending.display().to_string(),
        release = release.display().to_string(),
    );
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        Some(bundle_id),
        &log,
        &extra,
    );
    let exe = write_fake_mcp_executable(dir.path(), "observe-promote", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = Arc::new(CuaAppEngine::new(
        Some(DriverLaunch::through(helper, dir.path().join("cua"))),
        None,
        desk,
    ));

    // Bind window B (8) first, then bind window A (7) so A is initially selected.
    let _bound_b = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 8}),
        ),
    )
    .await
    .expect("bind window B");
    let bound_a = engine
        .call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        )
        .await
        .expect("bind window A");
    let _ = bound_a;

    let watch = PreviewFrameWatch {
        thread_id: startup_ctx().thread,
        bundle_id: Some("com.apple.TextEdit".into()),
        target: Some("TextEdit".into()),
        ask: ViewerAsk::clamped(Some(480), Some(500)),
    };
    assert_eq!(
        engine.resolve_live_target(&watch).map(|t| t.window_id),
        Some(7),
        "window A must be selected initially after binding B then A"
    );

    // Call observe targeting window B while the fake driver holds get_window_state(8).
    let observe_ctx = startup_ctx_from(ctx(
        Some(AppBinding {
            pid: 42,
            window_id: 8,
        }),
        Some(
            json!({"id": "win-b", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1}),
        ),
    ));
    let engine_for_call = engine.clone();
    let observe_task = tokio::spawn(async move {
        engine_for_call
            .call(observe_ctx, AppMethod::GetWindowState, json!({}))
            .await
    });

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !pending.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "fake driver did not receive held observe call for window B"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Window B MUST already be promoted while the driver reply is still pending!
    assert_eq!(
        engine.resolve_live_target(&watch).map(|t| t.window_id),
        Some(8),
        "observe must promote window B before driver dispatch, not on Ok"
    );

    // Release the driver with an error reply: window B must remain promoted.
    std::fs::write(&release, b"go").unwrap();
    let err = tokio::time::timeout(Duration::from_secs(5), observe_task)
        .await
        .expect("observe join timeout")
        .expect("observe task join")
        .expect_err("simulated driver error");
    assert!(!err.code().is_empty());
    assert_eq!(
        engine.resolve_live_target(&watch).map(|t| t.window_id),
        Some(8),
        "failed observe reply must not revert live preview target back to window A"
    );
}
