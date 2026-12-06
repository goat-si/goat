#[cfg(unix)]
async fn browser_fixture(bundle: &str) -> (CuaAppEngine, tempfile::TempDir, Vec<Value>) {
    browser_fixture_config(bundle, "whole", json!({})).await
}

#[cfg(unix)]
async fn browser_fixture_config(
    bundle: &str,
    variant: &str,
    observe_args: Value,
) -> (CuaAppEngine, tempfile::TempDir, Vec<Value>) {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("browser-calls.jsonl");
    let extra = format!(
        r#"
        if name == "list_apps":
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"apps":[{{"pid":42,"name":"Browser","bundle_id":{bundle:?}}}]}})}})
            handled = True
        elif name == "get_window_state":
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"pid":42,"window_id":7,"window_title":"Browser","window_bounds":{{"x":0,"y":0,"width":400,"height":300}},"tree_markdown":"- [0] AXWindow \"Browser\"\n  - [1] AXWebArea\n    - [2] AXTextArea \"Content\"\n  - [3] AXTextField \"Address and search bar\"\n  - [4] AXSheet\n    - [5] AXTextField \"OK\"\n  - [6] AXTextField \"Find\"","elements_complete":True,"snapshot_id":"snap-1","elements":[{{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Browser","frame":{{"x":0,"y":0,"w":400,"h":300}}}},{{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXWebArea"}},{{"element_index":2,"element_token":"t2","parent_index":1,"role":"AXTextArea","label":"Content"}},{{"element_index":3,"element_token":"t3","parent_index":0,"role":"AXTextField","label":"Address and search bar"}},{{"element_index":4,"element_token":"t4","parent_index":0,"role":"AXSheet"}},{{"element_index":5,"element_token":"t5","parent_index":4,"role":"AXTextField","label":"OK"}},{{"element_index":6,"element_token":"t6","parent_index":0,"role":"AXTextField","label":"Find"}}]}})}})
            handled = True
"#
    );
    let extra = match variant {
        "focus_web" => extra.replace("\"element_token\":\"t2\"", "\"element_token\":\"t2\",\"focused\":True"),
        "focus_native" => extra.replace("\"element_token\":\"t5\"", "\"element_token\":\"t5\",\"focused\":True"),
        "filtered" => extra.replace("        elif name == \"get_window_state\":", "        elif name == \"get_window_state\" and not args.get(\"query\"):\n            send({\"jsonrpc\":\"2.0\",\"id\":req_id,\"result\":ok_result({\"code\":\"primitive_reply_too_large\"})})\n            handled = True\n        elif name == \"get_window_state\":"),
        "degraded" => extra.replace("\"elements_complete\":True", "\"degraded\":True,\"elements_complete\":True"),
        "incomplete" => extra.replace("  - [6] AXTextField", "      - [6] AXTextField"),
        _ => extra,
    };
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "browser-driver", &script);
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
            json!({"bundle_id":bundle,"window_id":7}),
        ),
    )
    .await
    .expect("bind");
    let observed = engine
        .call(bound_ctx(), AppMethod::GetWindowState, observe_args)
        .await
        .expect("observe");
    let rows = observed.value["elements"].as_array().unwrap();
    let refs = (0..7)
        .map(|index| {
            rows.iter()
                .find(|e| e["index"] == index)
                .map_or(Value::Null, |e| e["ref"].clone())
        })
        .collect();
    (engine, dir, refs)
}

#[cfg(unix)]
async fn browser_refused(method: AppMethod, args: Value, expected: &str, tool: &str) {
    let (engine, dir, refs) = browser_fixture("com.google.Chrome").await;
    let args = match args.as_str().unwrap_or("") {
        "web" if tool == "select_text" => json!({"elementRef": refs[2], "text":"Content"}),
        "web" => json!({"elementRef": refs[2]}),
        "address" => json!({"elementRef": refs[3]}),
        "drag" => json!({"fromEnd":{"elementRef":refs[5]},"toEnd":{"elementRef":refs[2]}}),
        "drag_from" => json!({"fromEnd":{"elementRef":refs[2]},"toEnd":{"elementRef":refs[5]}}),
        _ => unreachable!(),
    };
    let error = engine
        .call(bound_ctx(), method, args)
        .await
        .expect_err("browser input must be refused");
    assert_eq!(error.code(), "browser_surface_required");
    assert_eq!(error.effect(), Effect::NotSent);
    assert_eq!(error.message(), expected);
    assert_eq!(
        error.next_step(),
        Some(
            "Use screen.tab() or screen.openTab({ url }) to navigate and interact with web pages over CDP."
        )
    );
    let calls = std::fs::read_to_string(dir.path().join("browser-calls.jsonl")).unwrap();
    assert!(
        !calls
            .lines()
            .any(|line| serde_json::from_str::<Value>(line).unwrap()["tool"] == tool)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn browser_web_selection_is_refused_before_driver() {
    browser_refused(
        AppMethod::SelectText,
        json!("web"),
        "That element is web content in a browser; screen.app() does not drive pages.",
        "select_text",
    )
    .await;
}
#[cfg(unix)]
#[tokio::test]
async fn browser_web_click_is_refused_before_driver() {
    browser_refused(
        AppMethod::Click,
        json!("web"),
        "That element is web content in a browser; screen.app() does not drive pages.",
        "click",
    )
    .await;
}
#[cfg(unix)]
#[tokio::test]
async fn browser_address_is_refused_before_driver() {
    browser_refused(
        AppMethod::Click,
        json!("address"),
        "That is the browser's address bar; screen.app() does not navigate pages.",
        "click",
    )
    .await;
}
#[cfg(unix)]
#[tokio::test]
async fn browser_drag_web_endpoint_is_refused_before_driver() {
    browser_refused(
        AppMethod::Drag,
        json!("drag"),
        "That element is web content in a browser; screen.app() does not drive pages.",
        "drag",
    )
    .await;
    browser_refused(
        AppMethod::Drag,
        json!("drag_from"),
        "That element is web content in a browser; screen.app() does not drive pages.",
        "drag",
    )
    .await;
}
#[cfg(unix)]
#[tokio::test]
async fn browser_native_sheet_and_non_browser_are_allowed() {
    for (bundle, index) in [("com.google.Chrome", 5), ("com.apple.TextEdit", 2)] {
        let (engine, _dir, refs) = browser_fixture(bundle).await;
        engine
            .call(
                bound_ctx(),
                AppMethod::Click,
                json!({"elementRef":refs[index]}),
            )
            .await
            .expect("native input allowed");
    }
}
#[cfg(unix)]
#[tokio::test]
async fn browser_input_after_restart_requires_fresh_read() {
    let (engine, dir, _) = browser_fixture("com.google.Chrome").await;
    engine
        .restart_driver
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let error = engine
        .call(
            startup_ctx_from(bound_ctx()),
            AppMethod::PressKey,
            json!({"key":"a"}),
        )
        .await
        .expect_err("restart must retire browser read");
    assert!(error.nothing_sent());
    assert_eq!(error.code(), "browser_surface_required");
    assert_eq!(
        error.message(),
        "GOAT could not tell whether this browser element is part of a web page. Observe a browser dialog again before acting on it."
    );
    assert_eq!(
        error.next_step(),
        Some(
            "Use screen.tab() or screen.openTab({ url }) to navigate and interact with web pages over CDP."
        )
    );
    let calls = std::fs::read_to_string(dir.path().join("browser-calls.jsonl")).unwrap();
    assert!(
        !calls
            .lines()
            .any(|line| serde_json::from_str::<Value>(line).unwrap()["tool"] == "press_key")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn browser_group_refuses_each_member_before_driver() {
    let (engine, dir, refs) = browser_fixture("com.google.Chrome").await;
    for (index, element) in [(0, &refs[5]), (1, &refs[2])] {
        let error = engine
            .call(
                bound_ctx(),
                AppMethod::Click,
                json!({"elementRef":element,"batch":{"index":index,"size":2}}),
            )
            .await
            .expect_err("group refused");
        assert_eq!(error.code(), "browser_surface_required");
        assert!(error.nothing_sent());
    }
    let calls = std::fs::read_to_string(dir.path().join("browser-calls.jsonl")).unwrap();
    assert!(
        !calls
            .lines()
            .any(|line| serde_json::from_str::<Value>(line).unwrap()["tool"] == "click")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn browser_hover_element_and_coordinates_are_refused() {
    let (engine, dir, refs) = browser_fixture("com.google.Chrome").await;
    let err = engine
        .call(
            bound_ctx(),
            AppMethod::Hover,
            json!({"elementRef":refs[5],"x":200,"y":200,"coordinate_space":"window_points"}),
        )
        .await
        .expect_err("mixed target refused");
    assert_eq!(err.code(), "invalid_argument");
    assert!(err.nothing_sent());
    let calls = std::fs::read_to_string(dir.path().join("browser-calls.jsonl")).unwrap();
    assert!(
        !calls
            .lines()
            .any(|line| serde_json::from_str::<Value>(line).unwrap()["tool"] == "move_cursor")
    );
}

#[cfg(unix)]
async fn check_focused_surface(method: AppMethod, tool: &str, args: Value) {
    let (engine, dir, _) =
        browser_fixture_config("com.google.Chrome", "focus_web", json!({})).await;
    let err = engine
        .call(bound_ctx(), method, args.clone())
        .await
        .expect_err("web focus refused");
    assert_eq!(
        err.message(),
        "That element is web content in a browser; screen.app() does not drive pages."
    );
    assert_eq!(err.code(), "browser_surface_required");
    assert!(err.nothing_sent());
    let calls = std::fs::read_to_string(dir.path().join("browser-calls.jsonl")).unwrap();
    assert!(
        !calls
            .lines()
            .any(|line| serde_json::from_str::<Value>(line).unwrap()["tool"] == tool)
    );
    let (engine, dir, _) =
        browser_fixture_config("com.google.Chrome", "focus_native", json!({})).await;
    engine
        .call(bound_ctx(), method, args)
        .await
        .expect("native focus allowed");
    let calls = std::fs::read_to_string(dir.path().join("browser-calls.jsonl")).unwrap();
    assert!(
        calls
            .lines()
            .any(|line| serde_json::from_str::<Value>(line).unwrap()["tool"] == tool)
    );
}
#[cfg(unix)]
#[tokio::test]
async fn browser_focused_type_text_follows_surface() {
    check_focused_surface(AppMethod::TypeText, "type_text", json!({"text":"a"})).await;
}
#[cfg(unix)]
#[tokio::test]
async fn browser_focused_press_key_follows_surface() {
    check_focused_surface(AppMethod::PressKey, "press_key", json!({"key":"a"})).await;
}

#[cfg(unix)]
#[tokio::test]
async fn browser_set_value_does_not_use_focus_fallback() {
    let (engine, dir, _) =
        browser_fixture_config("com.google.Chrome", "focus_native", json!({})).await;
    let err = engine
        .call(bound_ctx(), AppMethod::SetValue, json!({"value":"a"}))
        .await
        .expect_err("no target");
    assert_eq!(err.code(), "browser_surface_required");
    assert!(err.message().contains("could not tell"));
    assert!(err.nothing_sent());
    let calls = std::fs::read_to_string(dir.path().join("browser-calls.jsonl")).unwrap();
    assert!(
        !calls
            .lines()
            .any(|line| serde_json::from_str::<Value>(line).unwrap()["tool"] == "set_value")
    );
}

#[cfg(unix)]
async fn check_browser_unverified(variant: &str) {
    let (engine, dir, refs) = browser_fixture_config("com.google.Chrome", variant, json!({})).await;
    let err = engine
        .call(bound_ctx(), AppMethod::Click, json!({"elementRef":refs[6]}))
        .await
        .expect_err("unverified");
    assert_eq!(err.code(), "browser_surface_required", "{variant}");
    assert!(err.message().contains("could not tell"), "{variant}");
    assert!(err.nothing_sent());
    let calls = std::fs::read_to_string(dir.path().join("browser-calls.jsonl")).unwrap();
    assert!(
        !calls
            .lines()
            .any(|line| serde_json::from_str::<Value>(line).unwrap()["tool"] == "click")
    );
}
#[cfg(unix)]
#[tokio::test]
async fn browser_degraded_read_is_unverified() {
    check_browser_unverified("degraded").await;
}
#[cfg(unix)]
#[tokio::test]
async fn browser_incomplete_ancestry_is_unverified() {
    check_browser_unverified("incomplete").await;
}

#[cfg(unix)]
#[tokio::test]
async fn browser_filtered_read_is_unverified() {
    let (engine, dir, refs) = browser_fixture_config(
        "com.google.Chrome",
        "filtered",
        json!({"mode":"query", "query":{"name":"Find"}}),
    )
    .await;
    let err = engine
        .call(bound_ctx(), AppMethod::Click, json!({"elementRef":refs[6]}))
        .await
        .expect_err("filtered ancestry unverified");
    assert_eq!(err.code(), "browser_surface_required");
    assert!(err.message().contains("could not tell"));
    assert!(err.nothing_sent());
    let calls = std::fs::read_to_string(dir.path().join("browser-calls.jsonl")).unwrap();
    assert!(calls.lines().any(|line| {
        let v = serde_json::from_str::<Value>(line).unwrap();
        v["tool"] == "get_window_state" && v["args"]["query"].is_string()
    }));
    assert!(
        !calls
            .lines()
            .any(|line| serde_json::from_str::<Value>(line).unwrap()["tool"] == "click")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn browser_since_read_is_unverified() {
    let (engine, dir, _) = browser_fixture("com.google.Chrome").await;
    let base = {
        let inner = engine.inner.lock().await;
        inner
            .bound
            .values()
            .next()
            .unwrap()
            .observation_id
            .clone()
            .unwrap()
    };
    let observed = engine
        .call(
            bound_ctx(),
            AppMethod::GetWindowState,
            json!({"mode":"diff","baseObservationId":base}),
        )
        .await
        .expect("diff read");
    let refs = observed.value["elements"].as_array().unwrap();
    let element = refs.iter().find(|e| e["index"] == 6).expect("field")["ref"].clone();
    let err = engine
        .call(bound_ctx(), AppMethod::Click, json!({"elementRef":element}))
        .await
        .expect_err("diff ancestry unverified");
    assert_eq!(err.code(), "browser_surface_required");
    assert!(err.message().contains("could not tell"));
    assert!(err.nothing_sent());
    let calls = std::fs::read_to_string(dir.path().join("browser-calls.jsonl")).unwrap();
    assert!(calls.lines().any(|line| {
        let v = serde_json::from_str::<Value>(line).unwrap();
        v["tool"] == "get_window_state" && v["args"]["since"].is_string()
    }));
    assert!(
        !calls
            .lines()
            .any(|line| serde_json::from_str::<Value>(line).unwrap()["tool"] == "click")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn browser_native_sheet_in_degraded_read_is_allowed() {
    let (engine, dir, refs) =
        browser_fixture_config("com.google.Chrome", "degraded", json!({})).await;
    engine
        .call(bound_ctx(), AppMethod::Click, json!({"elementRef":refs[5]}))
        .await
        .expect("sheet remains a native boundary");
    let calls = std::fs::read_to_string(dir.path().join("browser-calls.jsonl")).unwrap();
    assert!(
        calls
            .lines()
            .any(|line| serde_json::from_str::<Value>(line).unwrap()["tool"] == "click")
    );
}

#[test]
fn browser_key_is_excluded_from_desktop_browser_surface() {
    use super::super::desktop::browser_surface;
    assert!(browser_surface::is_excluded_browser_tool("browser_key"));
    assert!(!browser_surface::guarded("browser_key"));
    for tool in browser_surface::EXCLUDED_BROWSER_TOOLS {
        assert!(
            browser_surface::is_excluded_browser_tool(tool),
            "{tool} must be classified as excluded"
        );
        assert!(
            !browser_surface::guarded(tool),
            "{tool} must not be treated as a desktop app input method"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn browser_group_refusal_reports_exact_web_reason_and_allows_verified_native_batch() {
    let (engine, dir, refs) = browser_fixture("com.google.Chrome").await;

    // 1. Direct grouped call targeting web content reports exact Web reason (not generic Unverified).
    let web_err = engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": refs[2], "batch": {"index": 0, "size": 2}}),
        )
        .await
        .expect_err("web content in group refused");
    assert_eq!(web_err.code(), "browser_surface_required");
    assert_eq!(
        web_err.message(),
        "That element is web content in a browser; screen.app() does not drive pages."
    );

    // 2. preflight_batch inspecting ALL members rejects mixed [native, web] pinpointing index 1 with exact Web reason.
    let mut c1 = bound_ctx();
    c1.call_id = 11;
    let mut c2 = bound_ctx();
    c2.call_id = 12;
    let mixed = engine
        .preflight_batch(&[
            (c1.clone(), AppMethod::Click, json!({"elementRef": refs[5]})),
            (c2.clone(), AppMethod::Click, json!({"elementRef": refs[2]})),
        ])
        .await
        .expect("mixed native+web batch must be refused");
    assert_eq!(mixed[0].1.code(), "not_run");
    assert_eq!(mixed[1].1.code(), "browser_surface_required");
    assert_eq!(
        mixed[1].1.message(),
        "That element is web content in a browser; screen.app() does not drive pages."
    );

    // 3. preflight_batch allows a batch whose EVERY member is a verified native browser sheet element.
    let mut n1 = bound_ctx();
    n1.call_id = 21;
    let mut n2 = bound_ctx();
    n2.call_id = 22;
    let native_ok = engine
        .preflight_batch(&[
            (n1.clone(), AppMethod::Click, json!({"elementRef": refs[5]})),
            (
                n2.clone(),
                AppMethod::TypeText,
                json!({"elementRef": refs[5], "text": "ok"}),
            ),
        ])
        .await;
    assert!(
        native_ok.is_none(),
        "verified native browser dialog batch must pass preflight_batch: {native_ok:?}"
    );
    // And executing the preflighted native member in the batch succeeds.
    engine
        .call(
            n1,
            AppMethod::Click,
            json!({"elementRef": refs[5], "batch": {"index": 0, "size": 2}}),
        )
        .await
        .expect("preflighted native sheet batch member executes cleanly");
    let calls = std::fs::read_to_string(dir.path().join("browser-calls.jsonl")).unwrap();
    assert!(
        calls
            .lines()
            .any(|line| serde_json::from_str::<Value>(line).unwrap()["tool"] == "click")
    );
}
