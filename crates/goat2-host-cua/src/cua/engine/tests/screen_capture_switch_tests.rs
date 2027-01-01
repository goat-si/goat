/// Part 90 G-01: with enableComputerScreenCapture off, computer use stays on the accessibility tree.
/// A screenshot (or cached zoom) is refused NotSent before the driver is asked for pixels, an
/// accessibility read still works, and turning the switch back on lets the next capture through.
#[cfg(unix)]
#[tokio::test]
async fn screen_capture_switch_refuses_pixels_and_keeps_accessibility_reads() {
    let extra = r#"
        if name == "get_window_state":
            reply_win(req_id, snap="snap-c1", shot=bool(args.get("include_screenshot")))
            handled = True
"#;
    let rig = DriverRig::plain(extra, desk_with(Some(AppAnswer::AlwaysAllow)));
    let (tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings {
        enable_computer_screen_capture: false,
        ..goat2_contracts::HostSettings::default()
    });
    rig.engine.attach_settings(rx);
    assert!(rig.engine.is_enabled());
    assert!(!rig.engine.screen_capture_enabled());
    bind_textedit(&rig.engine, &rig.log).await;

    for args in [
        json!({}),
        json!({"cached_zoom": true, "x1": 10, "y1": 20, "x2": 50, "y2": 60}),
    ] {
        let refused = rig
            .engine
            .call(bound_ctx(), AppMethod::Screenshot, args.clone())
            .await
            .unwrap_err();
        assert_eq!(refused.code(), "screen_capture_disabled", "{args}");
        assert_eq!(refused.effect(), Effect::NotSent, "{args}");
        assert!(
            refused.message().contains("Settings > Computer use"),
            "{}",
            refused.message()
        );
    }
    for ocr_args in [
        json!({"include_ocr": true}),
        json!({"includeOcr": true}),
        json!({"include_ocr": null, "includeOcr": true}),
        json!({"include_ocr": false, "includeOcr": true}),
    ] {
        let refused = rig
            .engine
            .call(bound_ctx(), AppMethod::GetWindowState, ocr_args.clone())
            .await
            .unwrap_err();
        assert_eq!(refused.code(), "screen_capture_disabled", "{ocr_args}");
        assert_eq!(refused.effect(), Effect::NotSent, "{ocr_args}");
    }
    for tree_args in [
        json!({}),
        json!({"include_ocr": null}),
        json!({"includeOcr": null}),
        json!({"include_ocr": false}),
    ] {
        rig.engine
            .call(bound_ctx(), AppMethod::GetWindowState, tree_args)
            .await
            .expect("accessibility read");
    }
    let tree_calls: Vec<Value> = read_jsonl(&rig.log)
        .into_iter()
        .filter(|e| e["tool"] == "get_window_state" && e["args"]["include_screenshot"] == false)
        .collect();
    assert_eq!(tree_calls.len(), 4);
    for call in &tree_calls {
        let mut contract_args = call["args"].clone();
        if cfg!(target_os = "linux") {
            assert!(
                contract_args.get("include_ocr").is_none(),
                "Linux must omit include_ocr: {call}"
            );
        } else {
            assert_eq!(
                contract_args.get("include_ocr"),
                Some(&json!(false)),
                "{call}"
            );
            contract_args.as_object_mut().unwrap().remove("include_ocr");
        }
        let parsed: cua_driver_contract::GetWindowStateInput =
            serde_json::from_value(contract_args).expect("GetWindowStateInput");
        assert_eq!(parsed.include_screenshot, Some(false));
        assert_eq!(parsed.include_accessibility_tree, Some(true));
    }
    let asked_for_pixels = || {
        read_jsonl(&rig.log).iter().any(|e| {
            (e["tool"] == "get_window_state" && e["args"]["include_screenshot"] == true)
                || e["tool"] == "zoom"
        })
    };
    assert!(!asked_for_pixels(), "no pixel request may reach the driver");

    tx.send_modify(|s| s.enable_computer_screen_capture = true);
    assert!(rig.engine.screen_capture_enabled());
    rig.engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("screenshot once capture on");
    assert!(asked_for_pixels());
}

struct TextOnlyMcpHarness {
    engine: Arc<CuaAppEngine>,
    recorded: Arc<std::sync::Mutex<Vec<Value>>>,
    list_attempts: Arc<std::sync::atomic::AtomicUsize>,
    _settings_tx: tokio::sync::watch::Sender<goat2_contracts::HostSettings>,
    server_task: tokio::task::JoinHandle<()>,
}

impl Drop for TextOnlyMcpHarness {
    fn drop(&mut self) {
        self.server_task.abort();
    }
}

impl TextOnlyMcpHarness {
    async fn start(
        version: &str,
        input_schema: Value,
        fail_first_list: bool,
        assert_unverifiable: Option<&str>,
    ) -> Self {
        use rmcp::ServiceExt;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

        let ver = version.to_owned();
        let recorded = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
        let list_attempts = Arc::new(AtomicUsize::new(0));
        let (recorded_srv, attempts_srv) = (recorded.clone(), list_attempts.clone());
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
                        "jsonrpc": "2.0", "id": req_id,
                        "result": {
                            "protocolVersion": "2025-03-26", "capabilities": { "tools": {} },
                            "serverInfo": { "name": "cua-driver", "version": ver }
                        }
                    }),
                    "tools/list" => {
                        let attempt = attempts_srv.fetch_add(1, Ordering::SeqCst) + 1;
                        if fail_first_list && attempt == 1 {
                            json!({"jsonrpc": "2.0", "id": req_id, "error": { "code": -32000, "message": "transient schema error" }})
                        } else {
                            json!({
                                "jsonrpc": "2.0", "id": req_id,
                                "result": { "tools": [{ "name": "get_window_state", "description": "Read window state", "inputSchema": input_schema }] }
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
                        let structured = if name == "get_window_state" {
                            json!({
                                "pid": 42, "window_id": 7, "window_title": "Doc",
                                "window_bounds": {"x": 0, "y": 0, "width": 400, "height": 300},
                                "tree_markdown": "- [0] AXWindow \"Doc\"", "elements_complete": true, "snapshot_id": "snap-1",
                                "elements": [{"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc", "frame": {"x": 0, "y": 0, "w": 400, "h": 300}}]
                            })
                        } else {
                            json!({"session": "goat-host-1", "enabled": true})
                        };
                        json!({"jsonrpc": "2.0", "id": req_id, "result": {"content": [{"type": "text", "text": "ok"}], "structuredContent": structured, "isError": false}})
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
        if let Some(label) = assert_unverifiable {
            assert_eq!(
                driver
                    .tool_param_support("get_window_state", "include_ocr")
                    .await,
                crate::cua::driver::ToolParamSupport::Unverifiable,
                "{label} must classify as Unverifiable"
            );
        }
        let engine = Arc::new(CuaAppEngine::new(
            None,
            None,
            desk_with(Some(AppAnswer::AlwaysAllow)),
        ));
        let (tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings {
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
        Self {
            engine,
            recorded,
            list_attempts,
            _settings_tx: tx,
            server_task,
        }
    }

    fn ctx() -> AppCallCtx {
        let mut c = bound_ctx();
        c.thread = ThreadId::new("t1");
        c.target_ref = Some(json!({"id": "app-1", "kind": "app", "generation": 1}));
        c
    }

    async fn call_state(&self, args: Value) -> Result<Vec<Value>, AppError> {
        self.engine
            .call(Self::ctx(), AppMethod::GetWindowState, args)
            .await?;
        Ok(self.recorded.lock().unwrap().clone())
    }
}

fn window_state_schema(with_ocr: bool) -> Value {
    let mut props = json!({
        "pid": {"type": "integer"},
        "window_id": {"type": "integer"},
        "include_accessibility_tree": {"type": "boolean"},
        "include_screenshot": {"type": "boolean"}
    });
    if with_ocr {
        props["include_ocr"] = json!({"type": "boolean"});
    }
    json!({"type": "object", "properties": props})
}

#[tokio::test]
async fn text_only_mode_emits_include_ocr_false_only_when_driver_schema_declares_it() {
    let run = |advertise_ocr: bool| async move {
        let h = TextOnlyMcpHarness::start(
            super::super::pin::DRIVER_VERSION,
            window_state_schema(advertise_ocr),
            false,
            None,
        )
        .await;
        h.call_state(json!({"include_ocr": null})).await
    };
    if cfg!(target_os = "linux") {
        let without_schema = run(false)
            .await
            .expect("pinned Linux driver omits include_ocr");
        assert_eq!(without_schema.len(), 1);
        assert!(without_schema[0].get("include_ocr").is_none());
        let parsed: cua_driver_contract::GetWindowStateInput =
            serde_json::from_value(without_schema[0].clone()).expect("strict GetWindowStateInput");
        assert_eq!(parsed.pid, 42);
    } else {
        let err = run(false)
            .await
            .expect_err("macOS/Windows driver omitting include_ocr must fail closed");
        assert_eq!(err.code(), "screen_capture_disabled");
        assert_eq!(err.effect(), Effect::NotSent);
        assert_eq!(
            err.detail().map(|d| d.as_str()),
            Some("driver_schema_unverifiable")
        );
    }

    let with_schema = run(true)
        .await
        .expect("driver advertising include_ocr succeeds");
    assert_eq!(with_schema.len(), 1);
    assert_eq!(with_schema[0]["include_ocr"], json!(false));
}

#[tokio::test]
async fn text_only_mode_fails_closed_on_unverifiable_schema_without_caching_failure() {
    use std::sync::atomic::Ordering;
    let h = TextOnlyMcpHarness::start(
        super::super::pin::DRIVER_VERSION,
        window_state_schema(true),
        true,
        None,
    )
    .await;

    // 1. First lookup fails -> refuses fail-closed without dispatching get_window_state.
    let err = h
        .call_state(json!({}))
        .await
        .expect_err("unverifiable schema fails closed");
    assert_eq!(err.code(), "screen_capture_disabled");
    assert_eq!(err.effect(), Effect::NotSent);
    assert_eq!(
        err.detail().map(|d| d.as_str()),
        Some("driver_schema_unverifiable")
    );
    assert_eq!(h.list_attempts.load(Ordering::SeqCst), 1);
    assert!(h.recorded.lock().unwrap().is_empty());

    // 2. Failed lookup was NOT cached -> retries tools/list, succeeds, injects include_ocr: false.
    let sent = h
        .call_state(json!({}))
        .await
        .expect("recovers on healthy lookup");
    assert_eq!(h.list_attempts.load(Ordering::SeqCst), 2);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["include_ocr"], json!(false));

    // 3. Successful schema lookup IS cached -> no third tools/list RPC.
    h.call_state(json!({}))
        .await
        .expect("cached schema keeps succeeding");
    assert_eq!(h.list_attempts.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn text_only_mode_refuses_malformed_or_incomplete_tool_schemas_fail_closed() {
    for (label, input_schema) in [
        ("missing_properties", json!({"type": "object"})),
        (
            "non_object_properties",
            json!({"type": "object", "properties": ["include_screenshot"]}),
        ),
        (
            "empty_properties",
            json!({"type": "object", "properties": {}}),
        ),
        (
            "missing_include_screenshot",
            json!({"type": "object", "properties": {"pid": {"type": "integer"}}}),
        ),
    ] {
        let h = TextOnlyMcpHarness::start(
            super::super::pin::DRIVER_VERSION,
            input_schema,
            false,
            (label != "missing_include_screenshot").then_some(label),
        )
        .await;
        let err = h
            .call_state(json!({}))
            .await
            .expect_err("malformed schema refuses");
        assert_eq!(err.code(), "screen_capture_disabled", "{label}");
        assert_eq!(err.effect(), Effect::NotSent, "{label}");
        assert_eq!(
            err.detail().map(|d| d.as_str()),
            Some("driver_schema_unverifiable"),
            "{label}"
        );
    }
}

#[tokio::test]
async fn text_only_mode_requires_audited_driver_version_when_include_ocr_absent() {
    use crate::cua::driver::driver_version_confirms_no_implicit_ocr_for_os;
    let run_for_version = |version: &'static str| async move {
        let h = TextOnlyMcpHarness::start(version, window_state_schema(false), false, None).await;
        h.call_state(json!({})).await
    };

    // Pure OS matrix: only Linux on the audited pinned driver release has zero implicit OCR.
    assert!(driver_version_confirms_no_implicit_ocr_for_os(
        "0.87.0-goat.2",
        "linux"
    ));
    for (ver, os) in [
        ("0.87.0-goat.2", "windows"),
        ("0.87.0-goat.2", "macos"),
        ("0.87.0-goat.1", "linux"),
        ("0.79.2-goat.8", "linux"),
        ("0.79.2-goat.7", "linux"),
        ("0.79.2-goat.3", "linux"),
        ("0.79.2-goat.1", "linux"),
        ("0.76.8-goat.1", "linux"),
        ("0.73.1-goat.15", "linux"),
        ("0.73.1-goat.14", "linux"),
        ("0.73.1-goat.13", "linux"),
    ] {
        assert!(
            !driver_version_confirms_no_implicit_ocr_for_os(ver, os),
            "{ver}/{os}"
        );
    }

    for unverified in ["0.73.1-goat.13", "0.73.1-goat.14", "0.74.0-unverified"] {
        let err = run_for_version(unverified)
            .await
            .expect_err("non-pinned version fails closed");
        assert_eq!(err.code(), "screen_capture_disabled", "{unverified}");
        assert_eq!(err.effect(), Effect::NotSent, "{unverified}");
        assert_eq!(
            err.detail().map(|d| d.as_str()),
            Some("driver_schema_unverifiable"),
            "{unverified}"
        );
    }

    if cfg!(target_os = "linux") {
        let calls = run_for_version(super::super::pin::DRIVER_VERSION)
            .await
            .expect("pinned Linux driver");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["include_screenshot"], json!(false));
        assert!(calls[0].get("include_ocr").is_none());
    } else {
        let err = run_for_version(super::super::pin::DRIVER_VERSION)
            .await
            .expect_err("macOS/Windows fails closed");
        assert_eq!(err.code(), "screen_capture_disabled");
        assert_eq!(err.effect(), Effect::NotSent);
        assert_eq!(
            err.detail().map(|d| d.as_str()),
            Some("driver_schema_unverifiable")
        );
    }
}
