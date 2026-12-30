#[cfg(unix)]
#[tokio::test]
async fn overlay_acting_transitions_to_resting_on_driver_error_and_cancellation() {
    let rig = DriverRig::bound_helper_with(AppAnswer::AlwaysAllow, |dir| {
        let overlay_dir = dir.join("overlays");
        std::fs::create_dir_all(&overlay_dir).unwrap();
        let mode_file = dir.join("click.mode");
        std::fs::write(&mode_file, "error\n").unwrap();
        format!(
            r#"
        start_overlay_watcher(per_pid_dir={overlay_dir:?})
        if name == "press_key":
            mode = open({mode_file:?}).read().strip()
            if mode == "error":
                reply_err(req_id, {{"code": "permission_denied", "effect": "refused"}}, "refused"); handled = True
            elif mode == "hang":
                open({started:?}, "w").write("started\n")
                hang_deadline = time.monotonic() + 10
                while not os.path.exists({release:?}) and time.monotonic() < hang_deadline:
                    time.sleep(0.01)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
                if os.path.exists({release:?}): os.remove({release:?})
                handled = True
"#,
            overlay_dir = overlay_dir.display().to_string(),
            mode_file = mode_file.display().to_string(),
            started = dir.join("click.started").display().to_string(),
            release = dir.join("click.release").display().to_string(),
        )
    })
    .await;
    let (overlay_dir, mode_file, click_started, click_release) = (
        rig.dir.path().join("overlays"),
        rig.dir.path().join("click.mode"),
        rig.dir.path().join("click.started"),
        rig.dir.path().join("click.release"),
    );

    let read_overlay_entries = |dir: &std::path::Path| -> Vec<Vec<Value>> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| read_jsonl(&e.path()))
            .collect()
    };

    // 1. Driver error path: acting -> resting.
    rig.engine
        .call(bound_ctx(), AppMethod::PressKey, json!({"key": "a"}))
        .await
        .expect_err("refused");
    let phases_after_err = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            for entries in read_overlay_entries(&overlay_dir) {
                let phases: Vec<String> = entries
                    .iter()
                    .filter_map(|v| v["command"]["phase"].as_str().map(str::to_owned))
                    .collect();
                if phases.ends_with(&["acting".to_owned(), "resting".to_owned()]) {
                    return phases;
                }
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("driver error transitions acting -> resting");
    assert!(phases_after_err.ends_with(&["acting".to_owned(), "resting".to_owned()]));

    // 2. Cancellation path: drop guard transitions acting -> resting.
    std::fs::write(&mode_file, "hang\n").unwrap();
    let eng = rig.engine.clone();
    let task = tokio::spawn(async move {
        let _ = eng
            .call(bound_ctx(), AppMethod::PressKey, json!({"key": "b"}))
            .await;
    });
    let wait_start = std::time::Instant::now();
    while !click_started.exists() {
        assert!(wait_start.elapsed() < Duration::from_secs(10));
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    task.abort();
    let _ = task.await;
    let phases_after_cancel = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            for entries in read_overlay_entries(&overlay_dir) {
                let phases: Vec<String> = entries
                    .iter()
                    .filter_map(|v| v["command"]["phase"].as_str().map(str::to_owned))
                    .collect();
                if phases.iter().filter(|p| p.as_str() == "resting").count() >= 2 {
                    return phases;
                }
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("cancelled input transitions acting -> resting");
    assert_eq!(
        phases_after_cancel.last().map(String::as_str),
        Some("resting")
    );

    // 3. Cancellation under secure input must hide (secure_input), never redraw resting.
    std::fs::remove_file(&click_started).unwrap();
    std::fs::write(&click_release, "go").unwrap();
    let wait_release = std::time::Instant::now();
    while click_release.exists() {
        assert!(wait_release.elapsed() < Duration::from_secs(10));
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let eng = rig.engine.clone();
    let task = tokio::spawn(async move {
        let _ = eng
            .call(bound_ctx(), AppMethod::PressKey, json!({"key": "c"}))
            .await;
    });
    let wait_start = std::time::Instant::now();
    while !click_started.exists() {
        assert!(wait_start.elapsed() < Duration::from_secs(10));
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    rig.engine
        .secure_input_override
        .store(true, std::sync::atomic::Ordering::Release);
    task.abort();
    let _ = task.await;
    let after_secure_cancel = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            for entries in read_overlay_entries(&overlay_dir) {
                let cmds: Vec<Value> = entries.into_iter().map(|v| v["command"].clone()).collect();
                if let Some((idx, _)) = cmds
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c["phase"] == "acting")
                    .nth(2)
                    && cmds.len() > idx + 1
                {
                    return cmds[idx + 1..].to_vec();
                }
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("cancelled input under secure input hides overlay");
    assert!(
        !after_secure_cancel
            .iter()
            .any(|c| c["op"] == "show" || c["phase"] == "resting"),
        "{after_secure_cancel:?}"
    );
    assert!(
        after_secure_cancel
            .iter()
            .any(|c| c["op"] == "hide" && c["reason"] == "secure_input"),
        "{after_secure_cancel:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn executable_app_emits_executable_entry_in_capability_manifest() {
    let extra = r#"
        if name == "list_apps":
            reply_ok(req_id, {"apps": [{"pid": 42, "name": "MyApp", "executable": "/usr/local/bin/my-app"}]}); handled = True
        elif name == "list_windows":
            reply_ok(req_id, {"windows": [{"pid": 42, "window_id": 7, "app_name": "MyApp", "title": "Main", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 400, "height": 300}}]}); handled = True
"#;
    let rig = DriverRig::plain(extra, desk_with(Some(AppAnswer::AlwaysAllow)));
    let reply = wait_fake_driver_startup(
        &rig.log,
        rig.engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"name": "MyApp", "window_id": 7}),
        ),
    )
    .await
    .expect("bind");
    assert_eq!(reply.value["binding"]["windowId"], json!(7));

    let manifest = std::fs::read_to_string(rig.dir.path().join("cua/capability-manifest.yaml"))
        .expect("manifest");
    assert!(
        manifest.contains(r#"    - executable: "/usr/local/bin/my-app" # names: []"#),
        "{manifest}"
    );
    assert!(
        !manifest.contains(r#"bundle_id: "/usr/local/bin/my-app""#),
        "{manifest}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn run_end_clears_active_session_and_lease_immediately_and_ignores_person_stop() {
    let rig = DriverRig::bound_helper_with(AppAnswer::AlwaysAllow, |dir| {
        format!(
            r#"
        if not hasattr(log_event, "_f1_started"):
            log_event._f1_started = True
            def watch_overlay():
                try:
                    ov_fd = overlay_fd()
                    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as ov:
                        open({ready:?}, "w").write("ready\n")
                        for ov_line in ov:
                            msg = json.loads(ov_line)
                            seq = msg.get("seq", 0)
                            if msg.get("command", {{}}).get("op") == "barrier_person_stop" and seq > 0:
                                os.write(ov_fd, b'{{"personStop":"person_panic_chord"}}\n')
                                os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                except Exception: pass
            threading.Thread(target=watch_overlay, daemon=True).start()
"#,
            ready = dir.join("f1.ready").display().to_string(),
        )
    })
    .await;
    let ready = rig.dir.path().join("f1.ready");
    assert!(rig.engine.cua_activity_state().active);
    let wait_ready = std::time::Instant::now();
    while !ready.exists() {
        assert!(wait_ready.elapsed() < Duration::from_secs(10));
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    AppEngine::clear_thread_cursors(&*rig.engine, "thread-a");
    assert!(!rig.engine.cua_activity_state().active);

    let outcome = {
        let inner = rig.engine.inner.lock().await;
        inner
            .driver
            .as_ref()
            .unwrap()
            .send_overlay_and_wait(json!({"op": "barrier_person_stop"}), Duration::from_secs(5))
            .await
    };
    assert_eq!(outcome, OverlayHideOutcome::Confirmed);
    assert!(!rig.engine.is_emergency_stopped());

    rig.engine
        .call(bound_ctx(), AppMethod::PressKey, json!({"key": "a"}))
        .await
        .expect("press_key");
    assert!(rig.engine.cua_activity_state().active);
    assert!(
        rig.engine
            .active_until
            .load(std::sync::atomic::Ordering::Acquire)
            > 0
    );
    AppEngine::clear_thread_cursors(&*rig.engine, "thread-a");
    assert!(!rig.engine.cua_activity_state().active);
    assert_eq!(
        rig.engine
            .active_until
            .load(std::sync::atomic::Ordering::Acquire),
        0
    );
}

#[tokio::test(start_paused = true)]
async fn lease_and_session_expiry_automatically_publishes_inactive_activity_state() {
    let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
    let mut rx = engine.watch_cua_activity();
    assert!(!rx.borrow_and_update().active);

    let thread = ThreadId::new("thread-exp");
    engine
        .activity_handle()
        .touch_lease(&thread, now_ms().saturating_add(APP_LEASE_IDLE_MS));
    engine.activity_handle().touch_session(&thread);
    assert!(rx.borrow_and_update().active);

    tokio::time::advance(Duration::from_millis(APP_LEASE_IDLE_MS as u64 + 50)).await;
    tokio::time::timeout(Duration::from_secs(1), rx.changed())
        .await
        .expect("expiry timer")
        .expect("open");
    assert!(!rx.borrow_and_update().active);
    assert_eq!(
        engine
            .active_until
            .load(std::sync::atomic::Ordering::Acquire),
        0
    );
}

#[cfg(unix)]
#[tokio::test]
async fn list_windows_with_pid_falls_back_to_unfiltered_listing_when_app_not_admitted() {
    let extra = r#"
        if name == "list_apps":
            reply_ok(req_id, {"apps": [
                {"pid": 77, "bundle_id": "com.apple.ActivityMonitor", "name": "Activity Monitor"},
                {"pid": 99, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"}
            ]}); handled = True
        elif name == "list_windows":
            if "pid" in args:
                manifest_text = ""
                if "--capability-manifest" in sys.argv:
                    idx = sys.argv.index("--capability-manifest")
                    if idx + 1 < len(sys.argv) and os.path.exists(sys.argv[idx + 1]):
                        manifest_text = open(sys.argv[idx + 1]).read()
                req_pid = args.get("pid")
                req_bundle = {77: "com.apple.ActivityMonitor", 99: "com.apple.TextEdit"}.get(req_pid)
                if req_bundle and req_bundle not in manifest_text:
                    reply_err(req_id, {"status": "refused", "refusal": {"code": "bounded_resource_outside_manifest", "message": f"pid {req_pid} outside manifest"}}, "outside manifest")
                else:
                    reply_ok(req_id, {"windows": [{"pid": 77, "window_id": 701, "title": "Activity Monitor", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 900, "height": 600}}]})
            else:
                reply_ok(req_id, {"windows": [
                    {"pid": 77, "window_id": 701, "title": "Activity Monitor", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 900, "height": 600}},
                    {"pid": 99, "window_id": 901, "title": "Other", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 400, "height": 300}}
                ], "count": 2})
            handled = True
"#;
    let rig = DriverRig::helper(extra, desk_with(Some(AppAnswer::AllowOnce)));

    let reply = wait_fake_driver_startup(
        &rig.log,
        rig.engine
            .call(startup_ctx(), AppMethod::ListWindows, json!({"pid": 77})),
    )
    .await
    .expect("list_windows pid 77");
    let windows = reply.value["windows"].as_array().unwrap();
    assert_eq!(
        (windows.len(), &windows[0]["pid"], &windows[0]["window_id"]),
        (1, &json!(77), &json!(701))
    );
    assert!(!rig.engine.pause().is_paused());

    let bound = wait_fake_driver_startup(
        &rig.log,
        rig.engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundleId": "com.apple.ActivityMonitor", "windowId": 701}),
        ),
    )
    .await
    .expect("bind camelCase");
    assert_eq!(bound.value["window_id"], json!(701));
    assert!(!rig.engine.pause().is_paused());

    let reply_other = rig
        .engine
        .call(ctx(None, None), AppMethod::ListWindows, json!({"pid": 99}))
        .await
        .expect("fallback for pid 99");
    let other = reply_other.value["windows"].as_array().unwrap();
    assert_eq!(
        (other.len(), &other[0]["pid"], &other[0]["window_id"]),
        (1, &json!(99), &json!(901))
    );
    assert!(!rig.engine.pause().is_paused());
}

#[tokio::test]
async fn monitored_human_event_respects_active_window_and_still_pauses_after_backward_clock_step() {
    let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
    let t0 = now_ms();
    engine
        .active_until
        .store(t0 + 60_000, std::sync::atomic::Ordering::Release);

    assert!(!record_monitored_human_input(
        &engine.pause,
        &engine.window_yield,
        &engine.cursor_phases,
        &engine.active_cursor_targets,
        &engine.active_until,
        &engine.live_control_state,
        MonitoredHumanEvent {
            now: t0 + 60_001,
            at: t0 + 60_000,
            kinds: &[super::super::input_log::InputKind::Pointer]
        },
    ));
    assert!(!engine.pause().is_paused());

    let t_step = t0 - 2_000;
    assert!(record_monitored_human_input(
        &engine.pause,
        &engine.window_yield,
        &engine.cursor_phases,
        &engine.active_cursor_targets,
        &engine.active_until,
        &engine.live_control_state,
        MonitoredHumanEvent {
            now: t_step + 100,
            at: t_step + 50,
            kinds: &[super::super::input_log::InputKind::Keyboard]
        },
    ));
    assert!(!engine.pause().is_paused());
    assert_ne!(
        engine
            .availability_diagnostic(&ThreadId::new("thread-a"))
            .await
            .reason,
        AppAvailabilityReason::PausedByHumanInput
    );
}

#[cfg(unix)]
#[tokio::test]
async fn screenshot_succeeds_and_sync_caches_when_driver_reports_macos_cursor_overlay_unavailable()
{
    let extra = r#"
        start_overlay_watcher()
        if name in ("set_agent_cursor_theme", "set_agent_cursor_motion", "set_agent_cursor_badge", "set_agent_cursor_enabled"):
            reply_err(req_id, {"status": "refused", "refusal": {"code": "facility_unavailable", "facility": "macos_cursor_overlay", "message": "macOS agent cursor overlay is unavailable"}}, "unavailable"); handled = True
        elif name == "get_window_state":
            reply_win(req_id, shot=True); handled = True
"#;
    let rig = DriverRig::bound_helper(extra, AppAnswer::AllowOnce).await;
    assert!(
        rig.engine
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
            .expect("shot1")
            .image
            .is_some()
    );
    assert!(
        rig.engine
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
            .expect("shot2")
            .image
            .is_some()
    );
    assert!(
        read_jsonl(&rig.log)
            .iter()
            .all(|e| !(e["tool"] == "set_agent_cursor_enabled"
                && e["args"]["enabled"] == json!(true)))
    );
}
