#[cfg(unix)]
#[tokio::test]
async fn screen_binding_cua_bind_by_mention_id_resolves_and_preserves_approval_gate() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("driver.log");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let script =
        fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, Some(bundle_id), &log, "");
    let exe = write_fake_mcp_executable(dir.path(), "fake-helper-mention-bind", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let launch = DriverLaunch::through(helper, dir.path().join("cua"));
    let desk = Arc::new(Desk::default());
    // Deny approval on first attempt to prove mentionId NEVER bypasses CUA approval!
    *desk.answer.lock().unwrap() = Some(AppAnswer::Deny);
    let engine = CuaAppEngine::new(Some(launch), None, desk.clone());

    let hints = crate::screen::ScreenBindingHints::from_context_records(&[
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
    let mut call_ctx = ctx(None, None);
    call_ctx.binding_hints = hints;

    // 1. Unknown mentionId is refused with unsupported (before approval/driver).
    let err = engine
        .call(
            call_ctx.clone(),
            AppMethod::BindApp,
            json!({"mentionId": "win_missing"}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "unsupported");
    assert!(err.nothing_sent());

    // 2. Mismatched bundleId fails closed with invalid_argument.
    let err = engine
        .call(
            call_ctx.clone(),
            AppMethod::BindApp,
            json!({"mentionId": "win_te", "bundleId": "com.evil.Other"}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "invalid_argument");
    assert!(err.nothing_sent());

    // 3. Mismatched windowId fails closed with invalid_argument.
    let err = engine
        .call(
            call_ctx.clone(),
            AppMethod::BindApp,
            json!({"mentionId": "win_te", "windowId": 999}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "invalid_argument");
    assert!(err.nothing_sent());

    // 4. Valid window mentionId still hits CUA approval gate (denied while desk returns Deny).
    let err = engine
        .call(
            call_ctx.clone(),
            AppMethod::BindApp,
            json!({"mentionId": "win_te"}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "app_denied");
    assert!(err.nothing_sent());

    // 5. On a new run where the person approves, valid window mentionId binds authoritative
    // bundle_id + window_id.
    *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
    call_ctx.run_id = RunId::new("run-2");
    let bound = engine
        .call(
            call_ctx.clone(),
            AppMethod::BindApp,
            json!({"mentionId": "win_te"}),
        )
        .await
        .expect("approved window mentionId should bind");
    assert_eq!(bound.value["binding"]["windowId"], json!(7));

    // 6. Valid app mentionId + window_id also binds once approved, while mismatched bundleId fails.
    let err = engine
        .call(
            call_ctx.clone(),
            AppMethod::BindApp,
            json!({"mentionId": "app_te", "bundleId": "com.other.App", "window_id": 7}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "invalid_argument");

    let bound_app = engine
        .call(
            call_ctx,
            AppMethod::BindApp,
            json!({"mentionId": "app_te", "window_id": 7}),
        )
        .await
        .expect("approved app mentionId + window_id should bind");
    assert_eq!(bound_app.value["binding"]["windowId"], json!(7));
}

#[cfg(unix)]
#[tokio::test]
async fn screenshot_waits_for_overlay_hide_ack_before_get_window_state_and_does_not_hang_on_timeout()
 {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let events_log = dir.path().join("timing.jsonl");
    let ready_file = dir.path().join("ack.ready");
    let ack_mode = dir.path().join("ack.mode");
    std::fs::write(&ack_mode, "delay\n").unwrap();
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=";
    let extra = format!(
        r#"
        if not hasattr(log_event, "_ack_started"):
            log_event._ack_started = True
            import threading
            def watch_overlay_ack():
                try:
                    ov_fd = overlay_fd()
                    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as ov:
                        with open({ready_file:?}, "w") as rf:
                            rf.write("ready\n")
                            rf.flush()
                        fail_once_done = False
                        for ov_line in ov:
                            msg = json.loads(ov_line)
                            seq = msg.get("seq", 0)
                            cmd = msg.get("command", {{}})
                            if cmd.get("op") == "hide" and seq > 0:
                                mode = open({ack_mode:?}).read().strip()
                                if mode == "delay":
                                    time.sleep(0.02)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
                                    with open({events_log:?}, "a") as ef:
                                        ef.write(json.dumps({{"event": "ack_sent", "seq": seq, "t": time.monotonic()}}) + "\n")
                                        ef.flush()
                                    os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                                elif mode == "negative":
                                    os.write(ov_fd, (json.dumps({{"ack": seq, "ok": False}}) + "\n").encode())
                                elif mode == "close":
                                    os.close(ov_fd)
                                    return
                                elif mode == "fail_once":
                                    if not fail_once_done:
                                        fail_once_done = True
                                        os.write(ov_fd, (json.dumps({{"ack": seq, "ok": False}}) + "\n").encode())
                                    else:
                                        with open({events_log:?}, "a") as ef:
                                            ef.write(json.dumps({{"event": "retry_ack_sent", "seq": seq, "t": time.monotonic()}}) + "\n")
                                            ef.flush()
                                        os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                except Exception:
                    pass
            threading.Thread(target=watch_overlay_ack, daemon=True).start()
        if name == "get_window_state":
            if args.get("include_screenshot"):
                with open({events_log:?}, "a") as ef:
                    ef.write(json.dumps({{"event": "get_window_state", "t": time.monotonic()}}) + "\n")
                    ef.flush()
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
        ready_file = ready_file.display().to_string(),
        ack_mode = ack_mode.display().to_string(),
        events_log = events_log.display().to_string(),
        png_b64 = png_b64,
    );
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        Some(bundle_id),
        &log,
        &extra,
    );
    let exe = write_fake_mcp_executable(dir.path(), "fake-helper-ack-order", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let launch = DriverLaunch::through(helper, dir.path().join("cua"));
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);
    let events_seen = Arc::new(std::sync::Mutex::new(Vec::<
        goat2_host_screen::cursor::CursorPhaseEvent,
    >::new()));
    let sink = events_seen.clone();
    engine.set_cursor_phases(ScreenCursorPhases::new(move |event| {
        sink.lock().unwrap().push(event)
    }));

    // Generous ack timeout for the ordering sub-test so CPU load can never cause a spurious timeout.
    *engine.overlay_hide_ack_timeout.write().unwrap() = Duration::from_secs(2);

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
    let wait_ready = std::time::Instant::now();
    while !ready_file.exists() {
        assert!(
            wait_ready.elapsed() < Duration::from_secs(10),
            "fd 3 ack watcher never became ready"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let _ = engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("screenshot with delayed ack");

    let events: Vec<Value> = std::fs::read_to_string(&events_log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let ack_idx = events
        .iter()
        .position(|e| e["event"] == "ack_sent")
        .expect("ack_sent recorded");
    let shot_idx = events
        .iter()
        .position(|e| e["event"] == "get_window_state")
        .expect("get_window_state recorded");
    assert!(
        ack_idx < shot_idx,
        "get_window_state must wait for overlay hide ack before capturing: {events:?}"
    );

    // 2. A negative ack (`ok: false`) triggers one retry before capturing (v1 parity).
    std::fs::write(&ack_mode, "fail_once\n").unwrap();
    let _ = engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("screenshot succeeds when capture hide retry confirms");
    let events_after_retry: Vec<Value> = std::fs::read_to_string(&events_log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(
        events_after_retry
            .iter()
            .any(|e| e["event"] == "retry_ack_sent"),
        "retry_ack_sent must be recorded before second capture: {events_after_retry:?}"
    );
    let shot_count_before_silent = events_after_retry
        .iter()
        .filter(|e| e["event"] == "get_window_state")
        .count();

    // 3. If both the initial hide and its single retry fail to confirm (silent timeout),
    //    screenshot MUST fail closed (`cursor_hide_unconfirmed`, Effect::NotSent) without
    //    ever calling `get_window_state` (v1 ComputerUseCaptureHide.ts:8-31).
    *engine.overlay_hide_ack_timeout.write().unwrap() = Duration::from_millis(80);
    std::fs::write(&ack_mode, "silent\n").unwrap();
    let started = std::time::Instant::now();
    let err = engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect_err("screenshot must fail closed when fd 3 hide ack times out");
    assert_eq!(err.code(), "cursor_hide_unconfirmed");
    assert_eq!(err.effect(), Effect::NotSent);
    assert!(
        started.elapsed() >= Duration::from_millis(120)
            && started.elapsed() < Duration::from_secs(5),
        "expected bounded initial+retry hide wait (~160ms), elapsed {:?}",
        started.elapsed()
    );
    let shot_count_after_silent = std::fs::read_to_string(&events_log)
        .unwrap()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|e| e["event"] == "get_window_state")
        .count();
    assert_eq!(
        shot_count_after_silent, shot_count_before_silent,
        "get_window_state must NEVER be called when fd 3 hide confirmation fails"
    );
    // A refused capture leaves the agent cursor where it was (no capture pause before the
    // hide is confirmed), and neither a negative ack nor a closed overlay channel captures.
    // A tracked call first makes this thread's cursor target live, so a capture pause would
    // show up as a Hidden(Capture) phase event.
    engine
        .call(bound_ctx(), AppMethod::GetAccessibilityTree, json!({}))
        .await
        .expect("activate cursor");
    let tracked = events_seen.lock().unwrap().len();
    assert!(
        tracked > 0,
        "the tracked call must emit cursor phase events"
    );
    for mode in ["negative", "close"] {
        std::fs::write(&ack_mode, format!("{mode}\n")).unwrap();
        let error = engine
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
            .unwrap_err();
        assert_eq!(error.code(), "cursor_hide_unconfirmed", "mode {mode}");
        let seen = events_seen.lock().unwrap();
        assert!(
            !seen[tracked..]
                .iter()
                .any(|e| e.hide_reason == Some(CursorHideReason::Capture)),
            "refused capture paused the agent cursor in mode {mode}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(&events_log)
            .unwrap()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|e| e["event"] == "get_window_state")
            .count(),
        shot_count_before_silent,
        "a negative ack or closed channel must never capture"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn fd3_human_input_never_pauses_engine_or_interrupts_the_helper() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let overlay_dir = dir.path().join("overlays");
    std::fs::create_dir_all(&overlay_dir).unwrap();
    let ready = dir.path().join("hi.ready");
    let trigger_real = dir.path().join("hi-real.trigger");
    let sent_real = dir.path().join("hi-real.sent");
    let extra = format!(
        r#"
        if not hasattr(log_event, "_hi_started"):
            log_event._hi_started = True
            import threading
            def watch_overlay():
                try:
                    ov_fd = overlay_fd()
                    per_pid_log = os.path.join({overlay_dir:?}, f"overlay-{{os.getpid()}}.jsonl")
                    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as ov:
                        with open({ready:?}, "w") as rf:
                            rf.write(str(os.getpid()))
                            rf.flush()
                        for ov_line in ov:
                            with open(per_pid_log, "a") as of:
                                of.write(ov_line)
                                of.flush()
                            msg = json.loads(ov_line)
                            seq = msg.get("seq", 0)
                            cmd = msg.get("command", {{}})
                            if cmd.get("op") == "barrier_goatcua1" and seq > 0:
                                # Write GOATCUA1-tagged event BEFORE ack on the same FIFO overlay
                                # socket so receiving the ack proves the reader processed it.
                                os.write(ov_fd, (json.dumps({{"humanInput": {{"source": "pointer", "ageMs": 5, "userData": {tag}}}}}) + "\n").encode())
                                os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                except Exception:
                    pass
            def watch_hi():
                while not os.path.exists({trigger_real:?}):
                    time.sleep(0.01)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
                os.write(overlay_fd(), (json.dumps({{"humanInput": {{"source": "pointer", "ageMs": 5}}}}) + "\n").encode())
                open({sent_real:?}, "w").close()
            threading.Thread(target=watch_overlay, daemon=True).start()
            threading.Thread(target=watch_hi, daemon=True).start()
"#,
        overlay_dir = overlay_dir.display().to_string(),
        ready = ready.display().to_string(),
        trigger_real = trigger_real.display().to_string(),
        sent_real = sent_real.display().to_string(),
        tag = super::super::driver::DRIVER_EVENT_USER_DATA_TAG,
    );
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        Some(bundle_id),
        &log,
        &extra,
    );
    let exe = write_fake_mcp_executable(dir.path(), "fake-helper-hi", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let launch = DriverLaunch::through(helper, dir.path().join("cua"));
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    // Bind + press_key so the input lease judging window is active.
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
    let wait_ready = std::time::Instant::now();
    while !ready.exists()
        || std::fs::read_to_string(&ready).ok()
            != std::fs::read_to_string(log.with_extension("initialize-ready")).ok()
    {
        assert!(wait_ready.elapsed() < Duration::from_secs(10));
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let _ = engine
        .call(bound_ctx(), AppMethod::PressKey, json!({"key": "a"}))
        .await
        .expect("press_key opens judging window");

    // 1. GOATCUA1-tagged event must NOT pause the engine (synchronized via same-socket ack barrier).
    let outcome = {
        let inner = engine.inner.lock().await;
        let driver = inner.driver.as_ref().expect("active driver");
        driver
            .send_overlay_and_wait(json!({"op": "barrier_goatcua1"}), Duration::from_secs(5))
            .await
    };
    assert_eq!(outcome, OverlayHideOutcome::Confirmed);
    assert!(
        !engine.pause().is_paused(),
        "GOATCUA1-tagged event must never pause CUA"
    );

    // 2. A person's real humanInput never pauses the engine (GOAT 1 parity, owner 2026-12-03:
    //    moving the mouse elsewhere must not stop background work) and sends no hide with
    //    reason=human_input, which makes the helper interrupt its in-flight native work. The
    //    barrier's ack comes after the humanInput line on the same fd 3 socket, so the reader
    //    has handled it when the ack arrives.
    std::fs::write(&trigger_real, "go\n").unwrap();
    let wait_sent = std::time::Instant::now();
    while !sent_real.exists() {
        assert!(wait_sent.elapsed() < Duration::from_secs(10));
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let outcome = {
        let inner = engine.inner.lock().await;
        let driver = inner.driver.as_ref().expect("active driver");
        driver
            .send_overlay_and_wait(json!({"op": "barrier_goatcua1"}), Duration::from_secs(5))
            .await
    };
    assert_eq!(outcome, OverlayHideOutcome::Confirmed);
    assert!(
        !engine.pause().is_paused(),
        "a person's ordinary input must not pause computer use"
    );
    let interrupted = std::fs::read_dir(&overlay_dir)
        .unwrap()
        .flatten()
        .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
        .flat_map(|raw| {
            raw.lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .collect::<Vec<_>>()
        })
        .any(|e| e["command"]["op"] == "hide" && e["command"]["reason"] == "human_input");
    assert!(
        !interrupted,
        "no hide with reason=human_input reaches the helper"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn fd3_person_stop_triggers_during_bound_session_without_input_lease() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let ready = dir.path().join("esc.ready");
    let trigger = dir.path().join("esc.trigger");
    let extra = format!(
        r#"
        if not hasattr(log_event, "_bound_esc_started"):
            log_event._bound_esc_started = True
            import threading
            def watch_esc():
                with open({ready:?}, "w") as rf:
                    rf.write("ready\n")
                    rf.flush()
                while not os.path.exists({trigger:?}):
                    time.sleep(0.01)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
                os.write(overlay_fd(), b'{{"personStop":"person_panic_chord"}}\n')
            threading.Thread(target=watch_esc, daemon=True).start()
        if name == "get_window_state":
            structured = {{
                "pid": 42,
                "window_id": 7,
                "window_title": "Doc",
                "window_bounds": {{"x": 0, "y": 0, "w": 400, "h": 300}},
                "tree_markdown": "- [0] AXWindow \"Doc\"",
                "elements_complete": True,
                "snapshot_id": "snap-1",
                "elements": [
                    {{"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc", "frame": {{"x": 0, "y": 0, "w": 400, "h": 300}}}}
                ],
            }}
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result(structured)}})
            handled = True
"#,
        ready = ready.display().to_string(),
        trigger = trigger.display().to_string(),
    );
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        Some(bundle_id),
        &log,
        &extra,
    );
    let exe = write_fake_mcp_executable(dir.path(), "fake-helper-bound-esc", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let launch = DriverLaunch::through(helper, dir.path().join("cua"));
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    // Bind + observe only (NO input call, so active_until == 0 and no call is in flight).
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
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("get_window_state");
    assert_eq!(
        engine
            .active_until
            .load(std::sync::atomic::Ordering::Acquire),
        0,
        "observe-only session has no input lease"
    );
    let wait_ready = std::time::Instant::now();
    while !ready.exists() {
        assert!(wait_ready.elapsed() < Duration::from_secs(10));
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    std::fs::write(&trigger, "go\n").unwrap();
    let wait_stop = std::time::Instant::now();
    while !engine.is_emergency_stopped() {
        assert!(
            wait_stop.elapsed() < Duration::from_secs(5),
            "personStop must trigger during an active bound session even without input lease"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn session_lock_halts_sessions_invalidates_readiness_and_unlock_preserves_emergency_stop() {
    let desk = Arc::new(Desk::default());
    let engine = CuaAppEngine::new(None, None, desk);
    let thread = ThreadId::new("t");

    // Seed a cached Ready answer to verify lock/invalidate_readiness clears it.
    *engine.ready.lock().unwrap() = Some((std::time::Instant::now(), AppReadiness::Ready));
    // Only a host that serves computer use reads the cache; elsewhere (Linux CI) readiness
    // answers computer_use_unavailable before it, and the lock checks below come first anyway.
    if super::super::status::serves() {
        assert_eq!(engine.readiness(&thread).await, AppReadiness::Ready);
    }

    // Explicit invalidate_readiness clears the cache.
    engine.invalidate_readiness();
    assert!(engine.ready.lock().unwrap().is_none());

    // Lock clears cached Ready and refuses both readiness and call with `screen_locked`.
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
        .expect_err("call must be refused while locked");
    assert_eq!(err.code(), "screen_locked");
    assert!(err.nothing_sent());
    let state = engine.cua_activity_state();
    assert!(state.session_locked);
    assert!(!state.active);

    // Unlock clears session_locked and keeps ready cache invalidated.
    engine
        .on_session_lock(false, &["screen_unlocked".to_owned()])
        .await;
    assert!(!engine.is_session_locked());
    assert!(engine.ready.lock().unwrap().is_none());

    // Emergency stop must NEVER be lifted by lock -> unlock!
    let _ = engine.emergency_stop_esc().await;
    assert!(engine.is_emergency_stopped());
    engine
        .on_session_lock(true, &["screen_locked".to_owned()])
        .await;
    engine
        .on_session_lock(false, &["screen_unlocked".to_owned()])
        .await;
    assert!(
        engine.is_emergency_stopped(),
        "session unlock must NEVER lift an explicit human emergency stop"
    );
}

#[tokio::test]
async fn refusal_paused_records_resume_card_for_cross_thread_resume() {
    // Trigger a human pause DURING `gate()`'s `desk.run_active()` await (after the initial
    // `paused_at` check passes as None) so `admit()` hits the `Err(Refusal::Paused)` arm!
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
        async fn run_active(&self, _thread: &ThreadId) -> bool {
            if let Some(pause) = self.pause.lock().unwrap().as_ref() {
                let t = now_ms();
                pause
                    .lock()
                    .unwrap()
                    .human_input(t, &[(t, Some(super::super::input_log::InputKind::Pointer))]);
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

    // Seed a lease held by another thread so `admit()` first returns `Err(Refusal::Busy)`
    // and enters `desk.run_active()`, which injects the pause so the second `admit()`
    // returns `Err(Refusal::Paused)`!
    engine
        .record_test_lease(&ThreadId::new("other-thread"))
        .await;
    assert!(engine.pause().paused_at().is_none());

    let now = now_ms();
    let mut inner = engine.inner.lock().await;
    let err = engine
        .gate(&mut inner, &ctx(None, None), &AppNeed::Every, now)
        .await
        .expect_err("Refusal::Paused must refuse with screen_paused");
    assert_eq!(err.code(), "screen_paused");
    let paused_at = engine.pause().paused_at().expect("paused during gate");
    assert_eq!(
        desk.asked_resume.lock().unwrap().as_slice(),
        &[(ThreadId::new("thread-a"), RunId::new("run-1"), paused_at)]
    );
    assert!(
        inner.resume_cards.iter().any(|(at, t, r)| *at == paused_at
            && t == &ThreadId::new("thread-a")
            && r == &RunId::new("run-1")),
        "Err(Refusal::Paused) must sync resume card into inner.resume_cards: {:?}",
        inner.resume_cards
    );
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
        scale: 2.0,
        capture_id: Some("cap-retina".into()),
        point_basis: None,
        point_basis_missing: None,
    });

    // 1. Pixel drag (400, 300) -> (1200, 900) on 2x Retina 1600x1200 shot of 800x600 window:
    //    apply_desktop_pointer_args converts to window points (200, 150) -> (600, 450) with
    //    coordinate_space = "window_points". cua_action_points must produce (0.25, 0.25) -> (0.75, 0.75)!
    let mut args = Map::new();
    args.insert("from_x".into(), json!(400.0));
    args.insert("from_y".into(), json!(300.0));
    args.insert("to_x".into(), json!(1200.0));
    args.insert("to_y".into(), json!(900.0));
    let mut forwarded = args.clone();
    let token_of = |_el: &Map<String, Value>| None;
    let state = pointer_state_for(&bound, true, &token_of);
    let ptr = apply_desktop_pointer_args("drag", &args, &mut forwarded, &state)
        .expect("apply_desktop_pointer_args");
    assert_eq!(forwarded["coordinate_space"], json!("window_points"));
    assert_eq!(ptr.window_point, Some((600.0, 450.0)));
    let pts = cua_action_points("drag", &forwarded, ptr.window_point, Some(&bound), None);
    assert_eq!(pts.len(), 2);
    assert!(!pts[0].1);
    assert!(
        (pts[0].0.fx - 0.25).abs() < 1e-6 && (pts[0].0.fy - 0.25).abs() < 1e-6,
        "from point must be (0.25, 0.25), not 0.5x scaled: {:?}",
        pts[0].0
    );
    assert!(pts[1].1);
    assert!(
        (pts[1].0.fx - 0.75).abs() < 1e-6 && (pts[1].0.fy - 0.75).abs() < 1e-6,
        "to point must be (0.75, 0.75), not 0.5x scaled: {:?}",
        pts[1].0
    );

    // 2. Explicit window_points drag normalizes correctly via `forwarded["window_basis"]`
    //    even when `bound` is None and `apply_desktop_pointer_args` keeps v1's `window_point: None`.
    let mut wp_args = Map::new();
    wp_args.insert("coordinate_space".into(), json!("window_points"));
    wp_args.insert("from_x".into(), json!(200.0));
    wp_args.insert("from_y".into(), json!(150.0));
    wp_args.insert("to_x".into(), json!(600.0));
    wp_args.insert("to_y".into(), json!(450.0));
    let mut wp_forwarded = wp_args.clone();
    let wp_ptr = apply_desktop_pointer_args("drag", &wp_args, &mut wp_forwarded, &state)
        .expect("window_points drag");
    let wp_pts = cua_action_points("drag", &wp_forwarded, wp_ptr.window_point, None, None);
    assert!((wp_pts[0].0.fx - 0.25).abs() < 1e-6 && (wp_pts[0].0.fy - 0.25).abs() < 1e-6);
    assert!((wp_pts[1].0.fx - 0.75).abs() < 1e-6 && (wp_pts[1].0.fy - 0.75).abs() < 1e-6);
}
