#[cfg(unix)]
#[tokio::test]
async fn capture_cancellation_and_privacy_refusal_never_resurrect_overlay() {
    for (mode, stop_owner) in [
        ("success", false),
        ("error", false),
        ("success", true),
        ("error", true),
        ("cancel_capture", false),
        ("cancel_capture", true),
        ("cancel_hide", false),
        ("cancel_hide", true),
        ("hide_fail", false),
        ("hide_fail", true),
        ("secure_input_mid_capture", false),
        ("private_browsing_title", false),
        ("pause", false),
        ("pause_resume", false),
        ("emergency_resume", false),
        ("emergency", false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let overlay = dir.path().join("overlay.jsonl");
        let entered = dir.path().join("entered");
        let release = dir.path().join("release");
        let hide_entered = dir.path().join("hide-entered");
        let window_title = if mode == "private_browsing_title" {
            "Account — Private Browsing"
        } else {
            "Doc"
        };
        let extra = format!(
            r#"
        if not hasattr(log_event, "_overlay_started"):
            log_event._overlay_started = True
            import threading
            def watch_overlay():
                try:
                    ov_fd = overlay_fd()
                    seen_before = False
                    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as ov:
                        for line in ov:
                            with open({overlay:?}, "a") as f:
                                f.write(line); f.flush()
                            item = json.loads(line)
                            op = item.get("command", {{}}).get("op")
                            if op == "before_capture":
                                seen_before = True
                            if item.get("seq"):
                                if seen_before and op == "hide":
                                    open({hide_entered:?}, "w").close()
                                    if {cancel_hide}: continue
                                    if {hide_fail}:
                                        while not os.path.exists({release:?}): time.sleep(0.01)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
                                        os.write(ov_fd, (json.dumps({{"ack": item["seq"], "ok": False}}) + "\n").encode())
                                        continue
                                os.write(ov_fd, (json.dumps({{"ack": item["seq"], "ok": True}}) + "\n").encode())
                except Exception:
                    pass
            threading.Thread(target=watch_overlay, daemon=True).start()
        if name == "get_window_state":
            open({entered:?}, "w").close()
            while not os.path.exists({release:?}): time.sleep(0.01)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
            if {fail}:
                result = err_result({{"status": "refused", "message": "fake capture failure"}})
            else:
                result = ok_result({{"pid": 42, "window_id": 8, "window_title": {window_title:?}, "window_bounds": {{"x": 0, "y": 0, "w": 400, "h": 300}}, "screenshot_width": 1, "screenshot_height": 1, "tree_markdown": "", "elements_complete": True, "snapshot_id": "snap-1", "elements": []}}, [{{"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII="}}])
            send({{"jsonrpc": "2.0", "id": req_id, "result": result}})
            handled = True
"#,
            overlay = overlay.display().to_string(),
            entered = entered.display().to_string(),
            release = release.display().to_string(),
            hide_entered = hide_entered.display().to_string(),
            window_title = window_title,
            cancel_hide = if mode == "cancel_hide" {
                "True"
            } else {
                "False"
            },
            hide_fail = if mode == "hide_fail" { "True" } else { "False" },
            fail = if mode == "error" { "True" } else { "False" }
        );
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some(bundle_id),
            &log,
            &extra,
        );
        let exe = write_fake_mcp_executable(dir.path(), "fake-helper-owner", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let engine = Arc::new(CuaAppEngine::new(
            Some(DriverLaunch::through(helper, dir.path().join("cua"))),
            None,
            desk,
        ));
        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id":"com.apple.TextEdit", "window_id":7}),
            ),
        )
        .await
        .unwrap();
        let owner = bound_ctx().thread;
        let mut capture_ctx = bound_ctx();
        capture_ctx.thread = ThreadId::new("thread-b");
        capture_ctx.binding.as_mut().unwrap().window_id = 8;
        {
            let mut inner = engine.inner.lock().await;
            let mut other_bound = BoundWindow::new(
                capture_ctx.target_ref.clone().unwrap(),
                42,
                8,
                "com.apple.TextEdit".into(),
            );
            other_bound.bundle_id = Some("com.apple.TextEdit".into());
            other_bound.connection_generation = inner.generation;
            inner
                .bound
                .insert(CuaAppEngine::bound_key(&capture_ctx).unwrap(), other_bound);
        }
        // The owner's overlay (window 7) is the one a capture may restore.
        let owner_point = AgentCursorPoint { fx: 0.25, fy: 0.5 };
        {
            let config = engine.cursor_config();
            let mut bridge = engine.overlay_bridge.lock().unwrap();
            bridge.show_direct(
                Some(&owner),
                None,
                OverlayTargetBinding {
                    window_id: 7,
                    pid: 42,
                    app: "com.apple.TextEdit".into(),
                    cursor_label: "TextEdit".into(),
                },
                AgentCursorPhase::Resting,
                Some(owner_point),
                None,
                &config,
            );
        }
        AppEngine::clear_thread_cursors(&*engine, "other-thread");
        assert_eq!(
            engine
                .overlay_bridge
                .lock()
                .unwrap()
                .active_point_for(&owner, "window:7"),
            Some(owner_point)
        );
        // Acknowledged barrier separates setup/BindApp overlay commands from the capture under test.
        {
            let inner = engine.inner.lock().await;
            let driver = inner.driver.as_ref().unwrap();
            assert!(matches!(
                driver
                    .send_overlay_and_wait(json!({"op": "before_capture"}), Duration::from_secs(5),)
                    .await,
                OverlayHideOutcome::Confirmed
            ));
        }
        let task_engine = engine.clone();
        let task = tokio::spawn(async move {
            task_engine
                .call(
                    startup_ctx_from(capture_ctx),
                    AppMethod::Screenshot,
                    json!({}),
                )
                .await
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            while !(if mode == "cancel_hide" || mode == "hide_fail" {
                hide_entered.exists()
            } else {
                entered.exists()
            }) {
                // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        if stop_owner {
            AppEngine::clear_thread_cursors(&*engine, owner.as_str());
            assert!(
                engine
                    .overlay_bridge
                    .lock()
                    .unwrap()
                    .active_point_for(&owner, "window:7")
                    .is_none()
            );
        }
        if mode == "secure_input_mid_capture" {
            engine
                .secure_input_override
                .store(true, std::sync::atomic::Ordering::Release);
            // Give SecureWatch (5ms poll) a chance to sample before releasing capture.
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(20)).await;
        } else if mode == "pause" || mode == "pause_resume" {
            let now = now_ms();
            engine.pause().human_input(now, &[(now, None)]);
            if mode == "pause_resume" {
                engine.pause().resume(now + 1);
            }
        } else if mode == "emergency" || mode == "emergency_resume" {
            engine.pause().emergency_stop(now_ms(), "test");
            if mode == "emergency_resume" {
                engine.pause().resume_from_emergency_stop(now_ms());
            }
        }
        if mode.starts_with("cancel_") {
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
        } else {
            std::fs::write(&release, "go").unwrap();
            let result = task.await.unwrap();
            let expect_err = matches!(
                mode,
                "error"
                    | "hide_fail"
                    | "secure_input_mid_capture"
                    | "private_browsing_title"
                    | "emergency"
                    | "emergency_resume"
            );
            assert_eq!(result.is_err(), expect_err, "mode={mode} result={result:?}");
            if matches!(mode, "secure_input_mid_capture" | "private_browsing_title") {
                assert_eq!(result.unwrap_err().code(), "secure_input_active");
            } else if matches!(mode, "emergency" | "emergency_resume") {
                // A stop signalled mid-capture drops the frame (capture_stop_refusal).
                assert_eq!(result.unwrap_err().code(), "computer_use_emergency_stopped");
            }
        }
        // Acknowledged FIFO barrier proves all commands sent by the completed/cancelled call were read.
        {
            let inner = engine.inner.lock().await;
            let driver = inner.driver.as_ref().unwrap();
            assert!(matches!(
                driver
                    .send_overlay_and_wait(json!({"op":"barrier"}), Duration::from_secs(5))
                    .await,
                OverlayHideOutcome::Confirmed
            ));
        }
        let lines = std::fs::read_to_string(&overlay).unwrap();
        let cmds: Vec<Value> = lines
            .lines()
            .filter_map(|s| serde_json::from_str(s).ok())
            .collect();
        let before_idx = cmds
            .iter()
            .position(|v| v["command"]["op"] == "before_capture")
            .expect("before_capture barrier recorded");
        let capture_cmds = &cmds[before_idx + 1..];
        let hides: Vec<usize> = capture_cmds
            .iter()
            .enumerate()
            .filter_map(|(i, v)| (v["command"]["op"] == "hide").then_some(i))
            .collect();
        assert!(!hides.is_empty(), "{cmds:?}");
        let after_capture = &capture_cmds[hides[0] + 1..];
        if matches!(
            mode,
            "error"
                | "cancel_capture"
                | "cancel_hide"
                | "hide_fail"
                | "secure_input_mid_capture"
                | "private_browsing_title"
                | "pause"
                | "pause_resume"
                | "emergency"
                | "emergency_resume"
        ) {
            assert!(
                !after_capture.iter().any(|v| v["command"]["op"] == "show"),
                "overlay resurrected in {mode} (stop_owner={stop_owner}): {cmds:?}"
            );
        } else if stop_owner {
            // The stopped owner's window never comes back; without a wired cursor hub the
            // capturing thread may still draw its own window (8).
            assert!(
                !after_capture
                    .iter()
                    .any(|v| v["command"]["op"] == "show" && v["command"]["windowId"] == 7),
                "stopped owner's overlay resurrected in {mode}: {cmds:?}"
            );
        } else {
            let restored = after_capture
                .iter()
                .find(|v| v["command"]["op"] == "show")
                .expect("owner overlay restored");
            assert_eq!(restored["command"]["windowId"], json!(7));
            assert_eq!(restored["command"]["point"], json!({"fx":0.25,"fy":0.5}));
        }
        if matches!(mode, "cancel_capture" | "error") {
            let expected_reason = if mode == "cancel_capture" {
                "capture_cancelled"
            } else {
                "capture_error"
            };
            // While an unsettled cancelled/errored capture is pending, overlay show commands
            // remain redacted and an explicit suppression hide was pushed to the overlay channel.
            assert!(
                after_capture.iter().any(|v| {
                    v["command"]["op"] == "hide" && v["command"]["reason"] == expected_reason
                }),
                "expected explicit {expected_reason} hide in {mode}: {cmds:?}"
            );
            assert!(
                engine
                    .build_overlay_show_command(7, 42, "app", "thinking", None)
                    .is_none(),
                "overlay must remain redacted after {mode} until driver resets"
            );
            // The next call must cleanly recycle the unsettled driver and restore normal operation.
            let gen_before = engine.inner.lock().await.generation;
            std::fs::write(&release, "go").unwrap();
            engine
                .call(
                    startup_ctx(),
                    AppMethod::BindApp,
                    json!({"bundle_id":"com.apple.TextEdit", "window_id":7}),
                )
                .await
                .expect("next call after unsettled capture recycles driver cleanly");
            let gen_after = engine.inner.lock().await.generation;
            assert!(
                gen_after > gen_before,
                "expected driver recycle after {mode} ({gen_before} -> {gen_after})"
            );
            assert!(
                engine
                    .build_overlay_show_command(7, 42, "app", "thinking", None)
                    .is_some(),
                "overlay must re-enable after unsettled driver cleanly restarts"
            );
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn unconfirmed_stop_preserves_capture_cancel_dirty_and_fences_driver_until_exit() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("driver.log");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let script =
        fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, Some(bundle_id), &log, "");
    let exe = write_fake_mcp_executable(dir.path(), "fake-helper-fence", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
    let engine = CuaAppEngine::new(
        Some(DriverLaunch::through(helper, dir.path().join("cua"))),
        None,
        desk,
    );
    wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id":"com.apple.TextEdit", "window_id":7}),
        ),
    )
    .await
    .unwrap();
    let live_kill = engine
        .inner
        .lock()
        .await
        .driver
        .as_ref()
        .expect("driver running")
        .kill_handle();
    let gen_before = engine.inner.lock().await.generation;

    // Simulate a cancelled capture followed by an unconfirmed stop while the old child is alive.
    engine
        .capture_cancel_dirty
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let leaked_driver = {
        let mut inner = engine.inner.lock().await;
        let old = inner.driver.take().expect("driver taken");
        inner.unconfirmed_stops.push(live_kill);
        engine.mark_unconfirmed_stop_locked(&mut inner);
        old
    };
    assert!(engine.is_stop_fenced());
    assert!(
        engine
            .capture_cancel_dirty
            .load(std::sync::atomic::Ordering::Acquire)
    );
    assert!(
        engine
            .build_overlay_show_command(7, 42, "app", "thinking", None)
            .is_none(),
        "overlay must stay redacted while fenced"
    );

    // Subsequent no-driver cleanup must NOT clear capture_cancel_dirty or lift the fence.
    engine.record_driver_drop().await;
    assert!(engine.is_stop_fenced());
    assert!(
        engine
            .capture_cancel_dirty
            .load(std::sync::atomic::Ordering::Acquire),
        "no-driver cleanup must preserve capture_cancel_dirty while stop fence is active"
    );

    // Neither reads nor cursor sync nor restart may spawn a new driver while fenced.
    let fenced_read = engine
        .call(startup_ctx(), AppMethod::ListWindows, json!({}))
        .await
        .expect_err("fenced read must return driver_stop_unconfirmed");
    assert_eq!(fenced_read.code(), "driver_stop_unconfirmed");
    assert_eq!(engine.inner.lock().await.generation, gen_before);
    assert!(engine.inner.lock().await.driver.is_none());
    assert!(!engine.sync_cursor_if_running().await);

    // confirm_driver_recovery refuses to lift the fence while the unconfirmed process is alive,
    // and signals termination on the leaked process.
    engine.confirm_driver_recovery().await;
    assert!(
        engine.is_stop_fenced(),
        "recovery must not clear fence while old process is still alive"
    );

    // Once the leaked process exits positively, recovery lifts the fence and clears dirty.
    assert!(leaked_driver.shutdown().await);
    engine.confirm_driver_recovery().await;
    assert!(!engine.is_stop_fenced());
    assert!(
        !engine
            .capture_cancel_dirty
            .load(std::sync::atomic::Ordering::Acquire)
    );
    assert!(
        engine
            .build_overlay_show_command(7, 42, "app", "thinking", None)
            .is_some()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn cancelling_driver_shutdown_keeps_fence_handle_and_capture_cancel_dirty() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("driver.log");
    let arm_hold = dir.path().join("arm_hold");
    let shutdown_entered = dir.path().join("shutdown_entered");
    let release = dir.path().join("release");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let extra = format!(
        r#"
        if not hasattr(log_event, "_eof_hook"):
            log_event._eof_hook = True
            import atexit, signal
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
            def hold_exit():
                if not os.path.exists({arm_hold:?}):
                    return
                open({shutdown_entered:?}, "w").close()
                while not os.path.exists({release:?}):
                    time.sleep(0.01)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
            atexit.register(hold_exit)
"#,
        arm_hold = arm_hold.display().to_string(),
        shutdown_entered = shutdown_entered.display().to_string(),
        release = release.display().to_string(),
    );
    let script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        Some(bundle_id),
        &log,
        &extra,
    );
    let exe = write_fake_mcp_executable(dir.path(), "fake-helper-cancel-sd", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
    let engine = Arc::new(CuaAppEngine::new(
        Some(DriverLaunch::through(helper, dir.path().join("cua"))),
        None,
        desk,
    ));
    wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id":"com.apple.TextEdit", "window_id":7}),
        ),
    )
    .await
    .unwrap();
    let gen_before = engine.inner.lock().await.generation;
    std::fs::write(&arm_hold, "1").unwrap();
    engine
        .capture_cancel_dirty
        .store(true, std::sync::atomic::Ordering::SeqCst);

    // Trigger driver recycle and cancel it while `old.shutdown().await` is blocked on EOF.
    let recycle_engine = engine.clone();
    let recycle_task = tokio::spawn(async move {
        recycle_engine
            .call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id":"com.apple.TextEdit", "window_id":7}),
            )
            .await
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        while !shutdown_entered.exists() {
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("fake helper reached shutdown atexit hook");
    recycle_task.abort();
    assert!(recycle_task.await.unwrap_err().is_cancelled());

    // Durable fence + capture_cancel_dirty + retained kill handle must survive cancellation.
    assert!(engine.is_stop_fenced());
    assert!(
        engine
            .capture_cancel_dirty
            .load(std::sync::atomic::Ordering::Acquire)
    );
    assert!(
        engine
            .build_overlay_show_command(7, 42, "app", "thinking", None)
            .is_none()
    );
    let next_err = engine
        .call(startup_ctx(), AppMethod::ListWindows, json!({}))
        .await
        .expect_err("subsequent call after cancelled shutdown must stay fenced");
    assert_eq!(next_err.code(), "driver_stop_unconfirmed");
    assert_eq!(engine.inner.lock().await.generation, gen_before);
    assert!(engine.inner.lock().await.driver.is_none());

    // Release and wait for SIGKILL/reap to finish, then confirm recovery lifts the fence.
    std::fs::write(&release, "go").unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            engine.confirm_driver_recovery().await;
            if !engine.is_stop_fenced() {
                break;
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("recovery lifts fence once cancelled child positively exits");
    assert!(
        !engine
            .capture_cancel_dirty
            .load(std::sync::atomic::Ordering::Acquire)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn cursor_sync_transport_loss_with_unconfirmed_stop_does_not_spawn_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("driver.log");
    let sync_hit = dir.path().join("sync_hit");
    let release = dir.path().join("release");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let extra = format!(
        r#"
        if not hasattr(log_event, "_sync_count"):
            log_event._sync_count = 0
            import signal
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
        if name == "set_agent_cursor_enabled":
            log_event._sync_count += 1
            if log_event._sync_count >= 2:
                open({sync_hit:?}, "w").close()
                # Drop MCP stdout so cursor sync sees transport_lost, while staying alive until release.
                os.close(1)
                while not os.path.exists({release:?}):
                    time.sleep(0.01)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
                os._exit(0)
"#,
        sync_hit = sync_hit.display().to_string(),
        release = release.display().to_string(),
    );
    let script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        Some(bundle_id),
        &log,
        &extra,
    );
    let exe = write_fake_mcp_executable(dir.path(), "fake-helper-sync-drop", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
    let engine = CuaAppEngine::new(
        Some(DriverLaunch::through(helper, dir.path().join("cua"))),
        None,
        desk,
    );
    wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id":"com.apple.TextEdit", "window_id":7}),
        ),
    )
    .await
    .unwrap();
    let gen_before = engine.inner.lock().await.generation;

    // Mutate cursor config so the next call enters `driver()`'s reuse cursor-sync path, and
    // bound shutdown timeout so the lingering helper triggers an unconfirmed stop.
    *engine.shutdown_timeout_override.write().unwrap() = Some(Duration::from_millis(80));
    engine.cursor_config.write().unwrap().cursor_window_border = false;

    let mut list_ctx = startup_ctx();
    list_ctx.deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let err = engine
        .call(list_ctx, AppMethod::ListWindows, json!({}))
        .await
        .expect_err("transport loss with unconfirmed stop must refuse instead of spawning");
    let log_text = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(
        sync_hit.exists(),
        "cursor sync path was exercised: {log_text}"
    );
    let (gen_now, has_driver, conn_lost) = {
        let inner = engine.inner.lock().await;
        (
            inner.generation,
            inner.driver.is_some(),
            inner.driver.as_ref().map(|d| d.is_connection_lost()),
        )
    };
    assert_eq!(
        err.code(),
        "driver_stop_unconfirmed",
        "fenced={} gen={gen_now} has_driver={has_driver} conn_lost={conn_lost:?} log={log_text}",
        engine.is_stop_fenced(),
    );
    assert!(engine.is_stop_fenced());
    assert_eq!(engine.inner.lock().await.generation, gen_before);
    assert!(engine.inner.lock().await.driver.is_none());

    std::fs::write(&release, "go").unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            engine.confirm_driver_recovery().await;
            if !engine.is_stop_fenced() {
                break;
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("recovery lifts fence once lingering child exits");
}

#[tokio::test]
async fn full_access_honors_explicit_same_run_deny_and_refuses_unattended_non_person_runs() {
    // 1. Explicit same-run Deny beats FullAccess even on a person-started run.
    let desk = Arc::new(Desk::default());
    desk.full_access
        .store(true, std::sync::atomic::Ordering::SeqCst);
    *desk.answer.lock().unwrap() = Some(AppAnswer::Deny);
    let engine = CuaAppEngine::new(None, None, desk.clone());
    let err = engine
        .call(
            ctx(None, None),
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.apple.TextEdit"}),
        )
        .await
        .expect_err("explicit same-run Deny must hold in FullAccess");
    assert_eq!(err.code(), "app_denied");
    assert!(err.nothing_sent());

    // Cached denial persists for the rest of the run even if desk.answer clears.
    *desk.answer.lock().unwrap() = None;
    let err_cached = engine
        .call(
            ctx(None, None),
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.apple.TextEdit"}),
        )
        .await
        .expect_err("cached same-run Deny must persist in FullAccess");
    assert_eq!(err_cached.code(), "app_denied");

    // 2. Non-person-started run (bot/schedule/subagent) in FullAccess must NOT silently
    //    auto-admit; it must fall through to normal human approval.
    let bot_desk = Arc::new(Desk::default());
    bot_desk
        .full_access
        .store(true, std::sync::atomic::Ordering::SeqCst);
    bot_desk
        .not_person
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let bot_engine = CuaAppEngine::new(None, None, bot_desk.clone());
    let err_unattended = bot_engine
        .call(
            ctx(None, None),
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.apple.TextEdit"}),
        )
        .await
        .expect_err("unattended FullAccess run must ask for approval");
    assert_eq!(err_unattended.code(), "app_needs_approval");
    assert!(err_unattended.nothing_sent());
    assert_eq!(
        *bot_desk.asked.lock().unwrap(),
        vec!["com.apple.TextEdit".to_owned()]
    );

    // Once explicitly approved in this run, the non-person run progresses past approval.
    *bot_desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
    let err_driver = bot_engine
        .call(
            ctx(None, None),
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.apple.TextEdit"}),
        )
        .await
        .expect_err("no driver attached");
    assert_eq!(err_driver.code(), "computer_use_driver_missing");
}

#[cfg(unix)]
#[tokio::test]
async fn show_overlay_for_sends_hide_when_emergency_stopped_even_if_not_paused() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let overlay_dir = dir.path().join("overlays");
    std::fs::create_dir_all(&overlay_dir).unwrap();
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
"#,
        overlay_dir = overlay_dir.display().to_string(),
    );
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        Some(bundle_id),
        &log,
        &extra,
    );
    let exe = write_fake_mcp_executable(dir.path(), "fake-helper-estop-overlay", &script);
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

    // Bind a window so a live driver with fd 3 overlay channel is running.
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

    // Trigger emergency stop WITHOUT setting human-input pause.
    engine
        .pause()
        .emergency_stop(now_ms(), "test emergency stop");
    assert!(engine.is_emergency_stopped());
    assert!(!engine.pause().is_paused());

    // show_overlay_for must send `hide` and NEVER `show` while emergency-stopped.
    {
        let inner = engine.inner.lock().await;
        let driver = inner.driver.as_ref().expect("driver still active");
        engine.show_overlay_for(driver, 7, 42, "com.apple.TextEdit", "acting", Some("click"));
    }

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
                    // bind(show) + emergency-stopped show_overlay_for(hide) = 2
                    if parsed.len() >= 2 {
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

    assert_eq!(overlay_cmds[0]["command"]["op"], json!("show"));
    assert_eq!(
        overlay_cmds[1]["command"]["op"],
        json!("hide"),
        "emergency-stopped engine must send hide instead of show: {overlay_cmds:?}"
    );
}
