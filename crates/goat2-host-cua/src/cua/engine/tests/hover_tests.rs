// app.hover through the engine: a window move_cursor whose driver reply says whether the app saw
// the hover (goat-cu 0.73.1-goat.9 `hover_delivered`).

#[cfg(unix)]
async fn hover_fixture(delivered: &str) -> (CuaAppEngine, tempfile::TempDir, Value) {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("hover-calls.jsonl");
    let extra = format!(
        r#"
        if name == "list_apps":
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"apps":[{{"pid":42,"name":"Notes","bundle_id":"com.example.Notes"}}]}})}})
            handled = True
        elif name == "get_window_state":
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"pid":42,"window_id":7,"window_title":"Notes","window_bounds":{{"x":0,"y":0,"width":400,"height":300}},"tree_markdown":"- [0] AXWindow \"Notes\"\n  - [1] AXRow \"Groceries\"","elements_complete":True,"snapshot_id":"snap-1","elements":[{{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Notes","frame":{{"x":0,"y":0,"w":400,"h":300}}}},{{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXRow","label":"Groceries","frame":{{"x":20,"y":40,"w":200,"h":20}}}}]}})}})
            handled = True
        elif name == "move_cursor":
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"scope":"window","window_id":7,"hover_delivered":{delivered},"hover_route":"ax_alternate_ui","effect":"confirmed"}})}})
            handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "hover-driver", &script);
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
            json!({"bundle_id":"com.example.Notes","window_id":7}),
        ),
    )
    .await
    .expect("bind");
    let observed = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    let row = observed.value["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["index"] == 1)
        .map(|e| e["ref"].clone())
        .expect("row ref");
    (engine, dir, row)
}

#[cfg(unix)]
fn hover_calls(dir: &tempfile::TempDir) -> Vec<Value> {
    std::fs::read_to_string(dir.path().join("hover-calls.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|call| call["tool"] == "move_cursor")
        .collect()
}

#[cfg(unix)]
#[tokio::test]
async fn app_hover_reports_the_route_when_the_driver_delivered_it() {
    let (engine, dir, row) = hover_fixture("True").await;
    let reply = engine
        .call(bound_ctx(), AppMethod::Hover, json!({"elementRef": row}))
        .await
        .expect("hover");
    assert_eq!(reply.effect, Effect::Started, "{}", reply.value);
    assert_eq!(reply.value["result"]["hovered"], true);
    assert_eq!(reply.value["result"]["hoverRoute"], "ax_alternate_ui");
    let calls = hover_calls(&dir);
    assert_eq!(calls.len(), 1, "one window move_cursor");
    // A window move: never the person's pointer (no desktop scope).
    assert_ne!(calls[0]["args"]["scope"], "desktop");
    assert_ne!(calls[0]["args"]["target"]["kind"], "desktop");
}

#[cfg(unix)]
#[tokio::test]
async fn app_hover_the_app_did_not_see_is_a_not_sent_refusal() {
    let (engine, dir, row) = hover_fixture("False").await;
    let reply = engine
        .call(bound_ctx(), AppMethod::Hover, json!({"elementRef": row}))
        .await
        .expect("refusal is a reply");
    assert_eq!(reply.effect, Effect::NotSent);
    assert_eq!(reply.value["category"], "refused");
    assert_eq!(reply.value["refusal"]["refusalCode"], "hover_not_delivered");
    assert_eq!(reply.value["refusal"]["nothingSent"], true);
    assert_eq!(hover_calls(&dir).len(), 1);
}
