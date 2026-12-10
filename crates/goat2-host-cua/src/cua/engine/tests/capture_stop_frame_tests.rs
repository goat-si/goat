// A hard stop (emergency stop, screen lock, computer use turned off) signalled while the driver
// captures must drop the frame: the picture may show what the person did after the stop. That
// holds when the stop is reversed before the frame comes back, and the dropped frame must not
// stay reachable through cached_zoom once computer use resumes. The fake driver's
// get_window_state meets the test at two named pipes, so the stop lands between "capture entered"
// and "capture released" without sleeps or polling on either side. The pipe ends run on detached
// threads, so a barrier that never opens fails at its timeout instead of hanging shutdown.
#[cfg(unix)]
#[tokio::test]
async fn hard_stop_signalled_mid_capture_drops_the_frame() {
    fn mkfifo(path: &std::path::Path) {
        let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: c is a valid NUL-terminated path owned for the duration of the call.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "mkfifo {path:?}");
    }
    /// Runs blocking pipe IO on a detached thread (runtime shutdown never waits for it).
    fn detached<T: Send + 'static>(
        work: impl FnOnce() -> T + Send + 'static,
    ) -> tokio::sync::oneshot::Receiver<T> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
        rx
    }
    for mode in [
        "none",
        "emergency",
        "emergency_resume",
        "screen_locked",
        "lock_unlock",
        "disabled",
        "disable_enable",
    ] {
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
            detached(move || std::fs::read_to_string(path))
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
            // The lock callback's state changes without its driver halt: the race under test is a
            // reply already on its way when the lock lands (lock_bumps_the_hard_stop_epoch proves
            // on_session_lock makes these changes).
            "screen_locked" | "lock_unlock" => {
                engine
                    .hard_stop_epoch
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                engine
                    .session_locked
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                if mode == "lock_unlock" {
                    engine
                        .session_locked
                        .store(false, std::sync::atomic::Ordering::SeqCst);
                }
            }
            "disabled" => engine.set_enabled(false),
            "disable_enable" => {
                engine.set_enabled(false);
                engine.set_enabled(true);
            }
            _ => {}
        }
        // Barrier 2: release the capture only after the stop is recorded.
        let path = release.clone();
        tokio::time::timeout(
            Duration::from_secs(20),
            detached(move || std::fs::write(path, "go")),
        )
        .await
        .expect("driver opened the release pipe")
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
            ("lock_unlock" | "disable_enable", Err(error)) => {
                assert_eq!(error.code(), "user_intervened", "mode={mode}");
            }
            (mode, other) => panic!("mode={mode}: frame leaked or wrong outcome: {other:?}"),
        }
        if mode == "none" {
            continue;
        }
        // Computer use comes back; the dropped frame must not be croppable from the driver's cache.
        match mode {
            "emergency" => assert!(engine.resume_from_emergency_stop()),
            "screen_locked" => engine
                .session_locked
                .store(false, std::sync::atomic::Ordering::SeqCst),
            "disabled" => engine.set_enabled(true),
            _ => {}
        }
        let zoom = engine
            .call(
                startup_ctx_from(bound_ctx()),
                AppMethod::Screenshot,
                json!({"cached_zoom": true, "x1": 10, "y1": 10, "x2": 50, "y2": 50}),
            )
            .await
            .expect_err("a refused frame is never served from the cached backing frame");
        assert_eq!(zoom.code(), "screenshot_required", "mode={mode}: {zoom:?}");
    }
}

#[tokio::test]
async fn lock_and_turn_off_bump_the_hard_stop_epoch() {
    let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
    let epoch = || engine.hard_stop_epoch.load(std::sync::atomic::Ordering::SeqCst);
    let start = epoch();
    engine.on_session_lock(true, &[]).await;
    assert!(engine.is_session_locked());
    assert_eq!(epoch(), start + 1, "a lock bumps the epoch");
    engine.on_session_lock(false, &[]).await;
    assert_eq!(epoch(), start + 1, "an unlock does not");
    engine.set_enabled(false);
    assert_eq!(epoch(), start + 2, "a turn-off bumps the epoch");
    engine.set_enabled(true);
    assert_eq!(epoch(), start + 2, "a turn-on does not");
}
