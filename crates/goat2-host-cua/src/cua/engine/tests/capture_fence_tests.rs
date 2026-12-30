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
        let window_title = if mode == "private_browsing_title" {
            "Account — Private Browsing"
        } else {
            "Doc"
        };
        let rig = DriverRig::bound_helper_with(AppAnswer::AllowOnce, |dir| {
            format!(
                r#"
        if not hasattr(log_event, "_overlay_started"):
            log_event._overlay_started = True
            def watch_overlay():
                try:
                    ov_fd = overlay_fd(); seen_before = False
                    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as ov:
                        for line in ov:
                            with open({overlay:?}, "a") as f: f.write(line); f.flush()
                            item = json.loads(line); op = item.get("command", {{}}).get("op")
                            if op == "before_capture": seen_before = True
                            if item.get("seq"):
                                if seen_before and op == "hide":
                                    open({hide_entered:?}, "w").close()
                                    if {cancel_hide}: continue
                                    if {hide_fail}:
                                        while not os.path.exists({release:?}): time.sleep(0.01)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
                                        os.write(ov_fd, (json.dumps({{"ack": item["seq"], "ok": False}}) + "\n").encode()); continue
                                os.write(ov_fd, (json.dumps({{"ack": item["seq"], "ok": True}}) + "\n").encode())
                except Exception: pass
            threading.Thread(target=watch_overlay, daemon=True).start()
        if name == "get_window_state":
            open({entered:?}, "w").close()
            while not os.path.exists({release:?}): time.sleep(0.01)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
            if {fail}:
                reply_err(req_id, {{"status": "refused", "message": "fake capture failure"}})
            else:
                reply_win(req_id, title={window_title:?}, wid=8, bounds={{"x": 0, "y": 0, "w": 400, "h": 300}}, elems=[], md="", shot=True)
            handled = True
"#,
                overlay = dir.join("overlay.jsonl").display().to_string(),
                entered = dir.join("entered").display().to_string(),
                release = dir.join("release").display().to_string(),
                hide_entered = dir.join("hide-entered").display().to_string(),
                cancel_hide = if mode == "cancel_hide" { "True" } else { "False" },
                hide_fail = if mode == "hide_fail" { "True" } else { "False" },
                fail = if mode == "error" { "True" } else { "False" },
            )
        })
        .await;
        let (overlay, entered, release, hide_entered) = (
            rig.dir.path().join("overlay.jsonl"),
            rig.dir.path().join("entered"),
            rig.dir.path().join("release"),
            rig.dir.path().join("hide-entered"),
        );
        let engine = &rig.engine;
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
        let owner_point = AgentCursorPoint { fx: 0.25, fy: 0.5 };
        {
            let config = engine.cursor_config();
            engine.overlay_bridge.lock().unwrap().show_direct(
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
        AppEngine::clear_thread_cursors(&**engine, "other-thread");
        assert_eq!(
            engine
                .overlay_bridge
                .lock()
                .unwrap()
                .active_point_for(&owner, "window:7"),
            Some(owner_point)
        );
        {
            let inner = engine.inner.lock().await;
            assert!(matches!(
                inner
                    .driver
                    .as_ref()
                    .unwrap()
                    .send_overlay_and_wait(json!({"op": "before_capture"}), Duration::from_secs(5))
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
            AppEngine::clear_thread_cursors(&**engine, owner.as_str());
            assert!(
                engine
                    .overlay_bridge
                    .lock()
                    .unwrap()
                    .active_point_for(&owner, "window:7")
                    .is_none()
            );
        }
        match mode {
            "secure_input_mid_capture" => {
                engine
                    .secure_input_override
                    .store(true, std::sync::atomic::Ordering::Release);
                // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            "pause" | "pause_resume" => {
                let now = now_ms();
                engine.pause().human_input(now, &[(now, None)]);
                if mode == "pause_resume" {
                    engine.pause().resume(now + 1);
                }
            }
            "emergency" | "emergency_resume" => {
                engine.pause().emergency_stop(now_ms(), "test");
                if mode == "emergency_resume" {
                    engine.pause().resume_from_emergency_stop(now_ms());
                }
            }
            _ => {}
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
                assert_eq!(result.unwrap_err().code(), "computer_use_emergency_stopped");
            }
        }
        {
            let inner = engine.inner.lock().await;
            assert!(matches!(
                inner
                    .driver
                    .as_ref()
                    .unwrap()
                    .send_overlay_and_wait(json!({"op":"barrier"}), Duration::from_secs(5))
                    .await,
                OverlayHideOutcome::Confirmed
            ));
        }

        let cmds = read_jsonl(&overlay);
        let before_idx = cmds
            .iter()
            .position(|v| v["command"]["op"] == "before_capture")
            .expect("before_capture");
        let capture_cmds = &cmds[before_idx + 1..];
        let first_hide = capture_cmds
            .iter()
            .position(|v| v["command"]["op"] == "hide")
            .expect("hide");
        let after_capture = &capture_cmds[first_hide + 1..];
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
                "overlay resurrected in {mode}: {cmds:?}"
            );
        } else if stop_owner {
            assert!(
                !after_capture
                    .iter()
                    .any(|v| v["command"]["op"] == "show" && v["command"]["windowId"] == 7),
                "stopped owner resurrected in {mode}"
            );
        } else {
            let restored = after_capture
                .iter()
                .find(|v| v["command"]["op"] == "show")
                .expect("owner overlay restored");
            assert_eq!(
                (
                    &restored["command"]["windowId"],
                    &restored["command"]["point"]
                ),
                (&json!(7), &json!({"fx":0.25,"fy":0.5}))
            );
        }
        if matches!(mode, "cancel_capture" | "error") {
            let expected_reason = if mode == "cancel_capture" {
                "capture_cancelled"
            } else {
                "capture_error"
            };
            assert!(
                after_capture
                    .iter()
                    .any(|v| v["command"]["op"] == "hide"
                        && v["command"]["reason"] == expected_reason)
            );
            assert!(
                engine
                    .build_overlay_show_command(7, 42, "app", "thinking", None)
                    .is_none()
            );
            let gen_before = engine.inner.lock().await.generation;
            std::fs::write(&release, "go").unwrap();
            engine
                .call(
                    startup_ctx(),
                    AppMethod::BindApp,
                    json!({"bundle_id":"com.apple.TextEdit", "window_id":7}),
                )
                .await
                .expect("recycle");
            assert!(engine.inner.lock().await.generation > gen_before);
            assert!(
                engine
                    .build_overlay_show_command(7, 42, "app", "thinking", None)
                    .is_some()
            );
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn unconfirmed_stop_preserves_capture_cancel_dirty_and_fences_driver_until_exit() {
    use std::sync::atomic::Ordering;
    let rig = DriverRig::bound_helper("", AppAnswer::AllowOnce).await;
    let engine = &rig.engine;
    let live_kill = engine
        .inner
        .lock()
        .await
        .driver
        .as_ref()
        .unwrap()
        .kill_handle();
    let gen_before = engine.inner.lock().await.generation;

    engine.capture_cancel_dirty.store(true, Ordering::SeqCst);
    let leaked_driver = {
        let mut inner = engine.inner.lock().await;
        let old = inner.driver.take().unwrap();
        inner.unconfirmed_stops.push(live_kill);
        engine.mark_unconfirmed_stop_locked(&mut inner);
        old
    };
    assert!(engine.is_stop_fenced() && engine.capture_cancel_dirty.load(Ordering::Acquire));
    assert!(
        engine
            .build_overlay_show_command(7, 42, "app", "thinking", None)
            .is_none()
    );

    engine.record_driver_drop().await;
    assert!(engine.is_stop_fenced() && engine.capture_cancel_dirty.load(Ordering::Acquire));

    let fenced_read = engine
        .call(startup_ctx(), AppMethod::ListWindows, json!({}))
        .await
        .expect_err("fenced");
    assert_eq!(fenced_read.code(), "driver_stop_unconfirmed");
    assert_eq!(engine.inner.lock().await.generation, gen_before);
    assert!(engine.inner.lock().await.driver.is_none());
    assert!(!engine.sync_cursor_if_running().await);

    engine.confirm_driver_recovery().await;
    assert!(engine.is_stop_fenced());

    assert!(leaked_driver.shutdown().await);
    engine.confirm_driver_recovery().await;
    assert!(!engine.is_stop_fenced() && !engine.capture_cancel_dirty.load(Ordering::Acquire));
    assert!(
        engine
            .build_overlay_show_command(7, 42, "app", "thinking", None)
            .is_some()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn cancelling_driver_shutdown_keeps_fence_handle_and_capture_cancel_dirty() {
    use std::sync::atomic::Ordering;
    let rig = DriverRig::bound_helper_with(AppAnswer::AllowOnce, |dir| {
        format!(
            r#"
        if not hasattr(log_event, "_eof_hook"):
            log_event._eof_hook = True
            import atexit, signal
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
            def hold_exit():
                if not os.path.exists({arm_hold:?}): return
                open({sd_entered:?}, "w").close()
                while not os.path.exists({release:?}):
                    time.sleep(0.01)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
            atexit.register(hold_exit)
"#,
            arm_hold = dir.join("arm_hold").display().to_string(),
            sd_entered = dir.join("shutdown_entered").display().to_string(),
            release = dir.join("release").display().to_string(),
        )
    })
    .await;
    let (arm_hold, shutdown_entered, release) = (
        rig.dir.path().join("arm_hold"),
        rig.dir.path().join("shutdown_entered"),
        rig.dir.path().join("release"),
    );
    let engine = &rig.engine;
    let gen_before = engine.inner.lock().await.generation;
    std::fs::write(&arm_hold, "1").unwrap();
    engine.capture_cancel_dirty.store(true, Ordering::SeqCst);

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
    .expect("atexit hook entered");
    recycle_task.abort();
    assert!(recycle_task.await.unwrap_err().is_cancelled());

    assert!(engine.is_stop_fenced() && engine.capture_cancel_dirty.load(Ordering::Acquire));
    assert!(
        engine
            .build_overlay_show_command(7, 42, "app", "thinking", None)
            .is_none()
    );
    assert_eq!(
        engine
            .call(startup_ctx(), AppMethod::ListWindows, json!({}))
            .await
            .unwrap_err()
            .code(),
        "driver_stop_unconfirmed"
    );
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
    .expect("recovery lifts fence");
    assert!(!engine.capture_cancel_dirty.load(Ordering::Acquire));
}

#[cfg(unix)]
#[tokio::test]
async fn cursor_sync_transport_loss_with_unconfirmed_stop_does_not_spawn_replacement() {
    let rig = DriverRig::bound_helper_with(AppAnswer::AllowOnce, |dir| {
        format!(
            r#"
        if not hasattr(log_event, "_sync_count"):
            log_event._sync_count = 0
            import signal
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
        if name == "set_agent_cursor_enabled":
            log_event._sync_count += 1
            if log_event._sync_count >= 2:
                open({sync_hit:?}, "w").close()
                os.close(1)
                while not os.path.exists({release:?}):
                    time.sleep(0.01)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
                os._exit(0)
"#,
            sync_hit = dir.join("sync_hit").display().to_string(),
            release = dir.join("release").display().to_string(),
        )
    })
    .await;
    let (sync_hit, release) = (
        rig.dir.path().join("sync_hit"),
        rig.dir.path().join("release"),
    );
    let engine = &rig.engine;
    let gen_before = engine.inner.lock().await.generation;

    *engine.shutdown_timeout_override.write().unwrap() = Some(Duration::from_millis(80));
    engine.cursor_config.write().unwrap().cursor_window_border = false;

    let mut list_ctx = startup_ctx();
    list_ctx.deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let err = engine
        .call(list_ctx, AppMethod::ListWindows, json!({}))
        .await
        .expect_err("fenced");
    assert!(sync_hit.exists());
    assert_eq!(err.code(), "driver_stop_unconfirmed");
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
    .expect("recovery lifts fence");
}

#[tokio::test]
async fn full_access_honors_explicit_same_run_deny_and_refuses_unattended_non_person_runs() {
    use std::sync::atomic::Ordering::SeqCst;
    // 1. Explicit same-run Deny beats FullAccess and stays cached for the rest of the run.
    let desk = desk_with(Some(AppAnswer::Deny));
    desk.full_access.store(true, SeqCst);
    let engine = CuaAppEngine::new(None, None, desk.clone());
    let err = engine
        .call(
            ctx(None, None),
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.apple.TextEdit"}),
        )
        .await
        .expect_err("deny");
    assert_eq!(err.code(), "app_denied");
    assert!(err.nothing_sent());
    *desk.answer.lock().unwrap() = None;
    assert_eq!(
        engine
            .call(
                ctx(None, None),
                AppMethod::LaunchApp,
                json!({"bundle_id": "com.apple.TextEdit"})
            )
            .await
            .unwrap_err()
            .code(),
        "app_denied"
    );

    // 2. Non-person-started run in FullAccess still asks for approval until approved.
    let bot_desk = Arc::new(Desk::default());
    bot_desk.full_access.store(true, SeqCst);
    bot_desk.not_person.store(true, SeqCst);
    let bot_engine = CuaAppEngine::new(None, None, bot_desk.clone());
    let err = bot_engine
        .call(
            ctx(None, None),
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.apple.TextEdit"}),
        )
        .await
        .expect_err("unattended");
    assert_eq!(err.code(), "app_needs_approval");
    assert!(err.nothing_sent());
    assert_eq!(
        *bot_desk.asked.lock().unwrap(),
        vec!["com.apple.TextEdit".to_owned()]
    );

    *bot_desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
    assert_eq!(
        bot_engine
            .call(
                ctx(None, None),
                AppMethod::LaunchApp,
                json!({"bundle_id": "com.apple.TextEdit"})
            )
            .await
            .unwrap_err()
            .code(),
        "computer_use_driver_missing"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn show_overlay_for_sends_hide_when_emergency_stopped_even_if_not_paused() {
    let rig = DriverRig::bound_helper_with(AppAnswer::AllowOnce, |dir| {
        let overlay_dir = dir.join("overlays");
        std::fs::create_dir_all(&overlay_dir).unwrap();
        format!(
            "\n        start_overlay_watcher(per_pid_dir={:?})\n",
            overlay_dir.display().to_string()
        )
    })
    .await;
    let overlay_dir = rig.dir.path().join("overlays");
    rig.engine
        .pause()
        .emergency_stop(now_ms(), "test emergency stop");
    assert!(rig.engine.is_emergency_stopped() && !rig.engine.pause().is_paused());
    {
        let inner = rig.engine.inner.lock().await;
        rig.engine.show_overlay_for(
            inner.driver.as_ref().unwrap(),
            7,
            42,
            "com.apple.TextEdit",
            "acting",
            Some("click"),
        );
    }
    let overlay_cmds = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(entries) = std::fs::read_dir(&overlay_dir) {
                for entry in entries.flatten() {
                    let parsed = read_jsonl(&entry.path());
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
    .expect("overlay commands logged");
    assert_eq!(
        (
            &overlay_cmds[0]["command"]["op"],
            &overlay_cmds[1]["command"]["op"]
        ),
        (&json!("show"), &json!("hide"))
    );
}
