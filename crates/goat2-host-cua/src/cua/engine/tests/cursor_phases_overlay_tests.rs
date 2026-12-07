#[cfg(unix)]
#[tokio::test]
async fn desktop_cua_actions_emit_cursor_phases_points_and_hub_snapshots() {
    use goat2_contracts::AgentCursorPhase;

    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "list_apps":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"apps": [
                {"pid": 42, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"}
            ]})})
            handled = True
        elif name == "list_windows":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"windows": [
                {"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {"x": 100, "y": 50, "width": 400, "height": 200}}
            ]})})
            handled = True
        elif name == "get_window_state":
            if args.get("include_screenshot"):
                png_1x1 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
                send({"jsonrpc": "2.0", "id": req_id, "result": {
                    "isError": False,
                    "content": [
                        {"type": "text", "text": "window"},
                        {"type": "image", "mimeType": "image/png", "data": png_1x1}
                    ],
                    "structuredContent": {
                        "pid": 42,
                        "window_id": 7,
                        "window_title": "Doc",
                        "snapshot_id": "snap-1",
                        "window_bounds": {"x": 100, "y": 50, "width": 400, "height": 200},
                        "screenshot_width": 1,
                        "screenshot_height": 1,
                        "screenshot_scale": 1.0,
                        "capture_id": "cap-1"
                    }
                }})
            else:
                send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({
                    "pid": 42,
                    "window_id": 7,
                    "window_title": "Doc",
                    "snapshot_id": "snap-1",
                    "window_bounds": {"x": 100, "y": 50, "width": 400, "height": 200},
                    "tree_markdown": "- [0] AXWindow \"Doc\"\n  - [1] AXButton \"Save\"",
                    "elements_complete": True,
                    "elements": [
                        {"element_index": 0, "element_token": "tok-win", "role": "AXWindow", "label": "Doc", "frame": {"x": 100, "y": 50, "w": 400, "h": 200}},
                        {"element_index": 1, "parent_index": 0, "element_token": "tok-save", "role": "AXButton", "label": "Save", "actions": ["AXPress"], "frame": {"x": 180, "y": 90, "w": 40, "h": 20}}
                    ]
                })})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "fake-driver-cursor-phases-hub", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);

    let hub = crate::cursor::CursorHub::new();
    let flusher = tokio::spawn(hub.clone().run());
    let (_, mut hub_rx) = hub.subscribe(&ThreadId::new("thread-1"));
    let recorded = Arc::new(std::sync::Mutex::new(
        Vec::<crate::cursor::CursorPhaseEvent>::new(),
    ));
    let rec_sink = recorded.clone();
    let hub_sink = hub.clone();
    let phases = ScreenCursorPhases::new(move |event| {
        rec_sink.lock().unwrap().push(event.clone());
        if !event.overlay_only {
            hub_sink.publish(event.thread_id, event.snapshot);
        }
    });

    let engine = CuaAppEngine::new(Some(launch), None, desk).with_cursor_phases(phases);

    let make_ctx = |call_id: u64, binding, target_ref| AppCallCtx {
        binding_hints: crate::screen::ScreenBindingHints::default(),
        thread: ThreadId::new("thread-1"),
        run_id: RunId::new("run-1"),
        turn_id: "turn-1".into(),
        cell_id: "cell-1".into(),
        call_id,
        binding,
        target_ref,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + Duration::from_secs(10),
    };
    let app_binding = Some(AppBinding {
        pid: 42,
        window_id: 7,
    });
    let app_ref = Some(json!({
        "kind": "app",
        "environmentId": "thread-1",
        "runId": "run-1",
        "turnId": "turn-1",
        "id": "target-1",
        "generation": 1
    }));

    // 1. Bind the window.
    let _ = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx_from(make_ctx(1, None, None)),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind_app");

    // 2. Observe populates element frames and emits Thinking -> Resting.
    let obs = engine
        .call(
            make_ctx(2, app_binding, app_ref.clone()),
            AppMethod::GetAccessibilityTree,
            json!({}),
        )
        .await
        .expect("observe");
    let save_ref = obs.value["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "Save")
        .unwrap()["ref"]
        .clone();

    // 3. Click on the observed Save button emits Thinking -> Acting(0.25, 0.25) -> Resting.
    let _ = engine
        .call(
            make_ctx(3, app_binding, app_ref.clone()),
            AppMethod::Click,
            json!({"elementRef": save_ref}),
        )
        .await
        .expect("click Save");

    // 4. Screenshot hides the cursor with Capture reason.
    let _ = engine
        .call(
            make_ctx(4, app_binding, app_ref.clone()),
            AppMethod::Screenshot,
            json!({}),
        )
        .await
        .expect("screenshot");

    // 5. Subsequent TypeText after Screenshot resumes on a higher generation.
    let _ = engine
        .call(
            make_ctx(5, app_binding, app_ref.clone()),
            AppMethod::TypeText,
            json!({"text": "hello"}),
        )
        .await
        .expect("type_text");

    // 6. EndForeground hides the cursor with Ended reason.
    let _ = engine
        .call(
            make_ctx(6, app_binding, app_ref),
            AppMethod::EndForeground,
            json!({}),
        )
        .await
        .expect("end_foreground");

    let events = recorded.lock().unwrap().clone();
    let summary: Vec<(u64, AgentCursorPhase, Option<CursorHideReason>)> = events
        .iter()
        .map(|e| {
            (
                e.snapshot.identity.generation,
                e.snapshot.phase.clone(),
                e.hide_reason,
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            (1, AgentCursorPhase::Thinking, None),
            (1, AgentCursorPhase::Resting, None),
            (1, AgentCursorPhase::Thinking, None),
            (1, AgentCursorPhase::Acting, None),
            (1, AgentCursorPhase::Resting, None),
            (1, AgentCursorPhase::Hidden, Some(CursorHideReason::Capture)),
            (2, AgentCursorPhase::Thinking, None),
            (2, AgentCursorPhase::Acting, None),
            (2, AgentCursorPhase::Resting, None),
            (2, AgentCursorPhase::Hidden, Some(CursorHideReason::Ended)),
        ],
        "unexpected cursor phase sequence: {summary:?}"
    );
    // Verify the Acting event carried the exact normalized Save button center (0.25, 0.25).
    assert_eq!(
        events[3].snapshot.point,
        Some(AgentCursorPoint { fx: 0.25, fy: 0.25 })
    );

    // Verify CursorHub fanned out live frames to thread subscribers and cleared replay on end.
    let mut received = Vec::new();
    while let Ok(Some(frame)) =
        tokio::time::timeout(Duration::from_millis(120), hub_rx.recv()).await
    {
        received.push(frame);
    }
    assert!(
        !received.is_empty(),
        "CursorHub subscriber must receive snapshots"
    );
    assert_eq!(received.last().unwrap().phase, AgentCursorPhase::Hidden);
    let (replay, _) = hub.subscribe(&ThreadId::new("thread-1"));
    assert!(replay.is_empty(), "ended target leaves no stale replay");
    flusher.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn desktop_cua_cursor_phases_handle_emergency_stop_pause_and_approval_wait() {
    use goat2_contracts::AgentCursorPhase;

    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "list_apps":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"apps": [
                {"pid": 42, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"},
                {"pid": 43, "bundle_id": "com.apple.Notes", "name": "Notes"}
            ]})})
            handled = True
        elif name == "list_windows":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"windows": [
                {"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 400, "height": 200}},
                {"pid": 43, "window_id": 8, "title": "Note", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 400, "height": 200}}
            ]})})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "fake-driver-cursor-lifecycle", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);

    let recorded = Arc::new(std::sync::Mutex::new(
        Vec::<crate::cursor::CursorPhaseEvent>::new(),
    ));
    let sink = recorded.clone();
    let phases = ScreenCursorPhases::new(move |event| {
        sink.lock().unwrap().push(event);
    });
    let engine = CuaAppEngine::new(Some(launch), None, desk.clone());
    engine.set_cursor_phases(phases);

    let make_ctx = |call_id: u64, binding, target_ref| AppCallCtx {
        binding_hints: crate::screen::ScreenBindingHints::default(),
        thread: ThreadId::new("thread-1"),
        run_id: RunId::new("run-1"),
        turn_id: "turn-1".into(),
        cell_id: "cell-1".into(),
        call_id,
        binding,
        target_ref,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + Duration::from_secs(10),
    };
    let app_binding = Some(AppBinding {
        pid: 42,
        window_id: 7,
    });
    let app_ref = Some(json!({
        "kind": "app",
        "environmentId": "thread-1",
        "runId": "run-1",
        "turnId": "turn-1",
        "id": "target-1",
        "generation": 1
    }));

    let _ = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx_from(make_ctx(1, None, None)),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind");

    let _ = engine
        .call(
            make_ctx(2, app_binding, app_ref.clone()),
            AppMethod::PressKey,
            json!({"key": "a"}),
        )
        .await
        .expect("press_key");

    // 1. Emergency stop hides cursor immediately and allows resumable recovery after resume.
    let _ = engine.emergency_stop_esc().await;
    assert!(engine.resume_from_emergency_stop());

    // 2. Next input resumes on generation 2.
    let _ = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx_from(make_ctx(3, app_binding, app_ref.clone())),
            AppMethod::PressKey,
            json!({"key": "b"}),
        ),
    )
    .await
    .expect("press_key after resume");

    // 3. Human-input pause followed by an input hides cursor with HumanInput.
    let now = now_ms();
    engine.pause().human_input(now, &[(now, None)]);
    let err = engine
        .call(
            make_ctx(4, app_binding, app_ref.clone()),
            AppMethod::PressKey,
            json!({"key": "c"}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "screen_paused");

    // 4. Person resumes -> next input resumes on generation 3.
    desk.resumed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = engine
        .call(
            make_ctx(5, app_binding, app_ref.clone()),
            AppMethod::PressKey,
            json!({"key": "d"}),
        )
        .await
        .expect("press_key after human resume");

    // 5. Approval wait on another app in the same thread hides cursor with Idle.
    *desk.answer.lock().unwrap() = None;
    let err = engine
        .call(
            make_ctx(6, None, None),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.Notes", "window_id": 8}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "app_needs_approval");

    let summary: Vec<(u64, AgentCursorPhase, Option<CursorHideReason>)> = recorded
        .lock()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e.snapshot.identity.generation,
                e.snapshot.phase.clone(),
                e.hide_reason,
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            (1, AgentCursorPhase::Thinking, None),
            (1, AgentCursorPhase::Acting, None),
            (1, AgentCursorPhase::Resting, None),
            (1, AgentCursorPhase::Hidden, Some(CursorHideReason::Ended)),
            (2, AgentCursorPhase::Thinking, None),
            (2, AgentCursorPhase::Acting, None),
            (2, AgentCursorPhase::Resting, None),
            (
                2,
                AgentCursorPhase::Hidden,
                Some(CursorHideReason::HumanInput)
            ),
            (3, AgentCursorPhase::Thinking, None),
            (3, AgentCursorPhase::Acting, None),
            (3, AgentCursorPhase::Resting, None),
            (3, AgentCursorPhase::Hidden, Some(CursorHideReason::Idle)),
        ],
        "unexpected lifecycle cursor sequence: {summary:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn overlay_show_fires_on_bind_observe_screenshot_restore_and_input_with_cursor_sync() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let overlay_dir = dir.path().join("overlays");
    std::fs::create_dir_all(&overlay_dir).unwrap();
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=";
    let extra = format!(
        r#"
        if not hasattr(log_event, "_overlay_started"):
            log_event._overlay_started = True
            import threading
            def watch_overlay():
                try:
                    per_pid_log = os.path.join({overlay_dir:?}, f"overlay-{{os.getpid()}}.jsonl")
                    ov_fd = overlay_fd()
                    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as ov:
                        for ov_line in ov:
                            with open(per_pid_log, "a") as of:
                                of.write(ov_line)
                                of.flush()
                            try:
                                msg = json.loads(ov_line)
                                seq = msg.get("seq", 0)
                                if seq > 0:
                                    os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                            except Exception:
                                pass
                except Exception:
                    pass
            threading.Thread(target=watch_overlay, daemon=True).start()
        if name == "get_window_state":
            structured = {{
                "pid": 42,
                "window_id": 7,
                "window_title": "Doc",
                "window_bounds": {{"x": 0, "y": 0, "w": 400, "h": 300}},
                "screenshot_width": 1,
                "screenshot_height": 1,
                "tree_markdown": "- [0] AXWindow \"Doc\"",
                "elements_complete": True,
                "snapshot_id": "snap-1",
                "elements": [
                    {{"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc", "frame": {{"x": 0, "y": 0, "w": 400, "h": 300}}}}
                ],
            }}
            content = [
                {{"type": "text", "text": "window"}},
                {{"type": "image", "mimeType": "image/png", "data": "{png_b64}"}},
            ]
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result(structured, content)}})
            handled = True
"#,
        overlay_dir = overlay_dir.display().to_string(),
        png_b64 = png_b64,
    );
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        Some(bundle_id),
        &log,
        &extra,
    );
    let exe = write_fake_mcp_executable(dir.path(), "fake-helper-overlay", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let launch = DriverLaunch::through(helper, dir.path().join("cua"));
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    // 1. bind_app -> starts driver, syncs cursor, and shows overlay with statusText.
    let bound_reply = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind_app");
    assert_eq!(bound_reply.value["binding"]["windowId"], json!(7));

    // 2. get_window_state -> keeps overlay shown.
    let _ = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("get_window_state");

    // 3. screenshot -> hides overlay + cursor during capture, then restores BOTH after capture.
    let shot = engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("screenshot");

    // 4. click -> shows overlay with acting phase + action statusText.
    let element_ref = shot.value["elements"][0]["ref"].clone();
    let _ = engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": element_ref}),
        )
        .await
        .expect("click");

    // 5. While CUA is paused, observe is refused at once and keeps the overlay hidden.
    engine.pause().human_input(
        now_ms(),
        &[(now_ms(), Some(super::super::input_log::InputKind::Keyboard))],
    );
    let paused = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect_err("get_window_state while paused is refused");
    assert_eq!(paused.code(), "screen_paused");
    assert!(paused.nothing_sent());

    // Wait boundedly for the active helper process's dedicated fd 3 log to flush all 6 commands
    // (isolated per helper PID so an earlier driver restart's shutdown `hide` cannot race).
    let overlay_cmds = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(entries) = std::fs::read_dir(&overlay_dir) {
                for entry in entries.flatten() {
                    let Ok(raw) = std::fs::read_to_string(entry.path()) else {
                        continue;
                    };
                    let parsed: Vec<Value> = raw
                        .lines()
                        .filter_map(|l| serde_json::from_str(l).ok())
                        .collect();
                    let has_click_acting = parsed
                        .iter()
                        .any(|e| e["command"]["op"] == "show" && e["command"]["phase"] == "acting");
                    // bind(show) + observe(show) + screenshot(hide + show) + click(acting + resting) + paused-observe(hide) = 7
                    if has_click_acting && parsed.len() >= 7 {
                        return parsed;
                    }
                }
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("overlay commands logged over fd 3");

    let ops: Vec<(&str, Option<&str>, Option<&str>)> = overlay_cmds
        .iter()
        .map(|entry| {
            let cmd = &entry["command"];
            (
                cmd["op"].as_str().unwrap_or(""),
                cmd["phase"].as_str(),
                cmd["statusText"].as_str(),
            )
        })
        .collect();
    assert_eq!(ops[0].0, "show", "bind_app must show overlay: {ops:?}");
    assert_eq!(
        ops[1].0, "show",
        "get_window_state must show overlay: {ops:?}"
    );
    assert_eq!(
        ops[2].0, "hide",
        "screenshot must hide overlay before capture: {ops:?}"
    );
    assert_eq!(
        ops[3].0, "show",
        "screenshot must restore overlay after capture: {ops:?}"
    );
    assert_eq!(ops[4].0, "show", "click must show overlay: {ops:?}");
    assert_eq!(
        ops[4].1,
        Some("acting"),
        "click overlay phase must be acting: {ops:?}"
    );
    assert_eq!(
        ops[5].0, "show",
        "click completion must transition overlay to resting: {ops:?}"
    );
    assert_eq!(
        ops[5].1,
        Some("resting"),
        "click completion phase must be resting: {ops:?}"
    );
    assert_eq!(
        ops[6].0, "hide",
        "observe while paused must keep overlay hidden: {ops:?}"
    );

    for entry in overlay_cmds.iter().filter(|e| e["command"]["op"] == "show") {
        let cmd = &entry["command"];
        assert_eq!(cmd["windowId"], json!(7));
        assert_eq!(cmd["pid"], json!(42));
        assert_eq!(cmd["showBorder"], json!(true));
        assert_eq!(cmd["escEnabled"], json!(true));
        let status = cmd["statusText"].as_str().unwrap_or("");
        assert!(!status.is_empty(), "statusText must be non-empty: {cmd}");
        assert!(
            status.contains("TextEdit"),
            "statusText must name the controlled app: {status}"
        );
        assert!(
            !status.contains("Esc to stop"),
            "Rust host must leave the Esc/Stop-in-GOAT hint to Overlay.swift's escapeAvailable check: {status}"
        );
    }

    // Verify cursor setup + screenshot hide/restore sequence on MCP wire.
    let logged: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(logged.iter().any(|e| e["tool"] == "set_agent_cursor_theme"));
    assert!(
        logged
            .iter()
            .any(|e| e["tool"] == "set_agent_cursor_motion")
    );
    assert!(logged.iter().any(|e| e["tool"] == "set_agent_cursor_badge"));
    let enabled_seq: Vec<bool> = logged
        .iter()
        .filter(|e| e["tool"] == "set_agent_cursor_enabled")
        .filter_map(|e| e["args"]["enabled"].as_bool())
        .collect();
    assert!(
        !enabled_seq.is_empty() && enabled_seq.iter().all(|enabled| !enabled),
        "helper-owned cursor must never enable the driver overlay: {enabled_seq:?}"
    );
}

/// Merge point (N5 x L3b): N5 gates every helper show (phase events, settings redraws,
/// direct shows, post-input resting) on current_overlay_suppression; L3b's fail-closed
/// conditions must be part of it, or a cursor event would redraw a redacted overlay.
#[test]
fn l3b_privacy_conditions_suppress_every_n5_overlay_show() {
    use std::sync::atomic::Ordering;
    let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
    assert_eq!(engine.current_overlay_suppression(), None);
    assert!(
        engine
            .build_overlay_show_command(7, 42, "app", "thinking", None)
            .is_some()
    );
    engine.capture_cancel_dirty.store(true, Ordering::SeqCst);
    assert_eq!(
        engine.current_overlay_suppression(),
        Some(OverlaySuppression::CaptureCancelled)
    );
    assert!(
        engine
            .build_overlay_show_command(7, 42, "app", "thinking", None)
            .is_none()
    );
    engine.capture_cancel_dirty.store(false, Ordering::SeqCst);
    engine.unconfirmed_stop_fenced.store(true, Ordering::SeqCst);
    assert_eq!(
        engine.current_overlay_suppression(),
        Some(OverlaySuppression::StopUnconfirmed)
    );
    engine
        .unconfirmed_stop_fenced
        .store(false, Ordering::SeqCst);
    engine.secure_input_override.store(true, Ordering::Release);
    assert_eq!(
        engine.current_overlay_suppression(),
        Some(OverlaySuppression::SecureInput)
    );
    assert_eq!(
        OverlaySuppression::SecureInput.hide_reason(),
        "secure_input"
    );
    assert!(
        engine
            .build_overlay_show_command(7, 42, "app", "thinking", None)
            .is_none()
    );
}
