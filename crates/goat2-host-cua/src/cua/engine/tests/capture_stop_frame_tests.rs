// A hard stop (emergency stop, screen lock, computer use turned off) signalled while the driver
// captures must drop the frame: the picture may show what the person did after the stop. The
// fake driver's get_window_state meets the test at two named pipes, so the stop lands between
// "capture entered" and "capture released" without sleeps or polling on either side.
#[cfg(unix)]
#[tokio::test]
async fn hard_stop_signalled_mid_capture_drops_the_frame() {
    fn mkfifo(path: &std::path::Path) {
        let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: c is a valid NUL-terminated path owned for the duration of the call.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "mkfifo {path:?}");
    }
    for mode in ["none", "emergency", "emergency_resume", "screen_locked", "disabled"] {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls.jsonl");
        let entered = dir.path().join("entered.fifo");
        let release = dir.path().join("release.fifo");
        mkfifo(&entered);
        mkfifo(&release);
        let extra = format!(
            r#"
        if not hasattr(log_event, "_overlay_started"):
            log_event._overlay_started = True
            import threading
            def ack_overlay():
                try:
                    ov_fd = overlay_fd()
                    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as ov:
                        for line in ov:
                            item = json.loads(line)
                            if item.get("seq"):
                                os.write(ov_fd, (json.dumps({{"ack": item["seq"], "ok": True}}) + "\n").encode())
                except Exception:
                    pass
            threading.Thread(target=ack_overlay, daemon=True).start()
        if name == "get_window_state":
            with open({entered:?}, "w") as f:
                f.write("entered")
            with open({release:?}, "r") as f:
                f.read()
            result = ok_result({{"pid": 42, "window_id": 7, "window_title": "Doc", "window_bounds": {{"x": 0, "y": 0, "w": 400, "h": 300}}, "screenshot_width": 1, "screenshot_height": 1, "tree_markdown": "", "elements_complete": True, "snapshot_id": "snap-1", "elements": []}}, [{{"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII="}}])
            send({{"jsonrpc": "2.0", "id": req_id, "result": result}})
            handled = True
"#,
            entered = entered.display().to_string(),
            release = release.display().to_string(),
        );
        let bundle_id = "si.goat.goat2.dev.computer-use";
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some(bundle_id),
            &log,
            &extra,
        );
        let exe = write_fake_mcp_executable(dir.path(), "fake-helper-stop", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable: exe,
            bundle_id: bundle_id.to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
        let engine = Arc::new(CuaAppEngine::new(
            Some(DriverLaunch::through(helper, dir.path().join("cua"))),
            None,
            desk,
        ));
        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id":"com.apple.TextEdit", "window_id":7}),
            ),
        )
        .await
        .unwrap();
        // Opened before the capture starts so the driver's write end never waits on a reader.
        let entered_reader = {
            let path = entered.clone();
            tokio::task::spawn_blocking(move || std::fs::read_to_string(path))
        };
        let task_engine = engine.clone();
        let task = tokio::spawn(async move {
            task_engine
                .call(startup_ctx_from(bound_ctx()), AppMethod::Screenshot, json!({}))
                .await
        });
        // Barrier 1: the driver is inside get_window_state (overlay hide confirmed, capture begun).
        let signal = tokio::time::timeout(Duration::from_secs(20), entered_reader)
            .await
            .expect("driver entered capture")
            .unwrap()
            .unwrap();
        assert_eq!(signal, "entered", "mode={mode}");
        match mode {
            "emergency" => engine.pause().emergency_stop(now_ms(), "test"),
            "emergency_resume" => {
                engine.pause().emergency_stop(now_ms(), "test");
                assert!(engine.pause().resume_from_emergency_stop(now_ms()));
            }
            "screen_locked" => engine
                .session_locked
                .store(true, std::sync::atomic::Ordering::Release),
            "disabled" => engine.set_enabled(false),
            _ => {}
        }
        // Barrier 2: release the capture only after the stop is recorded.
        let path = release.clone();
        tokio::task::spawn_blocking(move || std::fs::write(path, "go"))
            .await
            .unwrap()
            .unwrap();
        let result = tokio::time::timeout(Duration::from_secs(20), task)
            .await
            .expect("screenshot call settles")
            .unwrap();
        match (mode, result) {
            ("none", Ok(reply)) => assert!(reply.image.is_some(), "control capture keeps its frame"),
            ("emergency" | "emergency_resume", Err(error)) => {
                assert_eq!(error.code(), "computer_use_emergency_stopped", "mode={mode}");
            }
            ("screen_locked", Err(error)) => assert_eq!(error.code(), "screen_locked"),
            ("disabled", Err(error)) => assert_eq!(error.code(), "computer_use_disabled"),
            (mode, other) => panic!("mode={mode}: frame leaked or wrong outcome: {other:?}"),
        }
    }
}

