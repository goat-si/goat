#[cfg(target_os = "macos")]
async fn browser_fixture(bundle: &str) -> (CuaAppEngine, tempfile::TempDir, Vec<Value>) {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("browser-calls.jsonl");
    let extra = format!(
        r#"
        if name == "list_apps":
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"apps":[{{"pid":42,"name":"Browser","bundle_id":{bundle:?}}}]}})}})
            handled = True
        elif name == "get_window_state":
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"pid":42,"window_id":7,"window_title":"Browser","window_bounds":{{"x":0,"y":0,"w":400,"h":300}},"tree_markdown":"- [0] AXWindow \"Browser\"\n  - [1] AXWebArea\n    - [2] AXTextArea \"Content\"\n  - [3] AXTextField \"Address and search bar\"\n  - [4] AXSheet\n    - [5] AXButton \"OK\"","elements_complete":True,"snapshot_id":"snap-1","elements":[{{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Browser"}},{{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXWebArea"}},{{"element_index":2,"element_token":"t2","parent_index":1,"role":"AXTextArea","label":"Content"}},{{"element_index":3,"element_token":"t3","parent_index":0,"role":"AXTextField","label":"Address and search bar"}},{{"element_index":4,"element_token":"t4","parent_index":0,"role":"AXSheet"}},{{"element_index":5,"element_token":"t5","parent_index":4,"role":"AXButton","label":"OK"}}]}})}})
            handled = True
"#
    );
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
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    let rows = observed.value["elements"].as_array().unwrap();
    let refs = (0..6)
        .map(|index| rows.iter().find(|e| e["index"] == index).expect("element")["ref"].clone())
        .collect();
    (engine, dir, refs)
}

#[cfg(target_os = "macos")]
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

#[cfg(target_os = "macos")]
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
#[cfg(target_os = "macos")]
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
#[cfg(target_os = "macos")]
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
#[cfg(target_os = "macos")]
#[tokio::test]
async fn browser_drag_web_endpoint_is_refused_before_driver() {
    browser_refused(
        AppMethod::Drag,
        json!("drag"),
        "That element is web content in a browser; screen.app() does not drive pages.",
        "drag",
    )
    .await;
    browser_refused(AppMethod::Drag, json!("drag_from"), "That element is web content in a browser; screen.app() does not drive pages.", "drag").await;
}
#[cfg(target_os = "macos")]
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
#[cfg(target_os = "macos")]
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
    assert_eq!(error.message(), "GOAT could not tell whether this browser element is part of a web page. Observe a browser dialog again before acting on it.");
    assert_eq!(error.next_step(), Some("Use screen.tab() or screen.openTab({ url }) to navigate and interact with web pages over CDP."));
    let calls = std::fs::read_to_string(dir.path().join("browser-calls.jsonl")).unwrap();
    assert!(
        !calls
            .lines()
            .any(|line| serde_json::from_str::<Value>(line).unwrap()["tool"] == "press_key")
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn browser_group_refuses_each_member_before_driver() {
    let (engine, dir, refs) = browser_fixture("com.google.Chrome").await;
    for (index, element) in [(0, &refs[5]), (1, &refs[2])] {
        let error = engine.call(bound_ctx(), AppMethod::Click, json!({"elementRef":element,"batch":{"index":index,"size":2}})).await.expect_err("group refused");
        assert_eq!(error.code(), "browser_surface_required");
        assert!(error.nothing_sent());
    }
    let calls = std::fs::read_to_string(dir.path().join("browser-calls.jsonl")).unwrap();
    assert!(!calls.lines().any(|line| serde_json::from_str::<Value>(line).unwrap()["tool"] == "click"));
}
