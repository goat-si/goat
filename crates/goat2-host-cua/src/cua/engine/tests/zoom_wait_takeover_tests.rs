#[cfg(unix)]
#[tokio::test]
async fn opt_in_params_cached_zoom_and_stale_generation_coordinate_guard() {
    let dir = tempfile::Builder::new()
        .prefix("cua-optin-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "get_window_state":
            if args.get("include_screenshot"):
                reply_win(req_id, bounds={"x":0,"y":0,"w":400,"h":300}, snap="snap-z1", shot=True)
            else:
                reply_win(req_id, snap="snap-z1", md='- [0] AXWindow "Doc"\n  - [1] AXTextField "Note"',
                    elems=[
                        {"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{"x":0,"y":0,"w":400,"h":300}},
                        {"element_index":1,"element_token":"t1","parent_index":0,"role":"AXTextField","label":"Note","frame":{"x":10,"y":10,"w":100,"h":30}}
                    ])
            handled = True
        elif name == "zoom":
            if args.get("x2") == 99:
                reply_err(req_id, {"effect":"refused","code":"screenshot_required","recovery_action":"use_different_tool"}, "cache miss")
            else:
                reply_ok(req_id, {"crop_origin":{"x":10,"y":20},"scale_x":2.0,"scale_y":2.0,"source_snapshot_id":"snap-z1"}, [{"type":"image","mimeType":"image/png","data":PNG_1X1}])
            handled = True
        elif name in ("type_text", "press_key"):
            reply_ok(req_id, {"status":"ok","dispatched":True,"effect":"confirmed","focused":True}); handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra)
        .replace(
            r#""since": {"type": "string"},"#,
            r#""since": {"type": "string"}, "diff_from_snapshot_id": {"type": "string"},"#,
        );
    let launch = DriverLaunch {
        executable: write_fake_mcp_executable(dir.path(), "optin-driver", &script),
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let engine = CuaAppEngine::new(Some(launch), None, desk_with(Some(AppAnswer::AlwaysAllow)));
    bind_textedit(&engine, &log).await;

    let zoom_args = json!({"cached_zoom": true, "x1": 10, "y1": 20, "x2": 50, "y2": 60});
    let no_frame = engine
        .call(bound_ctx(), AppMethod::Screenshot, zoom_args.clone())
        .await
        .unwrap_err();
    assert_eq!(no_frame.code(), "screenshot_required");
    assert!(no_frame.nothing_sent());

    assert_eq!(
        engine
            .call(
                bound_ctx(),
                AppMethod::GetWindowState,
                json!({"settle_before_read_ms": 999})
            )
            .await
            .unwrap_err()
            .code(),
        "invalid_argument"
    );
    engine
        .call(
            bound_ctx(),
            AppMethod::GetWindowState,
            json!({"compact_tree": true, "settle_before_read_ms": 50}),
        )
        .await
        .expect("first observe");
    engine
        .call(
            bound_ctx(),
            AppMethod::GetWindowState,
            json!({"diff_from_snapshot_id": "snap-z1", "compact_tree": true}),
        )
        .await
        .expect("diff observe");

    engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("screenshot");
    let zoom_hit = engine
        .call(bound_ctx(), AppMethod::Screenshot, zoom_args.clone())
        .await
        .expect("cached_zoom hit");
    assert_eq!(
        (
            &zoom_hit.value["source_snapshot_id"],
            &zoom_hit.value["scale_x"]
        ),
        (&json!("snap-z1"), &json!(2.0))
    );
    assert!(zoom_hit.image.is_some());

    let zoom_miss = engine
        .call(
            bound_ctx(),
            AppMethod::Screenshot,
            json!({"cached_zoom": true, "x1": 10, "y1": 20, "x2": 99, "y2": 60}),
        )
        .await
        .unwrap_err();
    assert_eq!(zoom_miss.code(), "screenshot_required");
    assert!(zoom_miss.nothing_sent());

    assert_eq!(
        engine
            .call(
                bound_ctx(),
                AppMethod::TypeText,
                json!({"text": "hi", "type_budget_ms": 0})
            )
            .await
            .unwrap_err()
            .code(),
        "invalid_argument"
    );
    engine
        .call(
            bound_ctx(),
            AppMethod::TypeText,
            json!({"text": "hi", "type_budget_ms": 250, "guard_affirmative_submit": true}),
        )
        .await
        .expect("type_text");
    engine
        .call(
            bound_ctx(),
            AppMethod::PressKey,
            json!({"key": "return", "guard_affirmative_submit": true}),
        )
        .await
        .expect("press_key");

    engine.inner.lock().await.timeout_suspect = true;
    let stale_click = engine
        .call(bound_ctx(), AppMethod::Click, json!({"x": 40, "y": 40}))
        .await
        .unwrap_err();
    assert_eq!(stale_click.code(), "stale_reference");
    assert!(stale_click.nothing_sent());
    assert_eq!(
        engine
            .call(bound_ctx(), AppMethod::Screenshot, zoom_args)
            .await
            .unwrap_err()
            .code(),
        "screenshot_required"
    );

    let events = read_jsonl(&log);
    assert!(events.iter().any(|e| e["tool"] == "get_window_state"
        && e["args"]["diff_from_snapshot_id"] == "snap-z1"
        && e["args"]["compact_tree"] == true));
    assert!(events.iter().any(|e| e["tool"] == "type_text"
        && e["args"]["type_budget_ms"] == 250
        && e["args"]["guard_affirmative_submit"] == true));
    assert!(
        events
            .iter()
            .any(|e| e["tool"] == "press_key" && e["args"]["guard_affirmative_submit"] == true)
    );
    assert!(events.iter().all(|e| e["tool"] != "click"));
}

#[cfg(unix)]
#[tokio::test]
async fn wait_for_preserves_category_evidence_releases_inner_and_rebinds_after_a_driver_restart() {
    let extra = r#"
        if name == "get_window_state" and str(args.get("session")).endswith("-wait"):
            cf = LOG_PATH + ".verify_count"
            n = int(open(cf).read().strip()) if os.path.exists(cf) else 0
            open(cf, "w").write(str(n + 1))
            labels = ["Instant"] + ([] if os.path.exists(LOG_PATH + ".ready") else ["Later"])
            reply_ok(req_id, {"elements_complete":True,"observations":[],"elements":[{"role":"AXButton","label":l} for l in labels]}); handled = True
        elif name == "list_windows":
            listed = [] if os.path.exists(LOG_PATH + ".gone") else [{"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 400, "height": 300}}]
            reply_ok(req_id, {"windows": listed}); handled = True
"#;
    let rig = DriverRig::bound(extra).await;

    let instant = rig
        .engine
        .call(
            bound_ctx(),
            AppMethod::WaitFor,
            json!({"name": "Instant", "timeoutMs": 1000}),
        )
        .await
        .expect("instant");
    assert_eq!(
        (
            &instant.value["met"],
            &instant.value["category"],
            &instant.value["evidence"]
        ),
        (
            &json!(true),
            &json!("confirmed"),
            &json!(["verify_state:satisfied"])
        )
    );

    let verify_calls = || {
        std::fs::read_to_string(rig.log.with_extension("jsonl.verify_count"))
            .ok()
            .and_then(|n| n.trim().parse::<u64>().ok())
            .unwrap_or(0)
    };
    let list_windows_calls = || {
        read_jsonl(&rig.log)
            .iter()
            .filter(|e| e["tool"] == "list_windows")
            .count()
    };
    let start_wait = |name: &'static str| {
        let engine = rig.engine.clone();
        tokio::spawn(async move {
            engine
                .call(
                    bound_ctx(),
                    AppMethod::WaitFor,
                    json!({"gone": true, "name": name, "timeoutMs": 5000}),
                )
                .await
        })
    };
    let polled_past = |seen: u64| async move {
        for _ in 0..500 {
            if verify_calls() > seen {
                return;
            }
            // discipline-allow: test-fixed-sleep poll interval of a bounded readiness loop (5 s cap)
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("waitFor never polled");
    };

    let seen = verify_calls();
    let wait_task = start_wait("Later");
    polled_past(seen).await;
    let lists_before = list_windows_calls();
    {
        let mut inner = tokio::time::timeout(Duration::from_secs(2), rig.engine.inner.lock())
            .await
            .expect("inner lock free");
        inner.generation += 1;
    }
    polled_past(verify_calls()).await;
    std::fs::write(rig.log.with_extension("jsonl.ready"), "1").unwrap();
    let met = wait_task
        .await
        .expect("join")
        .expect("rebinds after restart");
    assert_eq!(
        (&met.value["met"], &met.value["category"]),
        (&json!(true), &json!("confirmed"))
    );
    assert!(list_windows_calls() > lists_before);

    std::fs::remove_file(rig.log.with_extension("jsonl.ready")).unwrap();
    let seen = verify_calls();
    let wait_task = start_wait("Later");
    polled_past(seen).await;
    std::fs::write(rig.log.with_extension("jsonl.gone"), "1").unwrap();
    rig.engine.inner.lock().await.generation += 1;
    let err = wait_task.await.expect("join").expect_err("window lost");
    assert_eq!(err.code(), "unavailable");
    assert!(err.nothing_sent());
}

#[cfg(unix)]
async fn check_owner_privacy_refusal(code: &str, advertised: Option<bool>) {
    check_owner_refusal(code, advertised, "lock", "screen_locked", "paused").await;
}

#[cfg(unix)]
async fn check_owner_refusal(
    code: &str,
    advertised: Option<bool>,
    terminal: &str,
    terminal_code: &str,
    expected_code: &str,
) {
    use goat2_contracts::{LiveViewInputEvent, LiveViewInputText};
    use goat2_host_screen::screen::live_control::ControlAlive;
    use std::sync::atomic::{AtomicBool, Ordering};

    let dir = tempfile::Builder::new()
        .prefix("cua-owner-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("driver.jsonl");
    let extra = r#"
        if name == "type_text" and args.get("text") == "rpc":
            send({"jsonrpc":"2.0", "id":req_id, "error":{"code":-32000, "message":"raw detail", "data":{"code":"TERMINAL"}}}); handled = True
        if name == "type_text" and args.get("text") in ("refuse", "effect", "status", "confirmed", "lock", "permission", "mixed"):
            replies = {
                "refuse": {"isError": True, "structuredContent": {"code": "REFUSAL", "message": "raw detail"}},
                "effect": {"structuredContent": {"effect": "refused", "code": "REFUSAL"}},
                "status": {"isError": False, "structuredContent": {"status": "refused", "refusal": {"code": "REFUSAL"}}},
                "confirmed": {"structuredContent": {"effect": "confirmed", "status": "refused"}},
                "permission": {"structuredContent": {"effect": "refused", "code": "TERMINAL"}},
                "mixed": {"structuredContent": {"effect": "refused", "code": "TERMINAL", "refusal": {"code": "REFUSAL"}}},
                "lock": {"structuredContent": {"effect": "refused", "code": "TERMINAL", "refusal": {"code": "REFUSAL"}}},
            }
            send({"jsonrpc": "2.0", "id": req_id, "result": {"content": [], **replies[args["text"]]}}); handled = True
"#.replace("REFUSAL", code).replace("TERMINAL", terminal_code);
    let mut script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    if let Some(supported) = advertised {
        let mut props = json!({"text":{"type":"string"}});
        if supported {
            props["owner_input"] = json!({"type":"boolean"});
        }
        let schema = json!({"name":"type_text","description":"Text","inputSchema":{"type":"object","properties":props}});
        script = script.replace(r#""tools": ["#, &format!(r#""tools": [{schema}, "#));
    }
    let launch = DriverLaunch {
        executable: write_fake_mcp_executable(dir.path(), "owner-refusal", &script),
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let engine = Arc::new(CuaAppEngine::new(
        Some(launch),
        None,
        desk_with(Some(AppAnswer::AlwaysAllow)),
    ));
    if terminal == "rpc" {
        engine.set_transport_override(Some(DriverTransport::McpStdio));
    }
    let hub = engine.build_live_frames_hub();
    let tid = startup_ctx().thread;
    bind_textedit(&engine, &log).await;

    if advertised == Some(true) {
        let err = engine
            .call(bound_ctx(), AppMethod::TypeText, json!({"text":"refuse"}))
            .await
            .expect_err("agent blocked");
        assert_eq!(err.code(), "private");
        assert!(err.nothing_sent());
    }
    let revoked = Arc::new(AtomicBool::new(false));
    let notice = revoked.clone();
    hub.take_control(
        77,
        ControlAlive::from(Arc::new(AtomicBool::new(true))),
        &tid,
        Arc::new(move |_| notice.store(true, Ordering::SeqCst)),
    )
    .await
    .expect("owner takes control");

    if code == "secure_input_active" {
        engine.set_helper_secure_input_active(true);
    } else if code == "private_mode" {
        engine.update_live_target_title(&tid, 42, 7, "Safari - Private Browsing");
    }

    let text = |value| LiveViewInputEvent::Text {
        text: LiveViewInputText::new(value).unwrap(),
    };
    for shape in ["refuse", "effect", "status"] {
        let err = hub
            .send_input(77, &tid, text(shape))
            .await
            .expect_err(shape);
        if advertised == Some(true) {
            let last = read_jsonl(&log)
                .into_iter()
                .rfind(|e| e["tool"] == "type_text")
                .unwrap();
            assert_eq!(last["args"]["owner_input"], true);
        }
        assert_eq!(err.code, "private", "{shape}");
        assert!(!err.message.contains("raw detail"));
        assert!(
            engine.live_control_state.holds_lease(77, &tid, 42, 7)
                && !revoked.load(Ordering::SeqCst)
        );
    }
    let blocked = engine
        .call(bound_ctx(), AppMethod::TypeText, json!({"text": "agent"}))
        .await
        .unwrap_err();
    assert_eq!(blocked.code(), "user_in_control");
    assert!(blocked.nothing_sent());

    engine.set_helper_secure_input_active(false);
    engine.update_live_target_title(&tid, 42, 7, "Draft");
    hub.send_input(77, &tid, text("confirmed"))
        .await
        .expect("explicit effect wins");

    engine
        .self_ui_leases()
        .turn_on(FakeWindows::isolated("offer-1"));
    accept_lease(&engine);
    let err = hub.send_input(77, &tid, text(terminal)).await.unwrap_err();
    assert_eq!(err.code, expected_code, "{terminal}: {terminal_code}");
    assert!(
        !err.message.contains("raw detail")
            && revoked.load(Ordering::SeqCst)
            && !engine.live_control_state.has_thread_lease(&tid)
    );

    let args = json!({});
    let click = crate::cua::self_ui_lease::SelfUiCall {
        thread: &tid,
        window_id: 7,
        method: AppMethod::Click,
        args: &args,
    };
    assert_eq!(
        engine
            .self_ui_leases()
            .judge(&click, self_ui_now())
            .unwrap()
            .is_err(),
        matches!(expected_code, "paused" | "stopped")
    );

    let calls: Vec<Value> = read_jsonl(&log)
        .into_iter()
        .filter(|e| e["tool"] == "type_text")
        .collect();
    let agent_calls = usize::from(advertised == Some(true));
    assert_eq!(calls.len(), 5 + agent_calls);
    for (i, call) in calls.iter().enumerate() {
        let expected = (i >= agent_calls && advertised == Some(true)).then_some(json!(true));
        assert_eq!(
            call["args"].get("owner_input"),
            expected.as_ref(),
            "call {i}"
        );
        assert_eq!(
            call["args"].get("_input_origin"),
            expected.map(|_| json!("human")).as_ref(),
            "call {i}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn owner_terminal_rpc_error_revokes_lease() {
    check_owner_refusal(
        "password_field_protected",
        None,
        "rpc",
        "screen_locked",
        "paused",
    )
    .await;
}

#[cfg(unix)]
#[tokio::test]
async fn owner_terminal_permission_revokes_lease() {
    for (shape, denial) in [
        ("permission", "permission_denied"),
        ("mixed", "accessibility_permission_denied"),
    ] {
        check_owner_refusal(
            "password_field_protected",
            None,
            shape,
            denial,
            "not_allowed",
        )
        .await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn owner_os_denial_rpc_revokes_lease() {
    for denial in ["accessibility_denied", "automation_denied"] {
        check_owner_refusal(
            "password_field_protected",
            None,
            "rpc",
            denial,
            "not_allowed",
        )
        .await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn owner_os_denial_outranks_nested_privacy_and_revokes_lease() {
    for denial in [
        "automation_denied",
        "accessibility_denied",
        "automation_not_allowed",
        "automation_pending",
        "screen_recording_denied",
        "input_monitoring_denied",
        "computer_use_permission_missing",
    ] {
        check_owner_refusal(
            "password_field_protected",
            None,
            "mixed",
            denial,
            "not_allowed",
        )
        .await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn owner_privacy_secure_input_refusal_keeps_lease() {
    check_owner_privacy_refusal("secure_input_active", None).await;
}

#[cfg(unix)]
#[tokio::test]
async fn owner_privacy_private_mode_refusal_keeps_lease() {
    check_owner_privacy_refusal("private_mode", None).await;
}

#[cfg(unix)]
#[tokio::test]
async fn desktop_live_control_during_secure_input_blocks_agents_and_yields_to_local_human() {
    use goat2_contracts::{
        LiveViewControlState, LiveViewController, LiveViewInputEvent, LiveViewInputText,
        LiveViewKeyAction, LiveViewMouseAction, LiveViewMouseButton, PreviewFrameSurface,
    };
    use goat2_host_screen::screen::live_control::{ControlAlive, ControlRevokedCallback};
    use std::sync::atomic::{AtomicBool, Ordering};

    let extra = r#"
        if name == "get_window_state":
            reply_win(req_id, title="Draft", bounds={"x": 10, "y": 20, "w": 600, "h": 400}, snap="snap-live",
                md='- [0] AXWindow "Draft"\n  - [1] AXTextArea "Editor"',
                elems=[
                    {"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Draft", "frame": {"x": 10, "y": 20, "w": 600, "h": 400}},
                    {"element_index": 1, "element_token": "t1", "role": "AXTextArea", "label": "Editor", "editable": True, "frame": {"x": 20, "y": 30, "w": 300, "h": 200}},
                    {"element_index": 2, "element_token": "t2", "role": "AXSecureTextField", "editable": True, "frame": {"x": 350, "y": 30, "w": 100, "h": 30}}
                ], extra_sc={"screenshot_width": 600, "screenshot_height": 400}); handled = True
"#;
    let rig = DriverRig::bound(extra).await;
    let hub = rig.engine.build_live_frames_hub();
    let tid = startup_ctx().thread;

    let obs_ctx = startup_ctx_from(ctx(
        Some(AppBinding {
            pid: 42,
            window_id: 7,
        }),
        Some(
            json!({"id": "win-a", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1}),
        ),
    ));
    rig.engine
        .call(obs_ctx.clone(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");

    let revoked = Arc::new(std::sync::Mutex::new(Vec::<LiveViewControlState>::new()));
    let revoked_sink = revoked.clone();
    let on_revoked: ControlRevokedCallback =
        Arc::new(move |st| revoked_sink.lock().unwrap().push(st));
    let taken = hub
        .take_control(
            77,
            ControlAlive::from(Arc::new(AtomicBool::new(true))),
            &tid,
            on_revoked,
        )
        .await
        .expect("take_control");
    assert_eq!(
        (
            taken.surface,
            taken.controller,
            taken.viewport_width,
            taken.viewport_height
        ),
        (
            PreviewFrameSurface::Desktop,
            LiveViewController::You,
            Some(600),
            Some(400)
        )
    );

    assert_eq!(
        rig.engine
            .call(obs_ctx.clone(), AppMethod::Click, json!({"x": 50, "y": 50}))
            .await
            .unwrap_err()
            .code(),
        "user_in_control"
    );

    for ev in [
        LiveViewInputEvent::Mouse {
            action: LiveViewMouseAction::Down,
            x: 80,
            y: 90,
            button: LiveViewMouseButton::Left,
            buttons: 1,
            click_count: 1,
            modifiers: 0,
        },
        LiveViewInputEvent::Mouse {
            action: LiveViewMouseAction::Up,
            x: 80,
            y: 90,
            button: LiveViewMouseButton::Left,
            buttons: 0,
            click_count: 1,
            modifiers: 0,
        },
        LiveViewInputEvent::Text {
            text: LiveViewInputText::new("typed from phone").unwrap(),
        },
        LiveViewInputEvent::Key {
            action: LiveViewKeyAction::Down,
            key: "Enter".into(),
            code: "Enter".into(),
            key_code: Some(13),
            text: None,
            modifiers: 0,
        },
    ] {
        hub.send_input(77, &tid, ev).await.expect("live input");
    }
    {
        let inner = rig.engine.inner.lock().await;
        let bound = &inner.bound[&(tid.clone(), "win-a".to_owned())];
        let key = Map::from_iter([("key".to_owned(), json!("a"))]);
        assert!(inner.foreign.check(&tid, bound, "press_key", &key).is_err());
    }
    assert!(!rig.engine.pause().is_paused());

    let lines = read_jsonl(&rig.log);
    assert!(lines.iter().any(|e| e["tool"] == "click"
        && e["args"]["target"]["window_id"] == 7
        && e["args"]["coordinate_space"] == "window_points"));
    assert!(
        lines
            .iter()
            .any(|e| e["tool"] == "type_text" && e["args"]["text"] == "typed from phone")
    );
    assert!(
        lines
            .iter()
            .any(|e| e["tool"] == "press_key" && e["args"]["key"] == "return")
    );

    assert_eq!(
        hub.send_input(77, &tid, LiveViewInputEvent::Probe { x: 40, y: 40 })
            .await
            .expect("probe editable")
            .editable,
        Some(true)
    );
    assert_eq!(
        hub.send_input(77, &tid, LiveViewInputEvent::Probe { x: 360, y: 25 })
            .await
            .expect("probe secure")
            .editable,
        Some(true)
    );

    let mut other_ctx = ctx(
        Some(AppBinding {
            pid: 42,
            window_id: 7,
        }),
        None,
    );
    other_ctx.thread = ThreadId::new("other-thread");
    for (method, args) in [
        (AppMethod::Click, json!({"x": 10, "y": 10})),
        (
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.apple.TextEdit"}),
        ),
        (
            AppMethod::LaunchApp,
            json!({"bundleId": "com.apple.TextEdit"}),
        ),
    ] {
        assert_eq!(
            rig.engine
                .call(other_ctx.clone(), method, args)
                .await
                .unwrap_err()
                .code(),
            "user_in_control"
        );
    }

    // Local human input revokes phone takeover without pausing ScreenPause.
    let now = now_ms() + 1_000;
    assert!(record_monitored_human_input(
        &rig.engine.pause,
        &rig.engine.window_yield,
        &rig.engine.cursor_phases,
        &rig.engine.active_cursor_targets,
        &rig.engine.active_until,
        &rig.engine.live_control_state,
        MonitoredHumanEvent {
            now,
            at: now,
            kinds: &[super::super::input_log::InputKind::Pointer]
        },
    ));
    assert!(!rig.engine.pause().is_paused() && !rig.engine.live_control_state.has_any_lease());
    assert_eq!(revoked.lock().unwrap().len(), 1);
    assert_eq!(
        revoked.lock().unwrap()[0].controller,
        LiveViewController::None
    );

    // Owner can resume and type during secure input/private browsing while agent stays blocked.
    rig.engine.pause().resume(now + 10);
    rig.engine
        .secure_input_override
        .store(true, Ordering::SeqCst);
    assert_eq!(
        rig.engine
            .call(obs_ctx, AppMethod::GetWindowState, json!({}))
            .await
            .unwrap_err()
            .code(),
        "secure_input_active"
    );
    hub.take_control(
        77,
        ControlAlive::from(Arc::new(AtomicBool::new(true))),
        &tid,
        Arc::new(|_| {}),
    )
    .await
    .expect("re-take");
    rig.engine
        .update_live_target_title(&tid, 42, 7, "Safari - Private Browsing");
    hub.send_input(
        77,
        &tid,
        LiveViewInputEvent::Text {
            text: LiveViewInputText::new("owner test input").unwrap(),
        },
    )
    .await
    .expect("owner input");
    assert!(rig.engine.live_control_state.has_thread_lease(&tid));
    rig.engine
        .secure_input_override
        .store(false, Ordering::SeqCst);

    rig.engine
        .on_turn_ended(tid.as_str(), 1, TurnEndReason::Stop)
        .await;
    assert!(!rig.engine.live_control_state.has_thread_lease(&tid));
    assert_eq!(
        hub.take_control(
            77,
            ControlAlive::from(Arc::new(AtomicBool::new(true))),
            &tid,
            Arc::new(|_| {})
        )
        .await
        .unwrap_err()
        .code,
        "stopped"
    );
}

#[test]
fn app_error_preserves_specific_static_guard_guidance_and_missing_codes() {
    for (code, expected_substr) in [
        ("user_in_control", "live view"),
        ("deadline", "ran out of time"),
        ("unavailable", "temporarily unavailable"),
        ("not_run", "did not run"),
        ("downstream_failure", "driver reported a failure"),
        ("driver_refused", "alternative method"),
        ("elevated_window_restricted", "UIPI"),
        ("portal_consent_required", "portal"),
    ] {
        let err = app_error(&fail(code, "raw"));
        assert_eq!(err.code(), code);
        assert!(
            err.message().contains(expected_substr)
                || err.next_step().unwrap_or("").contains(expected_substr),
            "{code}"
        );
    }

    let mut chat_pt = fail("invalid_argument", "Use element numbers in KakaoTalk");
    chat_pt.detail = Some("chat_point_refused".into());
    chat_pt.public_message = Some(
        "Use observed element numbers in chat apps; pointer coordinates cannot be checked for a send button.",
    );
    let mapped = app_error(&chat_pt);
    assert!(
        mapped.message().contains("chat apps") && mapped.next_step().unwrap().contains("observe()")
    );
    assert_eq!(
        mapped.detail().map(|d| d.as_str()),
        Some("chat_point_refused")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn owner_privacy_password_refusal_preserves_legacy_lease() {
    check_owner_privacy_refusal("password_field_protected", Some(false)).await;
}

#[cfg(unix)]
#[tokio::test]
async fn owner_privacy_schema_opt_in_excludes_agent_dispatch() {
    check_owner_privacy_refusal("password_field_protected", Some(true)).await;
}
