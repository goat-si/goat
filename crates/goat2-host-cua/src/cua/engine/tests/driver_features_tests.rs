// The optional driver answers end to end, against a driver that advertises them.

#[cfg(unix)]
#[tokio::test]
async fn shared_frames_and_tree_differences_arrive_checked() {
    let dir = tempfile::Builder::new().prefix("cua-features-").tempdir_in("/tmp").unwrap();
    let state_dir = dir.path().join("cua");
    goat2_engine_api::private_fs::create_private_dir_all(&state_dir).unwrap();
    let mut picture = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x04\x00\x00\x00\x04".to_vec();
    picture.extend_from_slice(b"shared");
    crate::cua::live_frames::shm_ring::write_test_ring(&state_dir, 4, &picture);
    let len = picture.len();
    let log = dir.path().join("calls.jsonl");
    let extra = format!(
        r#"
        import base64
        if name == "get_window_state" and args.get("include_screenshot"):
            state = {{"pid":42,"window_id":7,"snapshot_id":"p"}}
            content = [{{"type":"text","text":"ok"}}]
            if args.get("frame_transport") == "shm":
                state["shm_frame"] = {{"slot":1,"generation":args.get("window_id") - 3,"len":{len},"mime_type":"image/png"}}
            else:
                png = b"\x89PNG\r\n\x1a\n" + b"\x00\x00\x00\rIHDR" + (4).to_bytes(4,"big") * 2 + b"socket"
                content.append({{"type":"image","mimeType":"image/png","data":base64.b64encode(png).decode()}})
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result(state, content)}})
            handled = True
        elif name == "get_window_state":
            state = {{"pid":42,"window_id":7,"elements_complete":True,"snapshot_id":"s2","tree_markdown":"- [0] frame\n  - [1] button \"Go\"\n","elements":[]}}
            if "diff_from_snapshot_id" in args:
                state["diff_base_snapshot_id"] = args["diff_from_snapshot_id"]
                state["diff"] = {{"base_snapshot_id":args["diff_from_snapshot_id"],"snapshot_id":"s2","chain_depth":1,"unchanged_count":1,"rendered":"~","ops":[{{"op":"update","depth":1,"line":"- [1] button \"" + ("Go" if args["diff_from_snapshot_id"] == "s1" else "Stop") + "\"","ref_id":1}}]}}
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result(state)}})
            handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra)
        .replace(
            r#""embedded": True,"#,
            r#""embedded": True, "capabilities": ["shm_ring_8mib/1"],"#,
        )
        .replace(
            r#""since": {"type": "string"},"#,
            r#""since": {"type": "string"}, "diff_from_snapshot_id": {"type": "string"},"#,
        );
    let executable = write_fake_mcp_executable(dir.path(), "features-driver", &script);
    let launch = DriverLaunch { executable, state_dir, helper: None };
    let driver = CuaDriver::start_with_transport(
        &launch,
        DriverTransport::EmbeddedDaemon,
        &capability_manifest(&[], None),
        DriverCallbacks::default(),
        &[],
    )
    .await
    .expect("driver");
    let caps = driver.probe_capabilities().await;
    assert!(caps.shm_frame_ring_8mib && caps.ax_dsl_diff && !caps.two_lane_daemon);

    let read = async |args: Value| {
        driver
            .call_envelope("get_window_state", args, tokio::time::Instant::now() + Duration::from_secs(20))
            .await
    };
    // A difference that fits its tree arrives, one that does not is taken out. The tree is there both times.
    for (base, fits) in [("s1", true), ("s0", false)] {
        let reply = read(json!({"pid": 42, "window_id": 7, "include_screenshot": false, "diff_from_snapshot_id": base})).await;
        let state = &reply.envelope["result"]["structuredContent"];
        assert_eq!(state["diff"].is_object(), fits);
        assert_eq!(state["diff_fallback_reason"].as_str(), (!fits).then_some("unverified"));
        assert!(state["tree_markdown"].as_str().unwrap().contains("Go"));
    }
    let shot = |window: u64| json!({"pid": 42, "window_id": window, "include_accessibility_tree": false, "include_screenshot": true});
    let bytes = |reply: &crate::cua::driver::EnvelopeReply| {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.decode(&reply.images[0].data_base64).unwrap()
    };
    // Window 7 names the frame's generation, window 8 another one, which switches to the socket for good.
    assert!(bytes(&read(shot(7)).await).ends_with(b"shared"));
    assert!(bytes(&read(shot(8)).await).ends_with(b"socket"));
    assert!(bytes(&read(shot(7)).await).ends_with(b"socket"));
    assert!(!driver.probe_capabilities().await.shm_frame_ring_8mib);
    driver.shutdown().await;
}

/// An older driver refuses a request with a key it does not know, so it never gets one.
#[cfg(unix)]
#[tokio::test]
async fn a_driver_without_tree_differences_still_gets_the_read() {
    let dir = tempfile::Builder::new().prefix("cua-nodiff-").tempdir_in("/tmp").unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "get_window_state":
            if "diff_from_snapshot_id" in args:
                send({"jsonrpc":"2.0","id":req_id,"result":err_result({"code":"invalid_arguments"},"unknown field")})
            else:
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"pid":42,"window_id":7,"snapshot_id":"s2","tree_markdown":"- [0] frame"})})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let executable = write_fake_mcp_executable(dir.path(), "nodiff-driver", &script);
    let launch = DriverLaunch { executable, state_dir: dir.path().join("cua"), helper: None };
    let driver = CuaDriver::start_with_transport(
        &launch,
        DriverTransport::EmbeddedDaemon,
        &capability_manifest(&[], None),
        DriverCallbacks::default(),
        &[],
    )
    .await
    .expect("driver");
    let request = json!({"pid": 42, "window_id": 7, "diff_from_snapshot_id": "s1"});
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let reply = driver.call_envelope("get_window_state", request, deadline).await;
    let state = &reply.envelope["result"]["structuredContent"];
    assert_eq!(state["tree_markdown"], "- [0] frame", "{state}");
    assert_eq!(state["diff_fallback_reason"], "unsupported_driver");
    driver.shutdown().await;
}

/// What the driver the host pins really offers. Runs when GOAT2_CUA_DRIVER names one, for example the path
/// scripts/fetch-cua-driver.sh prints.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_released_driver_offers_differences_and_neither_lane_nor_ring() {
    let Some(executable) = std::env::var_os("GOAT2_CUA_DRIVER").map(std::path::PathBuf::from) else {
        eprintln!("NOT RUN: GOAT2_CUA_DRIVER names no driver");
        return;
    };
    let dir = tempfile::Builder::new().prefix("cua-real-").tempdir_in("/tmp").unwrap();
    let state_dir = dir.path().join("cua");
    goat2_engine_api::private_fs::create_private_dir_all(&state_dir).unwrap();
    let launch = DriverLaunch { executable, state_dir: state_dir.clone(), helper: None };
    let driver = CuaDriver::start_with_transport(
        &launch,
        DriverTransport::EmbeddedDaemon,
        &capability_manifest(&[], None),
        DriverCallbacks::default(),
        &[],
    )
    .await
    .expect("driver");
    let caps = driver.probe_capabilities().await;
    assert!(caps.ax_dsl_diff && !caps.two_lane_daemon && !caps.shm_frame_ring_8mib, "{caps:?}");
    assert!(!state_dir.join(crate::cua::live_frames::shm_ring::RING_FILE).exists());
    driver.shutdown().await;
}
