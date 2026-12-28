#[cfg(unix)]
#[tokio::test]
async fn opt_in_params_cached_zoom_and_stale_generation_coordinate_guard() {
    let dir = tempfile::Builder::new()
        .prefix("cua-optin-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let tiny_png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=";
    let extra = format!(
        r#"
        if name == "get_window_state":
            if args.get("include_screenshot"):
                send({{"jsonrpc":"2.0","id":req_id,"result":{{
                    "content":[{{"type":"text","text":"window"}},{{"type":"image","mimeType":"image/png","data":{tiny_png_b64:?}}}],
                    "structuredContent":{{
                        "pid":42,"window_id":7,"window_title":"Doc","snapshot_id":"snap-z1",
                        "window_bounds":{{"x":0,"y":0,"w":400,"h":300}},
                        "screenshot_width":1,"screenshot_height":1
                    }},
                    "isError":False
                }}}})
            else:
                send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{
                    "pid":42,"window_id":7,"window_title":"Doc",
                    "window_bounds":{{"x":0,"y":0,"width":400,"height":300}},
                    "tree_markdown":"- [0] AXWindow \"Doc\"\n  - [1] AXTextField \"Note\"",
                    "elements_complete":True,"snapshot_id":"snap-z1",
                    "elements":[
                        {{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{{"x":0,"y":0,"w":400,"h":300}}}},
                        {{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXTextField","label":"Note","frame":{{"x":10,"y":10,"w":100,"h":30}}}}
                    ]
                }})}})
            handled = True
        elif name == "zoom":
            if args.get("x2") == 99:
                send({{"jsonrpc":"2.0","id":req_id,"result":err_result({{"effect":"refused","code":"screenshot_required","recovery_action":"use_different_tool"}},"cache miss")}})
            else:
                send({{"jsonrpc":"2.0","id":req_id,"result":{{
                    "content":[{{"type":"image","mimeType":"image/png","data":{tiny_png_b64:?}}}],
                    "structuredContent":{{
                        "crop_origin":{{"x":10,"y":20}},
                        "scale_x":2.0,"scale_y":2.0,
                        "source_snapshot_id":"snap-z1"
                    }},
                    "isError":False
                }}}})
            handled = True
        elif name in ("type_text", "press_key"):
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"status":"ok","dispatched":True,"effect":"confirmed","focused":True}})}})
            handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra)
        .replace(
            r#""since": {"type": "string"},"#,
            r#""since": {"type": "string"}, "diff_from_snapshot_id": {"type": "string"},"#,
        );
    let exe = write_fake_mcp_executable(dir.path(), "optin-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind");

    // Cached zoom before any screenshot fails closed with screenshot_required.
    let no_frame = engine
        .call(
            bound_ctx(),
            AppMethod::Screenshot,
            json!({"cached_zoom": true, "x1": 10, "y1": 20, "x2": 50, "y2": 60}),
        )
        .await
        .unwrap_err();
    assert_eq!(no_frame.code(), "screenshot_required");
    assert!(no_frame.nothing_sent());

    // Opt-in observe params forwarded cleanly; invalid values rejected NotSent.
    let bad_settle = engine
        .call(
            bound_ctx(),
            AppMethod::GetWindowState,
            json!({"settle_before_read_ms": 999}),
        )
        .await
        .unwrap_err();
    assert_eq!(bad_settle.code(), "invalid_argument");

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

    // Fresh screenshot enables cached_zoom hit; driver cache eviction fails closed screenshot_required.
    engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("screenshot");
    let zoom_hit = engine
        .call(
            bound_ctx(),
            AppMethod::Screenshot,
            json!({"cached_zoom": true, "x1": 10, "y1": 20, "x2": 50, "y2": 60}),
        )
        .await
        .expect("cached_zoom hit");
    assert_eq!(zoom_hit.value["source_snapshot_id"], "snap-z1");
    assert_eq!(zoom_hit.value["scale_x"], 2.0);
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

    // type_budget_ms & guard_affirmative_submit validation and forwarding.
    let bad_budget = engine
        .call(
            bound_ctx(),
            AppMethod::TypeText,
            json!({"text": "hi", "type_budget_ms": 0}),
        )
        .await
        .unwrap_err();
    assert_eq!(bad_budget.code(), "invalid_argument");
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

    // Force driver generation bump via timeout_suspect; stale coordinate click must fail closed.
    engine.inner.lock().await.timeout_suspect = true;
    let stale_click = engine
        .call(bound_ctx(), AppMethod::Click, json!({"x": 40, "y": 40}))
        .await
        .unwrap_err();
    assert_eq!(stale_click.code(), "stale_reference");
    assert!(stale_click.nothing_sent());

    // Cached zoom after generation change must also fail closed screenshot_required.
    let stale_zoom = engine
        .call(
            bound_ctx(),
            AppMethod::Screenshot,
            json!({"cached_zoom": true, "x1": 10, "y1": 20, "x2": 50, "y2": 60}),
        )
        .await
        .unwrap_err();
    assert_eq!(stale_zoom.code(), "screenshot_required");

    let events: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(events.iter().any(|e| {
        e["tool"] == "get_window_state"
            && e["args"]["diff_from_snapshot_id"] == "snap-z1"
            && e["args"]["compact_tree"] == true
    }));
    assert!(events.iter().any(|e| {
        e["tool"] == "type_text"
            && e["args"]["type_budget_ms"] == 250
            && e["args"]["guard_affirmative_submit"] == true
    }));
    assert!(
        events
            .iter()
            .any(|e| { e["tool"] == "press_key" && e["args"]["guard_affirmative_submit"] == true })
    );
    assert!(
        !events.iter().any(|e| e["tool"] == "click"),
        "stale coordinate click must never reach the recycled driver"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn wait_for_preserves_category_evidence_releases_inner_and_rebinds_after_a_driver_restart() {
    let dir = tempfile::Builder::new()
        .prefix("cua-waitfor-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "get_window_state" and str(args.get("session")).endswith("-wait"):
            count_file = LOG_PATH + ".verify_count"
            n = int(open(count_file).read().strip()) if os.path.exists(count_file) else 0
            with open(count_file, "w") as cf:
                cf.write(str(n + 1))
            labels = ["Instant"] + ([] if os.path.exists(LOG_PATH + ".ready") else ["Later"])
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"elements_complete":True,"observations":[],"elements":[{"role":"AXButton","label":l} for l in labels]})})
            handled = True
        elif name == "list_windows":
            listed = [] if os.path.exists(LOG_PATH + ".gone") else [{"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 400, "height": 300}}]
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"windows": listed})})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "waitfor-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));

    wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind");

    // 1. Preserves WaitOutcome.category and WaitOutcome.evidence.
    let instant = engine
        .call(
            bound_ctx(),
            AppMethod::WaitFor,
            json!({"name": "Instant", "timeoutMs": 1000}),
        )
        .await
        .expect("instant wait");
    assert_eq!(instant.value["met"], true);
    assert_eq!(instant.value["category"], "confirmed");
    assert_eq!(instant.value["evidence"], json!(["verify_state:satisfied"]));

    let verify_calls = || {
        std::fs::read_to_string(log.with_extension("jsonl.verify_count"))
            .ok()
            .and_then(|n| n.trim().parse::<u64>().ok())
            .unwrap_or(0)
    };
    let list_windows_calls = || {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .lines()
            .filter(|line| line.contains("list_windows"))
            .count()
    };
    let start_wait = |name: &'static str| {
        let engine = engine.clone();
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
    // Waits (bounded) until the wait has polled at least once more, proving it started.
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

    // 2. A gone wait polls; it releases `inner` between poll ticks; after a driver restart (generation bump) it rebinds
    // through list_windows like v1 boundRequest and goes on while the window is still listed.
    let seen = verify_calls();
    let wait_task = start_wait("Later");
    polled_past(seen).await;
    let lists_before = list_windows_calls();
    {
        // The wait runs 5 s; getting the lock well inside that proves it is free between ticks.
        let mut inner = tokio::time::timeout(Duration::from_secs(2), engine.inner.lock())
            .await
            .expect("inner mutex must NOT be held across waitFor poll sleeps");
        inner.generation += 1;
    }
    polled_past(verify_calls()).await;
    std::fs::write(log.with_extension("jsonl.ready"), "1").unwrap();
    let met = wait_task
        .await
        .expect("join")
        .expect("waitFor goes on after rebinding to the restarted driver");
    assert_eq!(met.value["met"], true);
    assert_eq!(met.value["category"], "confirmed");
    assert!(
        list_windows_calls() > lists_before,
        "the rebind asks the new driver for the bound window"
    );

    // 3. When the restarted driver no longer lists the bound window, the wait fails unsent.
    std::fs::remove_file(log.with_extension("jsonl.ready")).unwrap();
    let seen = verify_calls();
    let wait_task = start_wait("Later");
    polled_past(seen).await;
    std::fs::write(log.with_extension("jsonl.gone"), "1").unwrap();
    engine.inner.lock().await.generation += 1;
    let err = wait_task
        .await
        .expect("join")
        .expect_err("waitFor must fail when the restarted driver lost the window");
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

    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("driver.jsonl");
    let extra = r#"
        if name == "type_text" and args.get("text") == "rpc":
            send({"jsonrpc":"2.0", "id":req_id, "error":{"code":-32000, "message":"raw detail", "data":{"code":"TERMINAL"}}})
            handled = True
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
            send({"jsonrpc": "2.0", "id": req_id, "result": {"content": [], **replies[args["text"]]}})
            handled = True
"#.replace("REFUSAL", code).replace("TERMINAL", terminal_code);
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let script = if let Some(supported) = advertised {
        let mut props = json!({"text":{"type":"string"}});
        if supported {
            props["owner_input"] = json!({"type":"boolean"});
        }
        let schema = json!({"name":"type_text","description":"Text", "inputSchema":{"type":"object","properties":props}});
        script.replace(r#""tools": ["#, &format!(r#""tools": [{schema}, "#))
    } else {
        script
    };
    let launch = DriverLaunch {
        executable: write_fake_mcp_executable(dir.path(), "owner-refusal", &script),
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));
    if terminal == "rpc" {
        // Exercise real JSON-RPC errors. The embedded daemon only carries a string.
        engine.set_transport_override(Some(DriverTransport::McpStdio));
    }
    let hub = engine.build_live_frames_hub();
    let tid = startup_ctx().thread;
    wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind admitted app");
    if advertised == Some(true) {
        let err = engine
            .call(bound_ctx(), AppMethod::TypeText, json!({"text":"refuse"}))
            .await
            .expect_err("agent must respect password refusal");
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
            let last_call: Value = std::fs::read_to_string(&log)
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap())
                .rfind(|entry| entry["tool"] == "type_text")
                .unwrap();
            assert_eq!(last_call["args"]["owner_input"], true);
        }
        assert_eq!(err.code, "private", "{shape}");
        assert!(!err.message.contains("raw detail"));
        assert!(
            engine.live_control_state.holds_lease(77, &tid, 42, 7),
            "{code}"
        );
        assert!(!revoked.load(Ordering::SeqCst));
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
        .expect("same lease, explicit effect wins over status");

    engine.self_ui_leases().turn_on(FakeWindows::isolated("offer-1"));
    accept_lease(&engine);
    let err = hub.send_input(77, &tid, text(terminal)).await.unwrap_err();
    assert_eq!(err.code, expected_code, "{terminal}: {terminal_code}");
    assert!(!err.message.contains("raw detail"));
    assert!(revoked.load(Ordering::SeqCst));
    assert!(!engine.live_control_state.has_thread_lease(&tid));
    // A person's stop or a locked screen that the driver reports ends the lease on GOAT's own window too.
    let args = json!({});
    let click = crate::cua::self_ui_lease::SelfUiCall {
        thread: &tid, window_id: 7, method: AppMethod::Click, args: &args,
    };
    let ended = engine.self_ui_leases().judge(&click, self_ui_now()).unwrap().is_err();
    assert_eq!(ended, matches!(expected_code, "paused" | "stopped"), "{terminal_code}");
    let calls: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|entry| entry["tool"] == "type_text")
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

    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("driver.jsonl");
    let extra = r#"
        if name == "get_window_state":
            send({"jsonrpc": "2.0", "id": req_id, "result": {
                "content": [{"type": "text", "text": "ok"}],
                "structuredContent": {
                    "pid": 42,
                    "window_id": 7,
                    "window_title": "Draft",
                    "window_bounds": {"x": 10, "y": 20, "w": 600, "h": 400},
                    "screenshot_width": 600,
                    "screenshot_height": 400,
                    "tree_markdown": "- [0] AXWindow \"Draft\"\n  - [1] AXTextArea \"Editor\"",
                    "elements_complete": True,
                    "snapshot_id": "snap-live",
                    "elements": [
                        {"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Draft", "frame": {"x": 10, "y": 20, "w": 600, "h": 400}},
                        {"element_index": 1, "element_token": "t1", "role": "AXTextArea", "label": "Editor", "editable": True, "frame": {"x": 20, "y": 30, "w": 300, "h": 200}},
                        {"element_index": 2, "element_token": "t2", "role": "AXSecureTextField", "editable": True, "frame": {"x": 350, "y": 30, "w": 100, "h": 30}}
                    ]
                },
                "isError": False
            }})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "desktop-live-control", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));
    let hub = engine.build_live_frames_hub();
    let tid = startup_ctx().thread;

    wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind admitted app");

    // Observe once to populate BoundWindow.window_bounds & elements.
    let obs_ctx = startup_ctx_from(ctx(
        Some(AppBinding {
            pid: 42,
            window_id: 7,
        }),
        Some(
            json!({"id": "win-a", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1}),
        ),
    ));
    engine
        .call(obs_ctx.clone(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe populates window bounds");

    let revoked = Arc::new(std::sync::Mutex::new(Vec::<LiveViewControlState>::new()));
    let revoked_sink = revoked.clone();
    let on_revoked: ControlRevokedCallback = Arc::new(move |st| {
        revoked_sink.lock().unwrap().push(st);
    });
    let taken = hub
        .take_control(
            77,
            ControlAlive::from(Arc::new(AtomicBool::new(true))),
            &tid,
            on_revoked,
        )
        .await
        .expect("take desktop live control");
    assert_eq!(taken.surface, PreviewFrameSurface::Desktop);
    assert_eq!(taken.controller, LiveViewController::You);
    assert_eq!(taken.viewport_width, Some(600));
    assert_eq!(taken.viewport_height, Some(400));

    // Rule 3: agent calls are immediately blocked `user_in_control`.
    let blocked = engine
        .call(obs_ctx.clone(), AppMethod::Click, json!({"x": 50, "y": 50}))
        .await
        .expect_err("agent click must be blocked during paired-person takeover");
    assert_eq!(blocked.code(), "user_in_control");

    // Phone input dispatches window-scoped click + text + key without self-pausing ScreenPause.
    hub.send_input(
        77,
        &tid,
        LiveViewInputEvent::Mouse {
            action: LiveViewMouseAction::Down,
            x: 80,
            y: 90,
            button: LiveViewMouseButton::Left,
            buttons: 1,
            click_count: 1,
            modifiers: 0,
        },
    )
    .await
    .expect("mouse down");
    hub.send_input(
        77,
        &tid,
        LiveViewInputEvent::Mouse {
            action: LiveViewMouseAction::Up,
            x: 80,
            y: 90,
            button: LiveViewMouseButton::Left,
            buttons: 0,
            click_count: 1,
            modifiers: 0,
        },
    )
    .await
    .expect("mouse up -> click");
    hub.send_input(
        77,
        &tid,
        LiveViewInputEvent::Text {
            text: LiveViewInputText::new("typed from phone").unwrap(),
        },
    )
    .await
    .expect("type_text");
    hub.send_input(
        77,
        &tid,
        LiveViewInputEvent::Key {
            action: LiveViewKeyAction::Down,
            key: "Enter".into(),
            code: "Enter".into(),
            key_code: Some(13),
            text: None,
            modifiers: 0,
        },
    )
    .await
    .expect("press_key");
    {
        let inner = engine.inner.lock().await;
        let bound = &inner.bound[&(tid.clone(), "win-a".to_owned())];
        let key = Map::from_iter([("key".to_owned(), json!("a"))]);
        let stale = inner.foreign.check(&tid, bound, "press_key", &key);
        assert!(stale.is_err(), "the person changed what the agent had seen");
    }
    assert!(
        !engine.pause().is_paused(),
        "phone live-view input must not self-pause ScreenPause"
    );

    let lines: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    assert!(
        lines.iter().any(|e| {
            e["tool"] == "click"
                && e["args"]["target"]["window_id"] == 7
                && e["args"]["coordinate_space"] == "window_points"
        }),
        "expected window-scoped click in driver log: {lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|e| e["tool"] == "type_text" && e["args"]["text"] == "typed from phone"),
        "expected type_text in driver log"
    );
    assert!(
        lines
            .iter()
            .any(|e| e["tool"] == "press_key" && e["args"]["key"] == "return"),
        "expected press_key in driver log"
    );

    // P1-3 regression: mixed-case `com.apple.TextEdit` must NOT restart cua-driver or wipe
    // `elements_by_token`, so `Probe` over AXTextArea still returns `editable: true`.
    let probe_ack = hub
        .send_input(77, &tid, LiveViewInputEvent::Probe { x: 40, y: 40 })
        .await
        .expect("probe editable after live input");
    assert_eq!(probe_ack.editable, Some(true));

    // A secure editable field should also offer the owner a keyboard.
    let secure_probe = hub
        .send_input(77, &tid, LiveViewInputEvent::Probe { x: 360, y: 25 })
        .await
        .expect("probe secure field");
    assert_eq!(secure_probe.editable, Some(true));

    // P1-5 regression: another thread attempting BindApp or pre-observe Click on the same
    // controlled PID/app is immediately refused `user_in_control`.
    let mut other_thread_ctx = ctx(
        Some(AppBinding {
            pid: 42,
            window_id: 7,
        }),
        None,
    );
    other_thread_ctx.thread = ThreadId::new("other-thread");
    let cross_click = engine
        .call(
            other_thread_ctx.clone(),
            AppMethod::Click,
            json!({"x": 10, "y": 10}),
        )
        .await
        .expect_err("cross-thread pre-observe click on controlled PID must be blocked");
    assert_eq!(cross_click.code(), "user_in_control");
    let cross_launch = engine
        .call(
            other_thread_ctx.clone(),
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.apple.TextEdit"}),
        )
        .await
        .expect_err("cross-thread LaunchApp on controlled app must be blocked");
    assert_eq!(cross_launch.code(), "user_in_control");
    let cross_launch_camel = engine
        .call(
            other_thread_ctx,
            AppMethod::LaunchApp,
            json!({"bundleId": "com.apple.TextEdit"}),
        )
        .await
        .expect_err("cross-thread camelCase bundleId LaunchApp must be blocked");
    assert_eq!(cross_launch_camel.code(), "user_in_control");

    // Rule 4: local desktop human input yields the driven window and revokes phone takeover.
    let now = now_ms() + 1_000;
    assert!(record_monitored_human_input(
        &engine.pause,
        &engine.window_yield,
        &engine.cursor_phases,
        &engine.active_cursor_targets,
        &engine.active_until,
        &engine.live_control_state,
        MonitoredHumanEvent {
            now,
            at: now,
            kinds: &[super::super::input_log::InputKind::Pointer],
        },
    ));
    assert!(!engine.pause().is_paused());
    assert!(!engine.live_control_state.has_any_lease());
    {
        let notices = revoked.lock().unwrap();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].controller, LiveViewController::None);
    }

    // The owner can resume during secure input. The agent still cannot observe this window.
    engine.pause().resume(now + 10);
    engine.secure_input_override.store(true, Ordering::SeqCst);
    let err = engine
        .call(obs_ctx.clone(), AppMethod::GetWindowState, json!({}))
        .await
        .expect_err("agent observe must still refuse secure input");
    assert_eq!(err.code(), "secure_input_active");
    hub.take_control(
        77,
        ControlAlive::from(Arc::new(AtomicBool::new(true))),
        &tid,
        Arc::new(|_| {}),
    )
    .await
    .expect("owner takeover during secure input");
    engine.update_live_target_title(&tid, 42, 7, "Safari - Private Browsing");
    hub.send_input(
        77,
        &tid,
        LiveViewInputEvent::Text {
            text: LiveViewInputText::new("owner test input").unwrap(),
        },
    )
    .await
    .expect("owner input during secure input in a private window");
    assert!(engine.live_control_state.has_thread_lease(&tid));
    engine.secure_input_override.store(false, Ordering::SeqCst);

    // Ending the turn revokes the lease and refuses any further takeover.
    engine
        .on_turn_ended(tid.as_str(), 1, TurnEndReason::Stop)
        .await;
    assert!(!engine.live_control_state.has_thread_lease(&tid));
    let ended_err = hub
        .take_control(
            77,
            ControlAlive::from(Arc::new(AtomicBool::new(true))),
            &tid,
            Arc::new(|_| {}),
        )
        .await
        .expect_err("takeover after turn end must be refused");
    assert_eq!(ended_err.code, "stopped");
}

#[test]
fn app_error_preserves_specific_static_guard_guidance_and_missing_codes() {
    // Missing static_text codes (`DF-402`)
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
            "{code}: msg={:?} next={:?}",
            err.message(),
            err.next_step()
        );
    }

    // Guard refusal preserves specific static message & next_step instead of generic "arguments are not valid"
    let mut chat_pt = fail("invalid_argument", "Use element numbers in KakaoTalk");
    chat_pt.detail = Some("chat_point_refused".into());
    chat_pt.public_message = Some(
        "Use observed element numbers in chat apps; pointer coordinates cannot be checked for a send button.",
    );
    let mapped = app_error(&chat_pt);
    assert!(mapped.message().contains("chat apps"));
    assert!(mapped.next_step().unwrap().contains("observe()"));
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
