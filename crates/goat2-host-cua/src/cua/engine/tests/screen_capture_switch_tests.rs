/// Part 90 G-01: with enableComputerScreenCapture off, computer use stays on the accessibility tree.
/// A screenshot (or cached zoom) is refused NotSent before the driver is asked for pixels, an
/// accessibility read still works, and turning the switch back on lets the next capture through.
#[cfg(unix)]
#[tokio::test]
async fn screen_capture_switch_refuses_pixels_and_keeps_accessibility_reads() {
    let dir = tempfile::Builder::new()
        .prefix("cua-capture-")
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
                        "pid":42,"window_id":7,"window_title":"Doc","snapshot_id":"snap-c1",
                        "window_bounds":{{"x":0,"y":0,"w":400,"h":300}},
                        "screenshot_width":1,"screenshot_height":1
                    }},
                    "isError":False
                }}}})
            else:
                send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{
                    "pid":42,"window_id":7,"window_title":"Doc",
                    "window_bounds":{{"x":0,"y":0,"width":400,"height":300}},
                    "tree_markdown":"- [0] AXWindow \"Doc\"",
                    "elements_complete":True,"snapshot_id":"snap-c1",
                    "elements":[{{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{{"x":0,"y":0,"w":400,"h":300}}}}]
                }})}})
            handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "capture-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));
    let (tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings {
        enable_computer_screen_capture: false,
        ..goat2_contracts::HostSettings::default()
    });
    engine.attach_settings(rx);
    assert!(engine.is_enabled());
    assert!(!engine.screen_capture_enabled());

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

    for args in [
        json!({}),
        json!({"cached_zoom": true, "x1": 10, "y1": 20, "x2": 50, "y2": 60}),
    ] {
        let refused = engine
            .call(bound_ctx(), AppMethod::Screenshot, args.clone())
            .await
            .unwrap_err();
        assert_eq!(refused.code(), "screen_capture_disabled", "{args}");
        assert_eq!(refused.effect(), Effect::NotSent, "{args}");
        assert!(refused.message().contains("Settings > Computer use"), "{}", refused.message());
    }
    for ocr_args in [
        json!({"include_ocr": true}),
        json!({"includeOcr": true}),
        json!({"include_ocr": null, "includeOcr": true}),
        json!({"include_ocr": false, "includeOcr": true}),
    ] {
        let refused_ocr = engine
            .call(bound_ctx(), AppMethod::GetWindowState, ocr_args.clone())
            .await
            .unwrap_err();
        assert_eq!(refused_ocr.code(), "screen_capture_disabled", "{ocr_args}");
        assert_eq!(refused_ocr.effect(), Effect::NotSent, "{ocr_args}");
    }

    for tree_args in [
        json!({}),
        json!({"include_ocr": null}),
        json!({"includeOcr": null}),
        json!({"include_ocr": false}),
    ] {
        engine
            .call(bound_ctx(), AppMethod::GetWindowState, tree_args.clone())
            .await
            .expect("accessibility read while capture is off");
    }
    let tree_calls: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|e| e["tool"] == "get_window_state" && e["args"]["include_screenshot"] == false)
        .collect();
    assert_eq!(tree_calls.len(), 4);
    for call in &tree_calls {
        let mut contract_args = call["args"].clone();
        if cfg!(target_os = "linux") {
            assert!(
                contract_args.get("include_ocr").is_none(),
                "Linux driver without include_ocr must omit include_ocr: {call}"
            );
        } else {
            assert_eq!(
                contract_args.get("include_ocr"),
                Some(&json!(false)),
                "macOS/Windows driver advertising include_ocr must receive include_ocr: false: {call}"
            );
            contract_args.as_object_mut().unwrap().remove("include_ocr");
        }
        // Contract roundtrip: strict deny_unknown_fields GetWindowStateInput accepts the base args.
        let parsed: cua_driver_contract::GetWindowStateInput =
            serde_json::from_value(contract_args)
                .expect("text-only get_window_state args must satisfy GetWindowStateInput");
        assert_eq!(parsed.include_screenshot, Some(false));
        assert_eq!(parsed.include_accessibility_tree, Some(true));
    }
    let asked_for_pixels = |log: &std::path::Path| {
        std::fs::read_to_string(log)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .any(|e| {
                (e["tool"] == "get_window_state" && e["args"]["include_screenshot"] == true)
                    || e["tool"] == "zoom"
            })
    };
    assert!(!asked_for_pixels(&log), "no pixel request may reach the driver");

    tx.send_modify(|s| s.enable_computer_screen_capture = true);
    assert!(engine.screen_capture_enabled());
    engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("screenshot once capture is back on");
    assert!(asked_for_pixels(&log));
}

#[tokio::test]
async fn text_only_mode_emits_include_ocr_false_only_when_driver_schema_declares_it() {
    use rmcp::ServiceExt;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

    async fn run_with_schema(advertise_include_ocr: bool) -> Result<Vec<Value>, AppError> {
        let recorded = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let recorded_srv = recorded.clone();
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move {
            let (read_half, mut write_half) = tokio::io::split(server_io);
            let mut lines = tokio::io::BufReader::new(read_half).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
                if method.starts_with("notifications/") {
                    continue;
                }
                let req_id = msg.get("id").cloned().unwrap_or(Value::Null);
                let reply = match method {
                    "initialize" => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "protocolVersion": "2025-03-26",
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "cua-driver", "version": super::super::pin::DRIVER_VERSION }
                        }
                    }),
                    "tools/list" => {
                        let mut props = json!({
                            "pid": {"type": "integer"},
                            "window_id": {"type": "integer"},
                            "include_accessibility_tree": {"type": "boolean"},
                            "include_screenshot": {"type": "boolean"}
                        });
                        if advertise_include_ocr {
                            props["include_ocr"] = json!({"type": "boolean"});
                        }
                        json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": {
                                "tools": [{
                                    "name": "get_window_state",
                                    "description": "Read window state",
                                    "inputSchema": {
                                        "type": "object",
                                        "properties": props
                                    }
                                }]
                            }
                        })
                    }
                    "tools/call" => {
                        let name = msg
                            .pointer("/params/name")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let args = msg
                            .pointer("/params/arguments")
                            .cloned()
                            .unwrap_or_else(|| json!({}));
                        if name == "get_window_state" {
                            recorded_srv.lock().unwrap().push(args);
                        }
                        let structured = if name == "get_window_state" {
                            json!({
                                "pid": 42,
                                "window_id": 7,
                                "window_title": "Doc",
                                "window_bounds": {"x": 0, "y": 0, "width": 400, "height": 300},
                                "tree_markdown": "- [0] AXWindow \"Doc\"",
                                "elements_complete": true,
                                "snapshot_id": "snap-ocr-1",
                                "elements": [
                                    {"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc", "frame": {"x": 0, "y": 0, "w": 400, "h": 300}}
                                ]
                            })
                        } else {
                            json!({"session": "goat-host-1", "enabled": true})
                        };
                        json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": {
                                "content": [{"type": "text", "text": "ok"}],
                                "structuredContent": structured,
                                "isError": false
                            }
                        })
                    }
                    _ => json!({"jsonrpc": "2.0", "id": req_id, "result": {}}),
                };
                let mut bytes = serde_json::to_vec(&reply).unwrap();
                bytes.push(b'\n');
                if write_half.write_all(&bytes).await.is_err() {
                    break;
                }
                let _ = write_half.flush().await;
            }
        });
        let client = ().serve(client_io).await.expect("in-memory MCP handshake");
        let manifest = capability_manifest(&[admitted_app_from_id("com.apple.TextEdit".into())], None);
        let driver = CuaDriver::from_test_mcp_service(
            client,
            super::super::pin::DRIVER_VERSION.to_owned(),
            manifest,
        );
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = Arc::new(CuaAppEngine::new(None, None, desk));
        let (_tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings {
            enable_computer_screen_capture: false,
            ..goat2_contracts::HostSettings::default()
        });
        engine.attach_settings(rx);
        {
            let mut inner = engine.inner.lock().await;
            inner.driver = Some(driver);
            inner.generation = 1;
            inner.admitted.insert("com.apple.TextEdit".into());
            inner.cursor_synced = Some((1, engine.cursor_config()));
            let mut b = BoundWindow::new(
                json!({"id": "app-1", "kind": "app", "generation": 1}),
                42,
                7,
                "com.apple.TextEdit".into(),
            );
            b.bundle_id = Some("com.apple.TextEdit".into());
            inner.bound.insert((ThreadId::new("t1"), "app-1".into()), b);
        }
        let mut c = bound_ctx();
        c.thread = ThreadId::new("t1");
        c.target_ref = Some(json!({"id": "app-1", "kind": "app", "generation": 1}));
        let res = engine
            .call(c, AppMethod::GetWindowState, json!({"include_ocr": null}))
            .await;
        server_task.abort();
        res.map(|_| recorded.lock().unwrap().clone())
    }

    if cfg!(target_os = "linux") {
        let without_schema = run_with_schema(false)
            .await
            .expect("pinned Linux driver without include_ocr omits include_ocr cleanly");
        assert_eq!(without_schema.len(), 1);
        assert!(without_schema[0].get("include_ocr").is_none());
        let parsed: cua_driver_contract::GetWindowStateInput =
            serde_json::from_value(without_schema[0].clone())
                .expect("omitted include_ocr satisfies strict GetWindowStateInput");
        assert_eq!(parsed.pid, 42);
    } else {
        let err = run_with_schema(false)
            .await
            .expect_err("macOS/Windows driver omitting include_ocr must refuse fail-closed");
        assert_eq!(err.code(), "screen_capture_disabled");
        assert_eq!(err.effect(), Effect::NotSent);
        assert_eq!(
            err.detail().map(|d| d.as_str()),
            Some("driver_schema_unverifiable")
        );
    }

    let with_schema = run_with_schema(true)
        .await
        .expect("driver advertising include_ocr succeeds with include_ocr: false");
    assert_eq!(with_schema.len(), 1);
    assert_eq!(with_schema[0]["include_ocr"], json!(false));
}

#[tokio::test]
async fn text_only_mode_fails_closed_on_unverifiable_schema_without_caching_failure() {
    use rmcp::ServiceExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

    let list_attempts = Arc::new(AtomicUsize::new(0));
    let recorded = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let list_attempts_srv = list_attempts.clone();
    let recorded_srv = recorded.clone();
    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let server_task = tokio::spawn(async move {
        let (read_half, mut write_half) = tokio::io::split(server_io);
        let mut lines = tokio::io::BufReader::new(read_half).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
            if method.starts_with("notifications/") {
                continue;
            }
            let req_id = msg.get("id").cloned().unwrap_or(Value::Null);
            let reply = match method {
                "initialize" => json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "protocolVersion": "2025-03-26",
                        "capabilities": { "tools": {} },
                        "serverInfo": { "name": "cua-driver", "version": super::super::pin::DRIVER_VERSION }
                    }
                }),
                "tools/list" => {
                    let attempt = list_attempts_srv.fetch_add(1, Ordering::SeqCst) + 1;
                    if attempt == 1 {
                        // Transient failure on the first lookup must NOT be cached.
                        json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "error": { "code": -32000, "message": "transient schema error" }
                        })
                    } else {
                        json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": {
                                "tools": [{
                                    "name": "get_window_state",
                                    "description": "Read window state",
                                    "inputSchema": {
                                        "type": "object",
                                        "properties": {
                                            "pid": {"type": "integer"},
                                            "window_id": {"type": "integer"},
                                            "include_accessibility_tree": {"type": "boolean"},
                                            "include_screenshot": {"type": "boolean"},
                                            "include_ocr": {"type": "boolean"}
                                        }
                                    }
                                }]
                            }
                        })
                    }
                }
                "tools/call" => {
                    let name = msg
                        .pointer("/params/name")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let args = msg
                        .pointer("/params/arguments")
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    if name == "get_window_state" {
                        recorded_srv.lock().unwrap().push(args);
                    }
                    json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "content": [{"type": "text", "text": "ok"}],
                            "structuredContent": {
                                "pid": 42,
                                "window_id": 7,
                                "window_title": "Doc",
                                "window_bounds": {"x": 0, "y": 0, "width": 400, "height": 300},
                                "tree_markdown": "- [0] AXWindow \"Doc\"",
                                "elements_complete": true,
                                "snapshot_id": "snap-retry-1",
                                "elements": [
                                    {"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc", "frame": {"x": 0, "y": 0, "w": 400, "h": 300}}
                                ]
                            },
                            "isError": false
                        }
                    })
                }
                _ => json!({"jsonrpc": "2.0", "id": req_id, "result": {}}),
            };
            let mut bytes = serde_json::to_vec(&reply).unwrap();
            bytes.push(b'\n');
            if write_half.write_all(&bytes).await.is_err() {
                break;
            }
            let _ = write_half.flush().await;
        }
    });

    let client = ().serve(client_io).await.expect("in-memory MCP handshake");
    let manifest = capability_manifest(&[admitted_app_from_id("com.apple.TextEdit".into())], None);
    let driver = CuaDriver::from_test_mcp_service(
        client,
        super::super::pin::DRIVER_VERSION.to_owned(),
        manifest,
    );
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = Arc::new(CuaAppEngine::new(None, None, desk));
    let (_tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings {
        enable_computer_screen_capture: false,
        ..goat2_contracts::HostSettings::default()
    });
    engine.attach_settings(rx);
    {
        let mut inner = engine.inner.lock().await;
        inner.driver = Some(driver);
        inner.generation = 1;
        inner.admitted.insert("com.apple.TextEdit".into());
        inner.cursor_synced = Some((1, engine.cursor_config()));
        let mut b = BoundWindow::new(
            json!({"id": "app-1", "kind": "app", "generation": 1}),
            42,
            7,
            "com.apple.TextEdit".into(),
        );
        b.bundle_id = Some("com.apple.TextEdit".into());
        inner.bound.insert((ThreadId::new("t1"), "app-1".into()), b);
    }

    let make_ctx = || {
        let mut c = bound_ctx();
        c.thread = ThreadId::new("t1");
        c.target_ref = Some(json!({"id": "app-1", "kind": "app", "generation": 1}));
        c
    };

    // First call: schema lookup fails -> refuses fail-closed without dispatching get_window_state.
    let err = engine
        .call(make_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect_err("unverifiable driver schema must fail closed in text-only mode");
    assert_eq!(err.code(), "screen_capture_disabled");
    assert_eq!(err.effect(), Effect::NotSent);
    assert_eq!(
        err.detail().map(|d| d.as_str()),
        Some("driver_schema_unverifiable")
    );
    assert_eq!(list_attempts.load(Ordering::SeqCst), 1);
    assert!(
        recorded.lock().unwrap().is_empty(),
        "no get_window_state call may dispatch when schema is unverifiable"
    );

    // Second call: failed lookup was NOT cached -> retries tools/list, succeeds, injects include_ocr: false.
    engine
        .call(make_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("subsequent healthy schema lookup must recover and succeed");
    assert_eq!(list_attempts.load(Ordering::SeqCst), 2);
    let sent = recorded.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["include_ocr"], json!(false));

    // Third call: successful schema lookup IS cached -> no third tools/list RPC.
    engine
        .call(make_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("cached schema lookup must keep succeeding");
    assert_eq!(list_attempts.load(Ordering::SeqCst), 2);
    server_task.abort();
}

#[tokio::test]
async fn text_only_mode_refuses_malformed_or_incomplete_tool_schemas_fail_closed() {
    use rmcp::ServiceExt;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

    for (label, input_schema) in [
        ("missing_properties", json!({"type": "object"})),
        (
            "non_object_properties",
            json!({"type": "object", "properties": ["include_screenshot"]}),
        ),
        ("empty_properties", json!({"type": "object", "properties": {}})),
        (
            "missing_include_screenshot",
            json!({"type": "object", "properties": {"pid": {"type": "integer"}}}),
        ),
    ] {
        let schema_srv = input_schema.clone();
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move {
            let (read_half, mut write_half) = tokio::io::split(server_io);
            let mut lines = tokio::io::BufReader::new(read_half).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
                if method.starts_with("notifications/") {
                    continue;
                }
                let req_id = msg.get("id").cloned().unwrap_or(Value::Null);
                let reply = match method {
                    "initialize" => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "protocolVersion": "2025-03-26",
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "cua-driver", "version": super::super::pin::DRIVER_VERSION }
                        }
                    }),
                    "tools/list" => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "tools": [{
                                "name": "get_window_state",
                                "description": "Read window state",
                                "inputSchema": schema_srv
                            }]
                        }
                    }),
                    _ => json!({"jsonrpc": "2.0", "id": req_id, "result": {}}),
                };
                let mut bytes = serde_json::to_vec(&reply).unwrap();
                bytes.push(b'\n');
                if write_half.write_all(&bytes).await.is_err() {
                    break;
                }
                let _ = write_half.flush().await;
            }
        });

        let client = ().serve(client_io).await.expect("in-memory MCP handshake");
        let manifest =
            capability_manifest(&[admitted_app_from_id("com.apple.TextEdit".into())], None);
        let driver = CuaDriver::from_test_mcp_service(
            client,
            super::super::pin::DRIVER_VERSION.to_owned(),
            manifest,
        );
        if label != "missing_include_screenshot" {
            assert_eq!(
                driver.tool_param_support("get_window_state", "include_ocr").await,
                crate::cua::driver::ToolParamSupport::Unverifiable,
                "{label} must classify as Unverifiable, never Unsupported"
            );
        }
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = Arc::new(CuaAppEngine::new(None, None, desk));
        let (_tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings {
            enable_computer_screen_capture: false,
            ..goat2_contracts::HostSettings::default()
        });
        engine.attach_settings(rx);
        {
            let mut inner = engine.inner.lock().await;
            inner.driver = Some(driver);
            inner.generation = 1;
            inner.admitted.insert("com.apple.TextEdit".into());
            inner.cursor_synced = Some((1, engine.cursor_config()));
            let mut b = BoundWindow::new(
                json!({"id": "app-1", "kind": "app", "generation": 1}),
                42,
                7,
                "com.apple.TextEdit".into(),
            );
            b.bundle_id = Some("com.apple.TextEdit".into());
            inner.bound.insert((ThreadId::new("t1"), "app-1".into()), b);
        }
        let mut c = bound_ctx();
        c.thread = ThreadId::new("t1");
        c.target_ref = Some(json!({"id": "app-1", "kind": "app", "generation": 1}));
        let err = engine
            .call(c, AppMethod::GetWindowState, json!({}))
            .await
            .expect_err("malformed or incomplete tool schema must refuse fail-closed");
        assert_eq!(err.code(), "screen_capture_disabled", "{label}");
        assert_eq!(err.effect(), Effect::NotSent, "{label}");
        assert_eq!(
            err.detail().map(|d| d.as_str()),
            Some("driver_schema_unverifiable"),
            "{label}"
        );
        server_task.abort();
    }
}

#[tokio::test]
async fn text_only_mode_requires_audited_driver_version_when_include_ocr_absent() {
    use rmcp::ServiceExt;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

    async fn run_for_version(version: &str) -> Result<Vec<Value>, AppError> {
        let ver = version.to_owned();
        let recorded = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let recorded_srv = recorded.clone();
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move {
            let (read_half, mut write_half) = tokio::io::split(server_io);
            let mut lines = tokio::io::BufReader::new(read_half).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
                if method.starts_with("notifications/") {
                    continue;
                }
                let req_id = msg.get("id").cloned().unwrap_or(Value::Null);
                let reply = match method {
                    "initialize" => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "protocolVersion": "2025-03-26",
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "cua-driver", "version": ver }
                        }
                    }),
                    "tools/list" => json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "tools": [{
                                "name": "get_window_state",
                                "description": "Read window state",
                                "inputSchema": {
                                    "type": "object",
                                    "properties": {
                                        "pid": {"type": "integer"},
                                        "window_id": {"type": "integer"},
                                        "include_accessibility_tree": {"type": "boolean"},
                                        "include_screenshot": {"type": "boolean"}
                                    }
                                }
                            }]
                        }
                    }),
                    "tools/call" => {
                        let name = msg
                            .pointer("/params/name")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        let args = msg
                            .pointer("/params/arguments")
                            .cloned()
                            .unwrap_or_else(|| json!({}));
                        if name == "get_window_state" {
                            recorded_srv.lock().unwrap().push(args);
                        }
                        json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": {
                                "content": [{"type": "text", "text": "ok"}],
                                "structuredContent": {
                                    "pid": 42,
                                    "window_id": 7,
                                    "window_title": "Doc",
                                    "window_bounds": {"x": 0, "y": 0, "width": 400, "height": 300},
                                    "tree_markdown": "- [0] AXWindow \"Doc\"",
                                    "elements_complete": true,
                                    "snapshot_id": "snap-ver-1",
                                    "elements": [
                                        {"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc", "frame": {"x": 0, "y": 0, "w": 400, "h": 300}}
                                    ]
                                },
                                "isError": false
                            }
                        })
                    }
                    _ => json!({"jsonrpc": "2.0", "id": req_id, "result": {}}),
                };
                let mut bytes = serde_json::to_vec(&reply).unwrap();
                bytes.push(b'\n');
                if write_half.write_all(&bytes).await.is_err() {
                    break;
                }
                let _ = write_half.flush().await;
            }
        });

        let client = ().serve(client_io).await.expect("in-memory MCP handshake");
        let manifest =
            capability_manifest(&[admitted_app_from_id("com.apple.TextEdit".into())], None);
        let driver = CuaDriver::from_test_mcp_service(client, version.to_owned(), manifest);
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = Arc::new(CuaAppEngine::new(None, None, desk));
        let (_tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings {
            enable_computer_screen_capture: false,
            ..goat2_contracts::HostSettings::default()
        });
        engine.attach_settings(rx);
        {
            let mut inner = engine.inner.lock().await;
            inner.driver = Some(driver);
            inner.generation = 1;
            inner.admitted.insert("com.apple.TextEdit".into());
            inner.cursor_synced = Some((1, engine.cursor_config()));
            let mut b = BoundWindow::new(
                json!({"id": "app-1", "kind": "app", "generation": 1}),
                42,
                7,
                "com.apple.TextEdit".into(),
            );
            b.bundle_id = Some("com.apple.TextEdit".into());
            inner.bound.insert((ThreadId::new("t1"), "app-1".into()), b);
        }
        let mut c = bound_ctx();
        c.thread = ThreadId::new("t1");
        c.target_ref = Some(json!({"id": "app-1", "kind": "app", "generation": 1}));
        let res = engine.call(c, AppMethod::GetWindowState, json!({})).await;
        server_task.abort();
        res.map(|_| recorded.lock().unwrap().clone())
    }

    // Pure OS matrix: only Linux on the audited pinned driver release has zero implicit OCR.
    assert!(!crate::cua::driver::driver_version_confirms_no_implicit_ocr_for_os(
        "0.87.0-goat.1",
        "windows"
    ));
    assert!(!crate::cua::driver::driver_version_confirms_no_implicit_ocr_for_os(
        "0.87.0-goat.1",
        "macos"
    ));
    assert!(crate::cua::driver::driver_version_confirms_no_implicit_ocr_for_os(
        "0.87.0-goat.1",
        "linux"
    ));
    assert!(!crate::cua::driver::driver_version_confirms_no_implicit_ocr_for_os(
        "0.79.2-goat.8",
        "linux"
    ));
    assert!(!crate::cua::driver::driver_version_confirms_no_implicit_ocr_for_os(
        "0.79.2-goat.7",
        "linux"
    ));
    assert!(!crate::cua::driver::driver_version_confirms_no_implicit_ocr_for_os(
        "0.79.2-goat.3",
        "linux"
    ));
    assert!(!crate::cua::driver::driver_version_confirms_no_implicit_ocr_for_os(
        "0.79.2-goat.1",
        "linux"
    ));
    assert!(!crate::cua::driver::driver_version_confirms_no_implicit_ocr_for_os(
        "0.76.8-goat.1",
        "linux"
    ));
    assert!(!crate::cua::driver::driver_version_confirms_no_implicit_ocr_for_os(
        "0.73.1-goat.15",
        "linux"
    ));
    assert!(!crate::cua::driver::driver_version_confirms_no_implicit_ocr_for_os(
        "0.73.1-goat.14",
        "linux"
    ));
    assert!(!crate::cua::driver::driver_version_confirms_no_implicit_ocr_for_os(
        "0.73.1-goat.13",
        "linux"
    ));

    // Any legacy or unverified version without include_ocr fails closed on every OS.
    for unverified in ["0.73.1-goat.13", "0.73.1-goat.14", "0.74.0-unverified"] {
        let err = run_for_version(unverified)
            .await
            .expect_err("non-pinned driver version without include_ocr must fail closed");
        assert_eq!(err.code(), "screen_capture_disabled", "{unverified}");
        assert_eq!(err.effect(), Effect::NotSent, "{unverified}");
        assert_eq!(
            err.detail().map(|d| d.as_str()),
            Some("driver_schema_unverifiable"),
            "{unverified}"
        );
    }

    // Pinned 0.87.0-goat.1 without include_ocr succeeds on Linux (zero OCR in platform-linux),
    // and refuses fail-closed on macOS/Windows where omitting include_ocr allows spatial-void OCR.
    if cfg!(target_os = "linux") {
        let calls = run_for_version(super::super::pin::DRIVER_VERSION)
            .await
            .expect("pinned audited Linux driver with include_screenshot should succeed");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["include_screenshot"], json!(false));
        assert!(calls[0].get("include_ocr").is_none());
    } else {
        let err = run_for_version(super::super::pin::DRIVER_VERSION)
            .await
            .expect_err("macOS/Windows driver without include_ocr in schema must fail closed");
        assert_eq!(err.code(), "screen_capture_disabled");
        assert_eq!(err.effect(), Effect::NotSent);
        assert_eq!(
            err.detail().map(|d| d.as_str()),
            Some("driver_schema_unverifiable")
        );
    }
}
