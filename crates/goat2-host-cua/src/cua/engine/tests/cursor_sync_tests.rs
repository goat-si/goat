#[cfg(unix)]
#[tokio::test]
async fn slow_call_timeout_preserves_leases_while_dead_driver_drops_them() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let mode_file = dir.path().join("key-mode");
    std::fs::write(&mode_file, "fast").unwrap();
    let extra = format!(
        r#"
        if name == "press_key":
            mode = open({mode_file:?}).read().strip()
            if mode == "slow":
                time.sleep(2.5)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
                send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"status": "ok", "dispatched": True, "effect": "confirmed", "focused": True}})}})
                handled = True
            elif mode == "crash":
                sys.exit(1)
            else:
                send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"status": "ok", "dispatched": True, "effect": "confirmed", "focused": True}})}})
                handled = True
"#,
        mode_file = mode_file.display().to_string(),
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "fake-driver-leases", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    let bind_for = |thread: &str| {
        let mut c = ctx(None, None);
        c.thread = ThreadId::new(thread);
        c
    };
    let key_for = |thread: &str, timeout: Duration| {
        let mut c = bound_ctx();
        c.thread = ThreadId::new(thread);
        c.deadline = tokio::time::Instant::now() + timeout;
        c
    };

    let _ = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx_from(bind_for("thread-a")),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind A");
    // The second thread admits the same app, so this call reuses the running driver.
    let _ = engine
        .call(
            bind_for("thread-b"),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        )
        .await
        .expect("bind B");

    // Thread A acquires a lease with a fast window-scoped press_key.
    let _ = engine
        .call(
            key_for("thread-a", Duration::from_secs(5)),
            AppMethod::PressKey,
            json!({"key": "a"}),
        )
        .await
        .expect("fast press_key acquires lease");

    // Next call from Thread A times out while the driver stays alive.
    std::fs::write(&mode_file, "slow").unwrap();
    let timeout_err = engine
        .call(
            key_for("thread-a", Duration::from_millis(250)),
            AppMethod::PressKey,
            json!({"key": "a"}),
        )
        .await
        .unwrap_err();
    assert_eq!(timeout_err.code(), "unknown_outcome");
    assert!(
        engine.inner.lock().await.driver.is_some(),
        "live driver must stay cached after a single slow call timeout"
    );

    // Thread A's lease MUST still be held: Thread B cannot steal the app!
    let busy_err = engine
        .call(
            key_for("thread-b", Duration::from_secs(5)),
            AppMethod::PressKey,
            json!({"key": "a"}),
        )
        .await
        .unwrap_err();
    assert_eq!(
        busy_err.code(),
        "app_busy",
        "single slow call timeout must NOT drop Thread A's lease"
    );

    // Now crash the driver on Thread A's next call -> dead driver MUST be evicted and leases dropped.
    std::fs::write(&mode_file, "crash").unwrap();
    let crash_err = engine
        .call(
            key_for("thread-a", Duration::from_secs(5)),
            AppMethod::PressKey,
            json!({"key": "a"}),
        )
        .await
        .unwrap_err();
    assert_eq!(crash_err.code(), "unknown_outcome");
    assert!(
        engine.inner.lock().await.driver.is_none(),
        "crashed driver must be evicted"
    );

    // After driver drop, leases are cleared and Thread B can cleanly acquire the app on a fresh driver.
    std::fs::write(&mode_file, "fast").unwrap();
    let recovered = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx_from(key_for("thread-b", Duration::from_secs(5))),
            AppMethod::PressKey,
            json!({"key": "a"}),
        ),
    )
    .await
    .expect("thread-b recovers after dead driver drops leases");
    assert_eq!(recovered.effect, Effect::Started);
}

#[tokio::test]
async fn cursor_badge_tracks_pending_approvals_and_multi_thread_leases() {
    let desk = Arc::new(Desk::default());
    let engine = engine_with_binding(desk.clone()).await;
    assert!(!engine.cursor_config().waiting_for_user);
    assert_eq!(engine.cursor_config().active_bots, 1);

    // Trigger an app approval request -> waiting_for_user flips true so minimal badge shows.
    let err = engine
        .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "app_needs_approval");
    assert!(engine.cursor_config().waiting_for_user);
    assert!(engine.cursor_config().show_session_label());

    // Approve the app -> waiting_for_user clears on next check.
    *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
    let _ = engine
        .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
        .await;
    assert!(!engine.cursor_config().waiting_for_user);
}

#[cfg(unix)]
#[tokio::test]
async fn forwarded_calls_and_cursor_controls_share_host_cursor_session() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("session-calls.jsonl");
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=";
    let extra = format!(
        r#"
        if "_sessions" not in globals():
            globals()["_sessions"] = {{}}
        sessions = globals()["_sessions"]
        has_session = "session" in args
        session_key = args.get("session") or "mcp-implicit"
        session_state = sessions.setdefault(session_key, {{"enabled": True, "theme": None, "motion": None, "badge": None}})
        if name == "set_agent_cursor_theme":
            session_state["theme"] = args.get("theme_id")
        elif name == "set_agent_cursor_motion":
            session_state["motion"] = args.get("style")
        elif name == "set_agent_cursor_badge":
            session_state["badge"] = args.get("show_session_label")
        elif name == "set_agent_cursor_enabled":
            session_state["enabled"] = bool(args.get("enabled", True))
        log_event({{
            "event": "session_audit",
            "tool": name,
            "has_session": has_session,
            "session": session_key,
            "session_enabled": session_state["enabled"],
        }})
        if name == "get_window_state":
            content = [{{"type": "text", "text": "window"}}]
            if args.get("include_screenshot"):
                content.append({{"type": "image", "mimeType": "image/png", "data": "{png_b64}"}})
            send({{"jsonrpc": "2.0", "id": req_id, "result": {{
                "content": content,
                "structuredContent": {{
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
                    ]
                }},
                "isError": False
            }}}})
            handled = True
        elif name == "launch_app":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"launched": True, "pid": 42, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"}})}})
            handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "fake-driver-session", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    let expects_hot_reload = crate::cua::desktop::input_plan::driver_version_at_least(
        super::super::pin::DRIVER_VERSION,
        crate::cua::driver::MANIFEST_HOT_RELOAD_MIN_DRIVER_VERSION,
    );
    let _ = wait_fake_driver_startup(
        &log,
        engine.call(startup_ctx(), AppMethod::ListApps, json!({})),
    )
    .await
    .expect("list_apps");
    // Admitting TextEdit hot-reloads in place on >= 0.73.1-goat.15, or reconfigures cleanly on
    // earlier versions.
    let bind_call = engine.call(
        startup_ctx(),
        AppMethod::BindApp,
        json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
    );
    let _ = if expects_hot_reload {
        bind_call.await
    } else {
        wait_fake_driver_startup(&log, bind_call).await
    }
    .expect("bind_app");
    let _ = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("get_window_state");
    let shot = engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("screenshot");
    assert!(shot.image.is_some());
    let element_ref = shot.value["elements"][0]["ref"].clone();
    let _ = engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": element_ref}),
        )
        .await
        .expect("click");
    let _ = engine
        .call(
            ctx(None, None),
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.apple.TextEdit"}),
        )
        .await
        .expect("launch_app");

    let audits: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|e| e.get("event").and_then(Value::as_str) == Some("session_audit"))
        .collect();

    // Sessionless discovery tools must never receive `"session"`.
    for entry in audits
        .iter()
        .filter(|e| matches!(e["tool"].as_str(), Some("list_apps" | "list_windows")))
    {
        assert_eq!(
            entry["has_session"],
            Value::Bool(false),
            "{} must not include session field: {entry}",
            entry["tool"]
        );
    }

    // Every cursor control, observe, click, and launch call must use the active driver
    // generation's scoped host session (`goat-host-<gen>`) and never split across `"mcp-implicit"`.
    // Direct drivers >= 0.73.1-goat.15 hot-reload in place on generation 1; older versions
    // reconfigure into generation 2 on `bind_app`.
    let gen1_session = super::super::cursor_sync::host_cursor_session_for_generation(1);
    let gen2_session = super::super::cursor_sync::host_cursor_session_for_generation(2);
    let active_action_session = if expects_hot_reload {
        gen1_session.as_str()
    } else {
        gen2_session.as_str()
    };
    let allowed_sessions = [gen1_session.as_str(), gen2_session.as_str()];
    let session_tools = [
        "start_session",
        "set_agent_cursor_theme",
        "set_agent_cursor_motion",
        "set_agent_cursor_badge",
        "set_agent_cursor_enabled",
        "get_window_state",
        "click",
        "launch_app",
    ];
    for tool in session_tools {
        let matching: Vec<&Value> = audits
            .iter()
            .filter(|e| e["tool"].as_str() == Some(tool))
            .collect();
        assert!(!matching.is_empty(), "expected at least one {tool} call");
        for entry in matching {
            assert_eq!(
                entry["has_session"],
                Value::Bool(true),
                "{tool} must carry explicit session: {entry}"
            );
            let session = entry["session"].as_str().unwrap_or("");
            if matches!(tool, "get_window_state" | "click" | "launch_app") {
                assert_eq!(
                    session, active_action_session,
                    "{tool} must share active generation host session, never mcp-implicit: {entry}"
                );
            } else {
                assert!(
                    allowed_sessions.contains(&session),
                    "{tool} must use generation-scoped host session, never mcp-implicit: {entry}"
                );
            }
        }
    }

    // Verify screenshot's get_window_state executed while goat-host cursor was hidden, and
    // click executed while goat-host cursor was enabled.
    let click_entry = audits
        .iter()
        .find(|e| e["tool"].as_str() == Some("click"))
        .unwrap();
    assert_eq!(click_entry["session_enabled"], Value::Bool(true));

    let observe_entries: Vec<&Value> = audits
        .iter()
        .filter(|e| e["tool"].as_str() == Some("get_window_state"))
        .collect();
    assert!(
        observe_entries
            .iter()
            .any(|e| e["session_enabled"] == Value::Bool(false)),
        "screenshot get_window_state must observe goat-host cursor disabled: {observe_entries:?}"
    );
    let last_enabled = audits
        .iter()
        .rev()
        .find(|e| e["tool"].as_str() == Some("set_agent_cursor_enabled"))
        .unwrap();
    assert_eq!(last_enabled["session_enabled"], Value::Bool(true));
}

#[cfg(unix)]
#[tokio::test]
async fn helper_fd3_person_stop_ignored_when_idle_and_triggers_when_active() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let helper_ready = dir.path().join("helper.ready");
    let idle_trigger = dir.path().join("idle-esc.trigger");
    let idle_ack = dir.path().join("idle-esc.ack");
    let active_trigger = dir.path().join("active-esc.trigger");
    let active_ack = dir.path().join("active-esc.ack");
    let extra = format!(
        r#"
        if "_esc_watcher_started" not in globals():
            globals()["_esc_watcher_started"] = True
            import threading
            def watch_triggers():
                with open({helper_ready:?}, "w") as rf:
                    rf.write("ready\n")
                    rf.flush()
                idle_sent = False
                active_sent = False
                while not active_sent:
                    if not idle_sent and os.path.exists({idle_trigger:?}):
                        os.write(overlay_fd(), b'{{"personStop":"person_panic_chord"}}\n')
                        with open({idle_ack:?}, "w") as af:
                            af.write("sent\n")
                            af.flush()
                        idle_sent = True
                    if not active_sent and os.path.exists({active_trigger:?}):
                        os.write(overlay_fd(), b'{{"personStop":"person_panic_chord"}}\n')
                        with open({active_ack:?}, "w") as af:
                            af.write("sent\n")
                            af.flush()
                        active_sent = True
                    time.sleep(0.01)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
            threading.Thread(target=watch_triggers, daemon=True).start()
"#,
        helper_ready = helper_ready.display().to_string(),
        idle_trigger = idle_trigger.display().to_string(),
        idle_ack = idle_ack.display().to_string(),
        active_trigger = active_trigger.display().to_string(),
        active_ack = active_ack.display().to_string(),
    );
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        Some(bundle_id),
        &log,
        &extra,
    );
    let exe = write_fake_mcp_executable(dir.path(), "fake-helper-idle-esc", &script);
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
    let observed_states = Arc::new(std::sync::Mutex::new(Vec::new()));
    {
        let observed = observed_states.clone();
        engine.set_control_state_observer(Arc::new(move |state| {
            observed.lock().unwrap().push(state);
        }));
    }

    // Start the cached driver via list_apps; after it finishes, computer use is idle
    // (no in-flight call and active_until == 0).
    let _ = wait_fake_driver_startup(
        &log,
        engine.call(startup_ctx(), AppMethod::ListApps, json!({})),
    )
    .await
    .expect("initial list_apps");
    let wait_start = std::time::Instant::now();
    while !helper_ready.exists() {
        assert!(
            wait_start.elapsed() < Duration::from_secs(10),
            "fake helper watcher never started"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    let gen_before = engine.inner.lock().await.generation;

    // Send routine Esc over fd 3 while completely idle -> must be IGNORED and driver kept alive.
    std::fs::write(&idle_trigger, "go\n").unwrap();
    let ack_start = std::time::Instant::now();
    while !idle_ack.exists() {
        assert!(
            ack_start.elapsed() < Duration::from_secs(10),
            "idle Esc trigger not acknowledged"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !engine.is_emergency_stopped(),
        "routine Esc while idle must NOT enter emergency stop"
    );
    assert!(
        observed_states.lock().unwrap().is_empty(),
        "routine Esc while idle must NOT publish emergency stop"
    );
    let _ = engine
        .call(ctx(None, None), AppMethod::ListApps, json!({}))
        .await
        .expect("cached idle driver must still serve list_apps after ignored Esc");
    assert_eq!(
        engine.inner.lock().await.generation,
        gen_before,
        "ignored idle Esc must NOT kill or restart the cached idle driver"
    );

    // Remove the idle trigger before bind_app restarts the driver with an expanded manifest,
    // so the restarted helper does not replay the old idle trigger while bind_app is in-flight.
    std::fs::remove_file(&idle_trigger).unwrap();
    std::fs::remove_file(&helper_ready).unwrap();

    // Now perform a real input so active_until covers the active lease window.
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
        .call(bound_ctx(), AppMethod::PressKey, json!({"key": "a"}))
        .await
        .expect("press_key activates lease window");

    let ready2_start = std::time::Instant::now();
    while !helper_ready.exists() {
        assert!(
            ready2_start.elapsed() < Duration::from_secs(10),
            "restarted fake helper watcher never started"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    // Trigger Esc while within active_until -> must immediately enter emergency stop.
    std::fs::write(&active_trigger, "go\n").unwrap();
    let stop_wait = std::time::Instant::now();
    while !engine.is_emergency_stopped() {
        assert!(
            stop_wait.elapsed() < Duration::from_secs(5),
            "fd 3 personStop within active lease window did not trigger emergency stop"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    let seen = observed_states.lock().unwrap().clone();
    assert!(
        seen.iter()
            .any(|s| s.emergency_stopped && s.reason.as_deref() == Some(EMERGENCY_STOP_ESC_REASON)),
        "observer must receive emergency stop when active: {seen:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn cursor_sync_retries_when_enabled_call_fails_transiently() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let failed_once = dir.path().join("enabled-failed-once");
    let extra = format!(
        r#"
        if name == "set_agent_cursor_enabled" and not os.path.exists({failed_once:?}):
            with open({failed_once:?}, "w") as ff:
                ff.write("1\n")
                ff.flush()
            send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"code": "transient"}}, "try again")}})
            handled = True
"#,
        failed_once = failed_once.display().to_string(),
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "fake-driver-retry-enabled", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    // First call: set_agent_cursor_enabled fails transiently -> cursor_synced stays None.
    let _ = wait_fake_driver_startup(
        &log,
        engine.call(startup_ctx(), AppMethod::ListApps, json!({})),
    )
    .await
    .expect("first list_apps");
    assert!(
        engine.inner.lock().await.cursor_synced.is_none(),
        "cursor_synced must not be cached when enabled_ok is false"
    );

    // Second call retries sync; set_agent_cursor_enabled succeeds -> cursor_synced is cached.
    let _ = engine
        .call(ctx(None, None), AppMethod::ListApps, json!({}))
        .await
        .expect("second list_apps");
    assert!(engine.inner.lock().await.cursor_synced.is_some());

    // Third call reuses the cached sync without calling set_agent_cursor_enabled again.
    let _ = engine
        .call(ctx(None, None), AppMethod::ListApps, json!({}))
        .await
        .expect("third list_apps");

    let enabled_calls = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|e| e["tool"].as_str() == Some("set_agent_cursor_enabled"))
        .count();
    assert_eq!(enabled_calls, 2);
}

#[cfg(unix)]
#[tokio::test]
async fn driver_drop_during_badge_refresh_returns_driver_unavailable_without_panic() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let crash_on_badge = dir.path().join("crash-badge");
    let extra = format!(
        r#"
        if name == "list_apps":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"apps": [
                {{"pid": 42, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"}},
                {{"pid": 43, "bundle_id": "com.apple.Notes", "name": "Notes"}}
            ]}})}})
            handled = True
        elif name == "list_windows":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"windows": [
                {{"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {{"x": 0, "y": 0, "width": 400, "height": 300}}}},
                {{"pid": 43, "window_id": 8, "title": "Note", "layer": 0, "bounds": {{"x": 0, "y": 0, "width": 400, "height": 300}}}}
            ]}})}})
            handled = True
        elif name == "set_agent_cursor_theme" and os.path.exists({crash_on_badge:?}):
            sys.exit(1)
"#,
        crash_on_badge = crash_on_badge.display().to_string(),
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "fake-driver-badge-drop", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    let bind_for = |thread: &str| {
        let mut c = ctx(None, None);
        c.thread = ThreadId::new(thread);
        c
    };
    let _ = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx_from(bind_for("thread-a")),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind A");
    let expects_hot_reload = crate::cua::desktop::input_plan::driver_version_at_least(
        super::super::pin::DRIVER_VERSION,
        crate::cua::driver::MANIFEST_HOT_RELOAD_MIN_DRIVER_VERSION,
    );
    let bind_b = engine.call(
        startup_ctx_from(bind_for("thread-b")),
        AppMethod::BindApp,
        json!({"bundle_id": "com.apple.Notes", "window_id": 8}),
    );
    let _ = if expects_hot_reload {
        bind_b.await
    } else {
        wait_fake_driver_startup(&log, bind_b).await
    }
    .expect("bind B");

    // Thread A acquires a lease on TextEdit (active_bots == 1).
    let mut click_a = bound_ctx();
    click_a.thread = ThreadId::new("thread-a");
    let _ = engine
        .call(click_a, AppMethod::PressKey, json!({"key": "a"}))
        .await
        .expect("thread-a press_key");

    // Arm crash during the badge refresh triggered when thread-b bumps active_bots 1 -> 2.
    std::fs::write(&crash_on_badge, "crash\n").unwrap();
    let mut click_b = ctx(
        Some(crate::screen::app_port::AppBinding {
            pid: 43,
            window_id: 8,
        }),
        Some(json!({"id": "app-b", "kind": "app", "generation": 1})),
    );
    click_b.thread = ThreadId::new("thread-b");
    let err = engine
        .call(click_b, AppMethod::PressKey, json!({"key": "b"}))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "driver_unavailable");
    assert_eq!(err.effect(), Effect::NotSent);
}

#[cfg(unix)]
#[tokio::test]
async fn cua_actions_emit_cursor_phases_points_and_clear_on_end_and_stop() {
    use crate::cursor::CursorPhaseEvent;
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
                {"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 800, "height": 600}}
            ]})})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "fake-driver-cursor-phases", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    let events: Arc<std::sync::Mutex<Vec<CursorPhaseEvent>>> = Arc::default();
    let sink = events.clone();
    let phases = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
    engine.set_cursor_phases(phases);

    // Bind the window first.
    let _ = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind");

    // Trigger a type_text and press_key on the bound window.
    let _ = engine
        .call(bound_ctx(), AppMethod::TypeText, json!({"text": "hi"}))
        .await
        .expect("type_text");
    let _ = engine
        .call(bound_ctx(), AppMethod::PressKey, json!({"key": "Enter"}))
        .await
        .expect("press_key");

    // Trigger an invalid invoke_menu error -> guard must settle back to Resting, never stay Thinking.
    let err = engine
        .call(bound_ctx(), AppMethod::InvokeMenu, json!({}))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "invalid_argument");

    let recorded = events.lock().unwrap().clone();
    let phases_seen: Vec<_> = recorded.iter().map(|e| e.snapshot.phase.clone()).collect();
    assert!(
        phases_seen.contains(&AgentCursorPhase::Thinking),
        "{phases_seen:?}"
    );
    assert!(
        phases_seen.contains(&AgentCursorPhase::Acting),
        "{phases_seen:?}"
    );
    assert_eq!(
        recorded.last().map(|e| &e.snapshot.phase),
        Some(&AgentCursorPhase::Resting),
        "error path must settle back to Resting"
    );

    // EndForeground hides the cursor for the target.
    let _ = engine
        .call(bound_ctx(), AppMethod::EndForeground, json!({}))
        .await
        .expect("end_foreground");
    assert_eq!(
        events.lock().unwrap().last().map(|e| &e.snapshot.phase),
        Some(&AgentCursorPhase::Hidden)
    );

    // Start a fresh turn target and verify emergency_stop_all hides its cursor immediately.
    let mut turn2 = bound_ctx();
    turn2.turn_id = "turn-2".into();
    let _ = engine
        .call(turn2, AppMethod::PressKey, json!({"key": "a"}))
        .await
        .expect("turn 2 press_key");
    assert_eq!(
        events.lock().unwrap().last().map(|e| &e.snapshot.phase),
        Some(&AgentCursorPhase::Resting)
    );
    let _ = engine.emergency_stop_all("user pressed Esc").await;
    assert_eq!(
        events.lock().unwrap().last().map(|e| &e.snapshot.phase),
        Some(&AgentCursorPhase::Hidden)
    );
}

#[test]
fn cua_action_points_normalizes_window_element_and_drag_coordinates() {
    let mut bound = BoundWindow::new(
        json!({"id": "app-1", "kind": "app", "generation": 1}),
        42,
        7,
        "com.apple.TextEdit".into(),
    );
    bound.window_bounds = Some(super::super::desktop::frames::Rect {
        x: 100.0,
        y: 200.0,
        w: 1000.0,
        h: 500.0,
    });
    let mut frames = super::super::desktop::frames::ElementFrames::default();
    frames.insert(
        "el_1".into(),
        super::super::desktop::frames::Placed {
            frame: super::super::desktop::frames::Rect {
                x: 300.0,
                y: 300.0,
                w: 100.0,
                h: 50.0,
            },
            window: bound.window_bounds,
            sheet: None,
        },
    );
    bound.frames = Some(frames);

    // Window point (250, 125) on 1000x500 -> (0.25, 0.25), acting = true.
    let click_pts = cua_action_points(
        "click",
        &Map::new(),
        Some((250.0, 125.0)),
        Some(&bound),
        None,
    );
    assert_eq!(click_pts.len(), 1);
    assert!(click_pts[0].1);
    assert!((click_pts[0].0.fx - 0.25).abs() < 1e-6);
    assert!((click_pts[0].0.fy - 0.25).abs() < 1e-6);

    // Element token center: (300 + 50 - 100)/1000 = 0.25, (300 + 25 - 200)/500 = 0.25.
    let mut el_args = Map::new();
    el_args.insert("element_token".into(), json!("el_1"));
    let el_pts = cua_action_points("click", &el_args, None, Some(&bound), None);
    assert_eq!(el_pts.len(), 1);
    assert!((el_pts[0].0.fx - 0.25).abs() < 1e-6);
    assert!((el_pts[0].0.fy - 0.25).abs() < 1e-6);

    // Drag emits Moving at `from` and Acting at `to`.
    let mut drag_args = Map::new();
    drag_args.insert("from_point".into(), json!([100.0, 100.0]));
    drag_args.insert("to_point".into(), json!([500.0, 250.0]));
    let drag_pts = cua_action_points("drag", &drag_args, None, Some(&bound), None);
    assert_eq!(drag_pts.len(), 2);
    assert!(!drag_pts[0].1);
    assert!((drag_pts[0].0.fx - 0.1).abs() < 1e-6 && (drag_pts[0].0.fy - 0.2).abs() < 1e-6);
    assert!(drag_pts[1].1);
    assert!((drag_pts[1].0.fx - 0.5).abs() < 1e-6 && (drag_pts[1].0.fy - 0.5).abs() < 1e-6);

    // move_cursor emits Moving (acting = false).
    let move_pts = cua_action_points(
        "move_cursor",
        &Map::new(),
        Some((500.0, 250.0)),
        Some(&bound),
        None,
    );
    assert_eq!(move_pts.len(), 1);
    assert!(!move_pts[0].1);
}

#[cfg(unix)]
#[tokio::test]
async fn screenshot_privacy_refusal_and_error_keep_driver_cursor_hidden_and_invalidate_cache() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let mode_file = dir.path().join("shot-mode");
    std::fs::write(&mode_file, "private").unwrap();
    let extra = format!(
        r#"
        if name == "list_apps":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"apps": [
                {{"pid": 42, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"}}
            ]}})}})
            handled = True
        elif name == "list_windows":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"windows": [
                {{"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {{"x": 0, "y": 0, "width": 400, "height": 300}}}}
            ]}})}})
            handled = True
        elif name == "get_window_state":
            mode = open({mode_file:?}).read().strip()
            if mode == "error":
                send({{"jsonrpc": "2.0", "id": req_id, "result": {{"isError": True, "content": [{{"type": "text", "text": "capture failed"}}], "structuredContent": {{"code": "capture_failed", "message": "capture failed"}}}}}})
            else:
                title = "Secret - Private Browsing" if mode == "private" else "Notes"
                content = [{{"type": "text", "text": "window"}}]
                if args.get("include_screenshot"):
                    content.append({{"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII="}})
                send({{"jsonrpc": "2.0", "id": req_id, "result": {{
                    "content": content,
                    "isError": False,
                    "structuredContent": {{
                        "pid": 42,
                        "window_id": 7,
                        "window_title": title,
                        "snapshot_id": "snap-1",
                        "window_bounds": {{"x": 0, "y": 0, "w": 400, "h": 300}},
                        "screenshot_width": 1,
                        "screenshot_height": 1,
                        "tree_markdown": "- [0] AXWindow \"Doc\"",
                        "elements_complete": True,
                        "elements": [{{"element_index": 0, "element_token": "tok-win", "role": "AXWindow", "label": "Doc", "frame": {{"x": 0, "y": 0, "w": 400, "h": 300}}}}]
                    }}
                }}}})
            handled = True
"#,
        mode_file = mode_file.display().to_string(),
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "fake-driver-shot-fence", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    let _ = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind");
    assert!(engine.inner.lock().await.cursor_synced.is_some());

    let read_cursor_calls = |path: &std::path::Path| -> Vec<(String, Option<bool>)> {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter_map(|e| {
                let tool = e["tool"].as_str()?.to_owned();
                if tool == "set_agent_cursor_enabled" || tool == "get_window_state" {
                    let enabled = e["args"]["enabled"].as_bool();
                    Some((tool, enabled))
                } else {
                    None
                }
            })
            .collect()
    };

    // 1. Privacy refusal (private browsing title) must NOT re-enable driver cursor, must
    //    invalidate `cursor_synced`, and must NOT set `capture_cancel_dirty`.
    let before = read_cursor_calls(&log).len();
    let err = engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect_err("private browsing title must refuse screenshot");
    assert_eq!(err.code(), "secure_input_active");
    let seq = &read_cursor_calls(&log)[before..];
    assert_eq!(
        seq,
        &[
            ("set_agent_cursor_enabled".to_owned(), Some(false)),
            ("get_window_state".to_owned(), None),
        ],
        "privacy refusal must keep driver cursor hidden after capture: {seq:?}"
    );
    assert!(
        engine.inner.lock().await.cursor_synced.is_none(),
        "cursor_synced must be invalidated when driver cursor stays hidden"
    );
    assert!(
        !engine
            .capture_cancel_dirty
            .load(std::sync::atomic::Ordering::SeqCst),
        "privacy refusal must not mark capture_cancel_dirty"
    );

    // 2. Subsequent allowed screenshot must re-sync cursor on entry, hide before capture, and
    //    restore only AFTER privacy passes.
    std::fs::write(&mode_file, "ok").unwrap();
    let before = read_cursor_calls(&log).len();
    let _ = engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("normal screenshot succeeds");
    let seq = &read_cursor_calls(&log)[before..];
    assert_eq!(
        seq,
        &[
            ("set_agent_cursor_enabled".to_owned(), Some(true)),
            ("set_agent_cursor_enabled".to_owned(), Some(false)),
            ("get_window_state".to_owned(), None),
            ("set_agent_cursor_enabled".to_owned(), Some(true)),
        ],
        "allowed screenshot must re-sync, hide, capture, then restore: {seq:?}"
    );
    assert!(engine.inner.lock().await.cursor_synced.is_some());

    // 3. Capture error must NOT restore driver cursor and must invalidate `cursor_synced`.
    std::fs::write(&mode_file, "error").unwrap();
    let before = read_cursor_calls(&log).len();
    let _ = engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect_err("capture failure returns error");
    let seq = &read_cursor_calls(&log)[before..];
    assert_eq!(
        seq,
        &[
            ("set_agent_cursor_enabled".to_owned(), Some(false)),
            ("get_window_state".to_owned(), None),
        ],
        "capture error must not re-enable driver cursor: {seq:?}"
    );
    assert!(
        engine.inner.lock().await.cursor_synced.is_none(),
        "cursor_synced must stay invalidated after capture error"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn screenshot_safety_blocker_during_capture_keeps_driver_cursor_hidden() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let gate_path = dir.path().join("gate.sock");
    let gate = tokio::net::UnixListener::bind(&gate_path).unwrap();
    let extra = format!(
        r#"
        import socket
        if name == "list_apps":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"apps": [
                {{"pid": 42, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"}}
            ]}})}})
            handled = True
        elif name == "list_windows":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"windows": [
                {{"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {{"x": 0, "y": 0, "width": 400, "height": 300}}}}
            ]}})}})
            handled = True
        elif name == "get_window_state":
            sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            sock.connect({gate_path:?})
            sock.sendall(b"in\n")
            sock.recv(16)
            sock.close()
            content = [{{"type": "text", "text": "window"}}]
            if args.get("include_screenshot"):
                content.append({{"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII="}})
            send({{"jsonrpc": "2.0", "id": req_id, "result": {{
                "content": content,
                "isError": False,
                "structuredContent": {{
                    "pid": 42,
                    "window_id": 7,
                    "window_title": "Doc",
                    "snapshot_id": "snap-1",
                    "window_bounds": {{"x": 0, "y": 0, "w": 400, "h": 300}},
                    "screenshot_width": 1,
                    "screenshot_height": 1,
                    "tree_markdown": "- [0] AXWindow \"Doc\"",
                    "elements_complete": True,
                    "elements": [{{"element_index": 0, "element_token": "tok-win", "role": "AXWindow", "label": "Doc", "frame": {{"x": 0, "y": 0, "w": 400, "h": 300}}}}]
                }}
            }}}})
            handled = True
"#,
        gate_path = gate_path.display().to_string(),
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "fake-driver-shot-blocker", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));

    let _ = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind");

    let count_enabled = || -> Vec<(String, Option<bool>)> {
        std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter_map(|e| {
                let tool = e["tool"].as_str()?.to_owned();
                if tool == "set_agent_cursor_enabled" || tool == "get_window_state" {
                    Some((tool, e["args"]["enabled"].as_bool()))
                } else {
                    None
                }
            })
            .collect()
    };

    let before = count_enabled().len();
    let engine_shot = engine.clone();
    let shot_task = tokio::spawn(async move {
        engine_shot
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
    });

    // Wait deterministically until get_window_state is in flight, then trip emergency stop. The
    // driver's "in" is read first: closing the gate with it unread resets the connection, and a
    // driver that reached recv() late then died instead of answering (3/50 under CPU load).
    let (mut stream, _) = gate.accept().await.unwrap();
    let mut entered = [0u8; 3];
    stream
        .read_exact(&mut entered)
        .await
        .expect("the held driver says it is in");
    assert_eq!(&entered, b"in\n");
    engine.pause().emergency_stop(100, "user pressed Esc");
    stream.write_all(b"go\n").await.unwrap();
    drop(stream);

    // The stop landed while the driver captured: the frame is dropped (capture_stop_refusal).
    let refused = shot_task
        .await
        .unwrap()
        .expect_err("a frame captured across an emergency stop is never returned");
    assert_eq!(refused.code(), "computer_use_emergency_stopped");
    let seq = &count_enabled()[before..];
    assert_eq!(
        seq,
        &[
            ("set_agent_cursor_enabled".to_owned(), Some(false)),
            ("get_window_state".to_owned(), None),
        ],
        "safety blocker raised mid-capture must suppress driver cursor restore: {seq:?}"
    );
    assert!(
        engine.inner.lock().await.cursor_synced.is_none(),
        "cursor_synced must stay invalidated when blocker suppressed restore"
    );
}
