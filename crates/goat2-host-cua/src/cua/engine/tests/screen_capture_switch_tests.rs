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
    engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("accessibility read while capture is off");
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
