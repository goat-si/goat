#[cfg(unix)]
#[tokio::test]
async fn slow_call_timeout_preserves_leases_while_dead_driver_drops_them() {
    let rig = DriverRig::plain_with(desk_with(Some(AppAnswer::AlwaysAllow)), |dir| {
        let mode_file = dir.join("key-mode");
        std::fs::write(&mode_file, "fast").unwrap();
        format!(
            r#"
        if name == "press_key":
            mode = open({mode_file:?}).read().strip()
            if mode == "slow":
                time.sleep(2.5)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
                reply_ok(req_id, {{"status": "ok", "dispatched": True, "effect": "confirmed", "focused": True}}); handled = True
            elif mode == "crash":
                sys.exit(1)
            else:
                reply_ok(req_id, {{"status": "ok", "dispatched": True, "effect": "confirmed", "focused": True}}); handled = True
"#,
            mode_file = mode_file.display().to_string(),
        )
    });
    let mode_file = rig.dir.path().join("key-mode");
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

    wait_fake_driver_startup(
        &rig.log,
        rig.engine.call(
            startup_ctx_from(bind_for("thread-a")),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind A");
    rig.engine
        .call(
            bind_for("thread-b"),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        )
        .await
        .expect("bind B");

    // Thread A acquires a lease with a fast press_key.
    rig.engine
        .call(
            key_for("thread-a", Duration::from_secs(5)),
            AppMethod::PressKey,
            json!({"key": "a"}),
        )
        .await
        .expect("fast press_key");

    // Slow timeout preserves live driver & lease.
    std::fs::write(&mode_file, "slow").unwrap();
    let timeout_err = rig
        .engine
        .call(
            key_for("thread-a", Duration::from_millis(250)),
            AppMethod::PressKey,
            json!({"key": "a"}),
        )
        .await
        .unwrap_err();
    assert_eq!(timeout_err.code(), "unknown_outcome");
    assert!(rig.engine.inner.lock().await.driver.is_some());

    // Thread B cannot steal Thread A's lease.
    let busy_err = rig
        .engine
        .call(
            key_for("thread-b", Duration::from_secs(5)),
            AppMethod::PressKey,
            json!({"key": "a"}),
        )
        .await
        .unwrap_err();
    assert_eq!(busy_err.code(), "app_busy");

    // Crash evicts driver and drops leases so Thread B recovers.
    std::fs::write(&mode_file, "crash").unwrap();
    let crash_err = rig
        .engine
        .call(
            key_for("thread-a", Duration::from_secs(5)),
            AppMethod::PressKey,
            json!({"key": "a"}),
        )
        .await
        .unwrap_err();
    assert_eq!(crash_err.code(), "unknown_outcome");
    assert!(rig.engine.inner.lock().await.driver.is_none());

    std::fs::write(&mode_file, "fast").unwrap();
    let recovered = wait_fake_driver_startup(
        &rig.log,
        rig.engine.call(
            startup_ctx_from(key_for("thread-b", Duration::from_secs(5))),
            AppMethod::PressKey,
            json!({"key": "a"}),
        ),
    )
    .await
    .expect("thread-b recovers");
    assert_eq!(recovered.effect, Effect::Started);
}

#[tokio::test]
async fn cursor_badge_tracks_pending_approvals_and_multi_thread_leases() {
    let desk = Arc::new(Desk::default());
    let engine = engine_with_binding(desk.clone()).await;
    assert!(!engine.cursor_config().waiting_for_user);
    assert_eq!(engine.cursor_config().active_bots, 1);

    let err = engine
        .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "app_needs_approval");
    assert!(engine.cursor_config().waiting_for_user);
    assert!(engine.cursor_config().show_session_label());

    *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
    let _ = engine
        .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
        .await;
    assert!(!engine.cursor_config().waiting_for_user);
}

#[cfg(unix)]
#[tokio::test]
async fn forwarded_calls_and_cursor_controls_share_host_cursor_session() {
    let extra = r#"
        sessions = globals().setdefault("_sessions", {})
        has_session = "session" in args
        session_key = args.get("session") or "mcp-implicit"
        st = sessions.setdefault(session_key, {"enabled": True, "theme": None, "motion": None, "badge": None})
        if name == "set_agent_cursor_theme": st["theme"] = args.get("theme_id")
        elif name == "set_agent_cursor_motion": st["motion"] = args.get("style")
        elif name == "set_agent_cursor_badge": st["badge"] = args.get("show_session_label")
        elif name == "set_agent_cursor_enabled": st["enabled"] = bool(args.get("enabled", True))
        log_event({"event": "session_audit", "tool": name, "has_session": has_session, "session": session_key, "session_enabled": st["enabled"]})
        if name == "get_window_state":
            reply_win(req_id, bounds={"x": 0, "y": 0, "w": 400, "h": 300}, shot=bool(args.get("include_screenshot"))); handled = True
        elif name == "launch_app":
            reply_ok(req_id, {"launched": True, "pid": 42, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"}); handled = True
"#;
    let rig = DriverRig::plain(extra, desk_with(Some(AppAnswer::AlwaysAllow)));
    let expects_hot_reload = crate::cua::desktop::input_plan::driver_version_at_least(
        super::super::pin::DRIVER_VERSION,
        crate::cua::driver::MANIFEST_HOT_RELOAD_MIN_DRIVER_VERSION,
    );
    wait_fake_driver_startup(
        &rig.log,
        rig.engine
            .call(startup_ctx(), AppMethod::ListApps, json!({})),
    )
    .await
    .expect("list_apps");
    let bind_call = rig.engine.call(
        startup_ctx(),
        AppMethod::BindApp,
        json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
    );
    if expects_hot_reload {
        bind_call.await
    } else {
        wait_fake_driver_startup(&rig.log, bind_call).await
    }
    .expect("bind_app");
    rig.engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("get_window_state");
    let shot = rig
        .engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("screenshot");
    assert!(shot.image.is_some());
    rig.engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": shot.value["elements"][0]["ref"]}),
        )
        .await
        .expect("click");
    rig.engine
        .call(
            ctx(None, None),
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.apple.TextEdit"}),
        )
        .await
        .expect("launch_app");

    let audits: Vec<Value> = read_jsonl(&rig.log)
        .into_iter()
        .filter(|e| e["event"] == "session_audit")
        .collect();
    for entry in audits
        .iter()
        .filter(|e| matches!(e["tool"].as_str(), Some("list_apps" | "list_windows")))
    {
        assert_eq!(entry["has_session"], Value::Bool(false), "{entry}");
    }

    let gen1 = super::super::cursor_sync::host_cursor_session_for_generation(1);
    let gen2 = super::super::cursor_sync::host_cursor_session_for_generation(2);
    let active = if expects_hot_reload {
        gen1.as_str()
    } else {
        gen2.as_str()
    };
    let allowed = [gen1.as_str(), gen2.as_str()];
    for tool in [
        "start_session",
        "set_agent_cursor_theme",
        "set_agent_cursor_motion",
        "set_agent_cursor_badge",
        "set_agent_cursor_enabled",
        "get_window_state",
        "click",
        "launch_app",
    ] {
        let matching: Vec<&Value> = audits.iter().filter(|e| e["tool"] == tool).collect();
        assert!(!matching.is_empty(), "expected {tool}");
        for entry in matching {
            assert_eq!(entry["has_session"], Value::Bool(true), "{tool}: {entry}");
            let session = entry["session"].as_str().unwrap_or("");
            if matches!(tool, "get_window_state" | "click" | "launch_app") {
                assert_eq!(session, active, "{tool}: {entry}");
            } else {
                assert!(allowed.contains(&session), "{tool}: {entry}");
            }
        }
    }
    assert_eq!(
        audits.iter().find(|e| e["tool"] == "click").unwrap()["session_enabled"],
        Value::Bool(true)
    );
    assert!(
        audits
            .iter()
            .any(|e| e["tool"] == "get_window_state" && e["session_enabled"] == Value::Bool(false))
    );
    assert_eq!(
        audits
            .iter()
            .rev()
            .find(|e| e["tool"] == "set_agent_cursor_enabled")
            .unwrap()["session_enabled"],
        Value::Bool(true)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn helper_fd3_person_stop_ignored_when_idle_and_triggers_when_active() {
    let rig = DriverRig::helper_with(desk_with(Some(AppAnswer::AlwaysAllow)), |dir| {
        format!(
            r#"
        if "_esc_watcher_started" not in globals():
            globals()["_esc_watcher_started"] = True
            def watch_triggers():
                open({ready:?}, "w").write("ready\n")
                idle_sent = active_sent = False
                while not active_sent:
                    if not idle_sent and os.path.exists({idle_t:?}):
                        os.write(overlay_fd(), b'{{"personStop":"person_panic_chord"}}\n')
                        open({idle_a:?}, "w").write("sent\n")
                        idle_sent = True
                    if not active_sent and os.path.exists({act_t:?}):
                        os.write(overlay_fd(), b'{{"personStop":"person_panic_chord"}}\n')
                        open({act_a:?}, "w").write("sent\n")
                        active_sent = True
                    time.sleep(0.01)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
            threading.Thread(target=watch_triggers, daemon=True).start()
"#,
            ready = dir.join("helper.ready").display().to_string(),
            idle_t = dir.join("idle-esc.trigger").display().to_string(),
            idle_a = dir.join("idle-esc.ack").display().to_string(),
            act_t = dir.join("active-esc.trigger").display().to_string(),
            act_a = dir.join("active-esc.ack").display().to_string(),
        )
    });
    let (helper_ready, idle_trigger, idle_ack, active_trigger) = (
        rig.dir.path().join("helper.ready"),
        rig.dir.path().join("idle-esc.trigger"),
        rig.dir.path().join("idle-esc.ack"),
        rig.dir.path().join("active-esc.trigger"),
    );
    let observed_states = Arc::new(std::sync::Mutex::new(Vec::new()));
    let obs_sink = observed_states.clone();
    rig.engine
        .set_control_state_observer(Arc::new(move |state| obs_sink.lock().unwrap().push(state)));

    wait_fake_driver_startup(
        &rig.log,
        rig.engine
            .call(startup_ctx(), AppMethod::ListApps, json!({})),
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
    let gen_before = rig.engine.inner.lock().await.generation;

    // Routine Esc while idle must be ignored and keep driver alive.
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
    assert!(!rig.engine.is_emergency_stopped());
    assert!(observed_states.lock().unwrap().is_empty());
    rig.engine
        .call(ctx(None, None), AppMethod::ListApps, json!({}))
        .await
        .expect("list_apps after ignored Esc");
    assert_eq!(rig.engine.inner.lock().await.generation, gen_before);

    std::fs::remove_file(&idle_trigger).unwrap();
    std::fs::remove_file(&helper_ready).unwrap();

    // Real input opens active lease -> Esc triggers emergency stop.
    bind_textedit(&rig.engine, &rig.log).await;
    rig.engine
        .call(bound_ctx(), AppMethod::PressKey, json!({"key": "a"}))
        .await
        .expect("press_key");
    let ready2_start = std::time::Instant::now();
    while !helper_ready.exists() {
        assert!(
            ready2_start.elapsed() < Duration::from_secs(10),
            "restarted watcher never started"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    std::fs::write(&active_trigger, "go\n").unwrap();
    let stop_wait = std::time::Instant::now();
    while !rig.engine.is_emergency_stopped() {
        assert!(
            stop_wait.elapsed() < Duration::from_secs(5),
            "fd 3 personStop did not trigger"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(
        observed_states
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.emergency_stopped && s.reason.as_deref() == Some(EMERGENCY_STOP_ESC_REASON))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn cursor_sync_retries_when_enabled_call_fails_transiently() {
    let rig = DriverRig::plain_with(Arc::new(Desk::default()), |dir| {
        format!(
            r#"
        if name == "set_agent_cursor_enabled" and not os.path.exists({failed:?}):
            open({failed:?}, "w").write("1\n")
            reply_err(req_id, {{"code": "transient"}}, "try again"); handled = True
"#,
            failed = dir.join("enabled-failed-once").display().to_string(),
        )
    });
    wait_fake_driver_startup(
        &rig.log,
        rig.engine
            .call(startup_ctx(), AppMethod::ListApps, json!({})),
    )
    .await
    .expect("first");
    assert!(rig.engine.inner.lock().await.cursor_synced.is_none());
    rig.engine
        .call(ctx(None, None), AppMethod::ListApps, json!({}))
        .await
        .expect("second");
    assert!(rig.engine.inner.lock().await.cursor_synced.is_some());
    rig.engine
        .call(ctx(None, None), AppMethod::ListApps, json!({}))
        .await
        .expect("third");
    assert_eq!(
        read_jsonl(&rig.log)
            .iter()
            .filter(|e| e["tool"] == "set_agent_cursor_enabled")
            .count(),
        2
    );
}

#[cfg(unix)]
#[tokio::test]
async fn driver_drop_during_badge_refresh_returns_driver_unavailable_without_panic() {
    let rig = DriverRig::plain_with(desk_with(Some(AppAnswer::AlwaysAllow)), |dir| {
        format!(
            r#"
        if name == "list_apps":
            reply_ok(req_id, {{"apps": [{{"pid": 42, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"}}, {{"pid": 43, "bundle_id": "com.apple.Notes", "name": "Notes"}}]}}); handled = True
        elif name == "list_windows":
            reply_ok(req_id, {{"windows": [{{"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {{"x": 0, "y": 0, "width": 400, "height": 300}}}}, {{"pid": 43, "window_id": 8, "title": "Note", "layer": 0, "bounds": {{"x": 0, "y": 0, "width": 400, "height": 300}}}}]}}); handled = True
        elif name == "set_agent_cursor_theme" and os.path.exists({crash:?}):
            sys.exit(1)
"#,
            crash = dir.join("crash-badge").display().to_string(),
        )
    });
    let bind_for = |thread: &str| {
        let mut c = ctx(None, None);
        c.thread = ThreadId::new(thread);
        c
    };
    wait_fake_driver_startup(
        &rig.log,
        rig.engine.call(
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
    let bind_b = rig.engine.call(
        startup_ctx_from(bind_for("thread-b")),
        AppMethod::BindApp,
        json!({"bundle_id": "com.apple.Notes", "window_id": 8}),
    );
    if expects_hot_reload {
        bind_b.await
    } else {
        wait_fake_driver_startup(&rig.log, bind_b).await
    }
    .expect("bind B");

    rig.engine
        .call(bound_ctx(), AppMethod::PressKey, json!({"key": "a"}))
        .await
        .expect("thread-a press_key");
    std::fs::write(rig.dir.path().join("crash-badge"), "crash\n").unwrap();
    let mut click_b = ctx(
        Some(AppBinding {
            pid: 43,
            window_id: 8,
        }),
        Some(json!({"id": "app-b", "kind": "app", "generation": 1})),
    );
    click_b.thread = ThreadId::new("thread-b");
    let err = rig
        .engine
        .call(click_b, AppMethod::PressKey, json!({"key": "b"}))
        .await
        .unwrap_err();
    assert_eq!(
        (err.code(), err.effect()),
        ("driver_unavailable", Effect::NotSent)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn cua_actions_emit_cursor_phases_points_and_clear_on_end_and_stop() {
    use crate::cursor::CursorPhaseEvent;
    use goat2_contracts::AgentCursorPhase;

    let extra = r#"
        if name == "list_windows":
            reply_ok(req_id, {"windows": [{"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 800, "height": 600}}]}); handled = True
"#;
    let rig = DriverRig::plain(extra, desk_with(Some(AppAnswer::AlwaysAllow)));
    let events: Arc<std::sync::Mutex<Vec<CursorPhaseEvent>>> = Arc::default();
    let sink = events.clone();
    rig.engine
        .set_cursor_phases(ScreenCursorPhases::new(move |e| {
            sink.lock().unwrap().push(e)
        }));
    bind_textedit(&rig.engine, &rig.log).await;

    rig.engine
        .call(bound_ctx(), AppMethod::TypeText, json!({"text": "hi"}))
        .await
        .expect("type_text");
    rig.engine
        .call(bound_ctx(), AppMethod::PressKey, json!({"key": "Enter"}))
        .await
        .expect("press_key");
    assert_eq!(
        rig.engine
            .call(bound_ctx(), AppMethod::InvokeMenu, json!({}))
            .await
            .unwrap_err()
            .code(),
        "invalid_argument"
    );

    let recorded = events.lock().unwrap().clone();
    let phases_seen: Vec<_> = recorded.iter().map(|e| e.snapshot.phase.clone()).collect();
    assert!(
        phases_seen.contains(&AgentCursorPhase::Thinking)
            && phases_seen.contains(&AgentCursorPhase::Acting)
    );
    assert_eq!(
        recorded.last().map(|e| &e.snapshot.phase),
        Some(&AgentCursorPhase::Resting)
    );

    rig.engine
        .call(bound_ctx(), AppMethod::EndForeground, json!({}))
        .await
        .expect("end_foreground");
    assert_eq!(
        events.lock().unwrap().last().map(|e| &e.snapshot.phase),
        Some(&AgentCursorPhase::Hidden)
    );

    let mut turn2 = bound_ctx();
    turn2.turn_id = "turn-2".into();
    rig.engine
        .call(turn2, AppMethod::PressKey, json!({"key": "a"}))
        .await
        .expect("turn 2 press_key");
    assert_eq!(
        events.lock().unwrap().last().map(|e| &e.snapshot.phase),
        Some(&AgentCursorPhase::Resting)
    );
    let _ = rig.engine.emergency_stop_all("user pressed Esc").await;
    assert_eq!(
        events.lock().unwrap().last().map(|e| &e.snapshot.phase),
        Some(&AgentCursorPhase::Hidden)
    );
}

#[test]
fn cua_action_points_normalizes_window_element_and_drag_coordinates() {
    use super::super::desktop::frames::{ElementFrames, Placed, Rect};
    let mut bound = BoundWindow::new(
        json!({"id": "app-1", "kind": "app", "generation": 1}),
        42,
        7,
        "com.apple.TextEdit".into(),
    );
    bound.window_bounds = Some(Rect {
        x: 100.0,
        y: 200.0,
        w: 1000.0,
        h: 500.0,
    });
    let mut frames = ElementFrames::default();
    frames.insert(
        "el_1".into(),
        Placed {
            frame: Rect {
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

    let click_pts = cua_action_points(
        "click",
        &Map::new(),
        Some((250.0, 125.0)),
        Some(&bound),
        None,
    );
    assert_eq!(click_pts.len(), 1);
    assert!(
        click_pts[0].1
            && (click_pts[0].0.fx - 0.25).abs() < 1e-6
            && (click_pts[0].0.fy - 0.25).abs() < 1e-6
    );

    let el_args = Map::from_iter([("element_token".into(), json!("el_1"))]);
    let el_pts = cua_action_points("click", &el_args, None, Some(&bound), None);
    assert_eq!(el_pts.len(), 1);
    assert!((el_pts[0].0.fx - 0.25).abs() < 1e-6 && (el_pts[0].0.fy - 0.25).abs() < 1e-6);

    let drag_args = Map::from_iter([
        ("from_point".into(), json!([100.0, 100.0])),
        ("to_point".into(), json!([500.0, 250.0])),
    ]);
    let drag_pts = cua_action_points("drag", &drag_args, None, Some(&bound), None);
    assert_eq!(drag_pts.len(), 2);
    assert!(
        !drag_pts[0].1
            && (drag_pts[0].0.fx - 0.1).abs() < 1e-6
            && (drag_pts[0].0.fy - 0.2).abs() < 1e-6
    );
    assert!(
        drag_pts[1].1
            && (drag_pts[1].0.fx - 0.5).abs() < 1e-6
            && (drag_pts[1].0.fy - 0.5).abs() < 1e-6
    );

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
fn cursor_and_state_calls(log: &std::path::Path) -> Vec<(String, Option<bool>)> {
    read_jsonl(log)
        .into_iter()
        .filter_map(|e| {
            let tool = e["tool"].as_str()?.to_owned();
            matches!(
                tool.as_str(),
                "set_agent_cursor_enabled" | "get_window_state"
            )
            .then(|| (tool, e["args"]["enabled"].as_bool()))
        })
        .collect()
}

#[cfg(unix)]
#[tokio::test]
async fn screenshot_privacy_refusal_and_error_keep_driver_cursor_hidden_and_invalidate_cache() {
    let rig = DriverRig::bound_with(|dir| {
        let mode_file = dir.join("shot-mode");
        std::fs::write(&mode_file, "private").unwrap();
        format!(
            r#"
        if name == "get_window_state":
            mode = open({mode_file:?}).read().strip()
            if mode == "error":
                reply_err(req_id, {{"code": "capture_failed", "message": "capture failed"}}, "capture failed")
            else:
                title = "Secret - Private Browsing" if mode == "private" else "Notes"
                reply_win(req_id, title=title, bounds={{"x": 0, "y": 0, "w": 400, "h": 300}}, shot=bool(args.get("include_screenshot")))
            handled = True
"#,
            mode_file = mode_file.display().to_string(),
        )
    })
    .await;
    let mode_file = rig.dir.path().join("shot-mode");
    assert!(rig.engine.inner.lock().await.cursor_synced.is_some());

    // 1. Privacy refusal keeps driver cursor hidden, invalidates cursor_synced, does not mark capture_cancel_dirty.
    let before = cursor_and_state_calls(&rig.log).len();
    assert_eq!(
        rig.engine
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
            .unwrap_err()
            .code(),
        "secure_input_active"
    );
    assert_eq!(
        &cursor_and_state_calls(&rig.log)[before..],
        &[
            ("set_agent_cursor_enabled".to_owned(), Some(false)),
            ("get_window_state".to_owned(), None)
        ]
    );
    assert!(rig.engine.inner.lock().await.cursor_synced.is_none());
    assert!(
        !rig.engine
            .capture_cancel_dirty
            .load(std::sync::atomic::Ordering::SeqCst)
    );

    // 2. Allowed screenshot re-syncs, hides, captures, then restores.
    std::fs::write(&mode_file, "ok").unwrap();
    let before = cursor_and_state_calls(&rig.log).len();
    rig.engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("normal screenshot");
    assert_eq!(
        &cursor_and_state_calls(&rig.log)[before..],
        &[
            ("set_agent_cursor_enabled".to_owned(), Some(true)),
            ("set_agent_cursor_enabled".to_owned(), Some(false)),
            ("get_window_state".to_owned(), None),
            ("set_agent_cursor_enabled".to_owned(), Some(true)),
        ]
    );
    assert!(rig.engine.inner.lock().await.cursor_synced.is_some());

    // 3. Capture error keeps driver cursor hidden and invalidates cursor_synced.
    std::fs::write(&mode_file, "error").unwrap();
    let before = cursor_and_state_calls(&rig.log).len();
    rig.engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect_err("capture failure");
    assert_eq!(
        &cursor_and_state_calls(&rig.log)[before..],
        &[
            ("set_agent_cursor_enabled".to_owned(), Some(false)),
            ("get_window_state".to_owned(), None)
        ]
    );
    assert!(rig.engine.inner.lock().await.cursor_synced.is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn screenshot_safety_blocker_during_capture_keeps_driver_cursor_hidden() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let dir = tempfile::Builder::new()
        .prefix("cua-blocker-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let gate_path = dir.path().join("gate.sock");
    let gate = tokio::net::UnixListener::bind(&gate_path).unwrap();
    let extra = format!(
        r#"
        if name == "get_window_state":
            sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            sock.connect({gate_path:?}); sock.sendall(b"in\n"); sock.recv(16); sock.close()
            reply_win(req_id, bounds={{"x": 0, "y": 0, "w": 400, "h": 300}}, shot=bool(args.get("include_screenshot"))); handled = True
"#,
        gate_path = gate_path.display().to_string(),
    );
    let engine = Arc::new(CuaAppEngine::new(
        Some(make_driver_launch(dir.path(), &log, &extra)),
        None,
        desk_with(Some(AppAnswer::AlwaysAllow)),
    ));
    bind_textedit(&engine, &log).await;

    let before = cursor_and_state_calls(&log).len();
    let engine_shot = engine.clone();
    let shot_task = tokio::spawn(async move {
        engine_shot
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
    });

    let (mut stream, _) = gate.accept().await.unwrap();
    let mut entered = [0u8; 3];
    stream.read_exact(&mut entered).await.expect("driver in");
    assert_eq!(&entered, b"in\n");
    engine.pause().emergency_stop(100, "user pressed Esc");
    stream.write_all(b"go\n").await.unwrap();
    drop(stream);

    let refused = shot_task
        .await
        .unwrap()
        .expect_err("frame across emergency stop dropped");
    assert_eq!(refused.code(), "computer_use_emergency_stopped");
    assert_eq!(
        &cursor_and_state_calls(&log)[before..],
        &[
            ("set_agent_cursor_enabled".to_owned(), Some(false)),
            ("get_window_state".to_owned(), None)
        ]
    );
    assert!(engine.inner.lock().await.cursor_synced.is_none());
}
