// The optional driver answers end to end, against a driver that advertises them.

#[cfg(unix)]
#[tokio::test]
async fn shared_frames_and_tree_differences_arrive_as_ordinary_answers() {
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
        import base64, hashlib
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
            state = {{"pid":42,"window_id":7,"elements_complete":True}}
            if args.get("since_snapshot_id") == "s1":
                sha = hashlib.sha256(b"a\nx\0" + b'[{{"element_index":0}}]').hexdigest()
                state.update({{"snapshot_id":"s2","ax_dsl_diff":{{"since":"s1","sha256":sha,"lines":[{{"at":1,"remove":1,"insert":["x"]}}],"elements":[]}}}})
            else:
                state.update({{"snapshot_id":"s1","tree_markdown":"a\nb","elements":[{{"element_index":0}}]}})
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result(state)}})
            handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra)
        .replace(
            r#""embedded": True,"#,
            r#""embedded": True, "capabilities": ["shm_ring_8mib/1", "ax_dsl_diff/1"],"#,
        )
        .replace(
            r#""since": {"type": "string"},"#,
            r#""since": {"type": "string"}, "since_snapshot_id": {"type": "string"}, "ax_dsl_diff": {"type": "boolean"},"#,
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
    let tree = json!({"pid": 42, "window_id": 7, "include_accessibility_tree": true, "include_screenshot": false});
    for expected in ["a\nb", "a\nx"] {
        let reply = read(tree.clone()).await;
        assert_eq!(reply.envelope["result"]["structuredContent"]["tree_markdown"], expected);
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
