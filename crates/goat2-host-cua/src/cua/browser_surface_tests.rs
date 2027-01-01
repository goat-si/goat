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

/// Sends one input to a fresh browser window and says which driver tools ran.
#[cfg(unix)]
async fn browser_input(
    bundle: &str,
    variant: &str,
    observe_args: Value,
    method: AppMethod,
    args: impl FnOnce(&[Value]) -> Value,
) -> Result<Vec<String>, AppError> {
    let (engine, dir, refs) = browser_fixture_config(bundle, variant, observe_args).await;
    engine.call(bound_ctx(), method, args(&refs)).await?;
    let calls = std::fs::read_to_string(dir.path().join("browser-calls.jsonl")).unwrap();
    Ok(calls
        .lines()
        .filter_map(|line| {
            let call: Value = serde_json::from_str(line).unwrap();
            call["tool"].as_str().map(str::to_owned)
        })
        .collect())
}

/// Page content (2), the address bar (3), a sheet's field (5) and the find field (6).
#[cfg(unix)]
#[tokio::test]
async fn browser_pages_and_address_bar_take_every_input() {
    let cases: [(AppMethod, &str, Value); 9] = [
        (AppMethod::Click, "click", json!({"at": 2})),
        (AppMethod::Click, "click", json!({"at": 3})),
        (AppMethod::Scroll, "scroll", json!({"at": 2, "direction": "down"})),
        (AppMethod::SelectText, "select_text", json!({"at": 2, "text": "Content"})),
        (AppMethod::TypeText, "type_text", json!({"at": 2, "text": "a"})),
        (AppMethod::TypeText, "type_text", json!({"at": 3, "text": "example.com"})),
        (AppMethod::SetValue, "set_value", json!({"at": 3, "value": "example.com"})),
        (AppMethod::PressKey, "press_key", json!({"at": 3, "key": "Return"})),
        (AppMethod::Click, "click", json!({"at": 5})),
    ];
    for (method, tool, mut args) in cases {
        let label = format!("{tool} {args}");
        let calls = browser_input("com.google.Chrome", "whole", json!({}), method, |refs| {
            let at = args["at"].as_u64().unwrap() as usize;
            args.as_object_mut().unwrap().remove("at");
            args["elementRef"] = refs[at].clone();
            args
        })
        .await
        .unwrap_or_else(|error| panic!("{label}: {error:?}"));
        assert!(calls.iter().any(|call| call == tool), "{label}: {calls:?}");
    }
}

/// Only macOS drags between two elements. A browser answers as any other app does on this OS.
#[cfg(unix)]
#[tokio::test]
async fn browser_page_drags_are_treated_as_any_apps() {
    for (from, to) in [(5, 2), (2, 5)] {
        let mut answers = Vec::new();
        for bundle in ["com.google.Chrome", "com.apple.TextEdit"] {
            let sent = browser_input(bundle, "whole", json!({}), AppMethod::Drag, |refs| {
                json!({"fromEnd": {"elementRef": refs[from]}, "toEnd": {"elementRef": refs[to]}})
            })
            .await;
            answers.push(
                sent.map(|calls| calls.iter().any(|call| call == "drag"))
                    .map_err(|error| (error.code(), error.message())),
            );
        }
        assert_eq!(answers[0], answers[1], "{from} to {to}");
    }
}

/// Every browser, and the apps browsers install for one site.
#[cfg(unix)]
#[tokio::test]
async fn browsers_and_installed_web_apps_bind_and_take_page_clicks() {
    for bundle in [
        "com.microsoft.edgemac",
        "com.apple.Safari",
        "org.mozilla.firefox",
        "com.apple.Safari.WebApp.ABC",
        "com.kagi.kagimacOS.WebApp.1",
        "com.google.Chrome.app.abcdefghijklmnop",
        "com.microsoft.edgemac.app.abcdef",
    ] {
        let calls = browser_input(bundle, "whole", json!({}), AppMethod::Click, |refs| {
            json!({"elementRef": refs[2]})
        })
        .await
        .unwrap_or_else(|error| panic!("{bundle}: {error:?}"));
        assert!(calls.iter().any(|call| call == "click"), "{bundle}: {calls:?}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn browser_keys_and_text_go_to_the_focused_page_field() {
    for (method, tool, args) in [
        (AppMethod::TypeText, "type_text", json!({"text": "a"})),
        (AppMethod::PressKey, "press_key", json!({"key": "a"})),
    ] {
        let calls = browser_input("com.google.Chrome", "focus_web", json!({}), method, |_| args)
            .await
            .unwrap_or_else(|error| panic!("{tool}: {error:?}"));
        assert!(calls.iter().any(|call| call == tool), "{calls:?}");
    }
}

/// A read that is cut, filtered or out of order no longer keeps its elements from input.
#[cfg(unix)]
#[tokio::test]
async fn browser_partial_reads_allow_input() {
    for (variant, observe) in [
        ("degraded", json!({})),
        ("incomplete", json!({})),
        ("filtered", json!({"mode": "query", "query": {"name": "Find"}})),
    ] {
        let calls = browser_input("com.google.Chrome", variant, observe, AppMethod::Click, |refs| {
            json!({"elementRef": refs[6]})
        })
        .await
        .unwrap_or_else(|error| panic!("{variant}: {error:?}"));
        assert!(calls.iter().any(|call| call == "click"), "{variant}: {calls:?}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn browser_groups_may_mix_page_and_native_elements() {
    let (engine, dir, refs) = browser_fixture("com.google.Chrome").await;
    let mut calls = Vec::new();
    for (call_id, at) in [(11, 5), (12, 2)] {
        let mut ctx = bound_ctx();
        ctx.call_id = call_id;
        calls.push((ctx, AppMethod::Click, json!({"elementRef": refs[at]})));
    }
    let refused = engine.preflight_batch(&calls).await;
    assert!(refused.is_none(), "{refused:?}");
    for (index, (ctx, method, mut args)) in calls.into_iter().enumerate() {
        args["batch"] = json!({"index": index, "size": 2});
        engine
            .call(ctx, method, args)
            .await
            .unwrap_or_else(|error| panic!("member {index}: {error:?}"));
    }
    let log = std::fs::read_to_string(dir.path().join("browser-calls.jsonl")).unwrap();
    let clicks = log
        .lines()
        .filter(|line| serde_json::from_str::<Value>(line).unwrap()["tool"] == "click")
        .count();
    assert_eq!(clicks, 2);
}

/// A page can move the focus after any key, so only an ordinary app's keys go out as one driver call.
#[cfg(unix)]
#[tokio::test]
async fn browser_keys_are_never_combined_into_one_call() {
    for (bundle, combined) in [("com.google.Chrome", false), ("com.apple.TextEdit", true)] {
        let (engine, _dir, _) = browser_fixture(bundle).await;
        let calls: Vec<_> = [11, 12]
            .into_iter()
            .map(|call_id| {
                let mut ctx = bound_ctx();
                ctx.call_id = call_id;
                (ctx, json!({"key": "a"}))
            })
            .collect();
        let answer = engine.call_press_key_batch(&calls).await;
        assert_eq!(answer.is_some(), combined, "{bundle}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn browser_hover_element_and_coordinates_are_refused() {
    let (engine, dir, refs) = browser_fixture("com.google.Chrome").await;
    let err = engine
        .call(
            bound_ctx(),
            AppMethod::Hover,
            json!({"elementRef":refs[5],"x":200,"y":200}),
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
#[tokio::test]
async fn browser_diff_read_is_whole_and_allows_native_input() {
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
    engine
        .call(bound_ctx(), AppMethod::Click, json!({"elementRef":element}))
        .await
        .expect("a whole read verifies the field");
    let calls = std::fs::read_to_string(dir.path().join("browser-calls.jsonl")).unwrap();
    assert!(
        !calls
            .lines()
            .any(|line| serde_json::from_str::<Value>(line).unwrap()["args"]["since"].is_string())
    );
}
