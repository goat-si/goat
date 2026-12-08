// An app-modal alert in front of the bound window takes key focus, so the driver refuses input
// to the bound window with `window_not_key` while that window is still on screen. The refusal
// names the alert (the pinned macOS driver lists it at layer 8, in front by z_index) so the caller
// can bind it in one step; the bound window is never retargeted.
#[cfg(unix)]
#[tokio::test]
async fn window_not_key_behind_an_on_screen_modal_names_the_modal_as_candidate() {
    let dir = tempfile::Builder::new()
        .prefix("cua-front-modal-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "invoke_menu":
            send({"jsonrpc":"2.0","id":req_id,"result":err_result({"effect":"refused","code":"window_not_key"},"window 7 is not key")})
            handled = True
        elif name == "list_windows":
            wins = [
                {"window_id": 7, "pid": 42, "title": "Doc", "app_name": "TextEdit", "is_on_screen": True, "layer": 0, "z_index": 1, "bounds": {"x": 0, "y": 0, "width": 1000, "height": 700}},
                {"window_id": 9, "pid": 42, "title": "Directions", "app_name": "TextEdit", "is_on_screen": True, "layer": 0, "z_index": 0, "bounds": {"x": 40, "y": 40, "width": 600, "height": 500}},
                {"window_id": 55, "pid": 42, "title": "", "app_name": "TextEdit", "is_on_screen": True, "layer": 8, "z_index": 2, "bounds": {"x": 300, "y": 200, "width": 420, "height": 180}},
                {"window_id": 61, "pid": 42, "title": "", "app_name": "TextEdit", "is_on_screen": True, "layer": 101, "z_index": 3, "bounds": {"x": 10, "y": 10, "width": 200, "height": 300}},
            ]
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"windows": wins})})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "front-modal-driver", &script);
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
    .expect("bind_app");

    let target_ref = json!({"kind": "app", "id": "t_front_modal", "generation": 1});
    let mut call_ctx = ctx(
        Some(AppBinding {
            pid: 42,
            window_id: 7,
        }),
        Some(target_ref),
    );
    call_ctx.deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let reply = engine
        .call(
            call_ctx,
            AppMethod::InvokeMenu,
            json!({"path": ["File", "New"]}),
        )
        .await
        .expect("window_not_key passes through as a refusal");
    assert_eq!(reply.effect, Effect::NotSent);
    assert_eq!(
        reply.value["refusal"]["refusalCode"],
        json!("window_not_key")
    );
    // The alert in front comes first; the menu (layer 101) is not a window to bind.
    assert_eq!(
        reply.value["refusal"]["candidateWindows"],
        json!([{"windowId": 55, "title": ""}, {"windowId": 9, "title": "Directions"}]),
        "{}",
        reply.value
    );
    let inner = engine.inner.lock().await;
    let bound = inner
        .bound
        .get(&(ThreadId::new("thread-a"), "t_front_modal".to_owned()))
        .expect("bound window exists");
    assert_eq!(
        bound.window_id, 7,
        "a refused input never retargets the binding"
    );
}
