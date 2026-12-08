#[cfg(unix)]
#[tokio::test]
async fn overlay_acting_transitions_to_resting_on_driver_error_and_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let overlay_dir = dir.path().join("overlays");
    std::fs::create_dir_all(&overlay_dir).unwrap();
    let mode_file = dir.path().join("click.mode");
    let click_started = dir.path().join("click.started");
    let click_release = dir.path().join("click.release");
    std::fs::write(&mode_file, "error\n").unwrap();
    let extra = format!(
        r#"
        if not hasattr(log_event, "_overlay_started"):
            log_event._overlay_started = True
            import threading
            def watch_overlay():
                try:
                    per_pid_log = os.path.join({overlay_dir:?}, f"overlay-{{os.getpid()}}.jsonl")
                    ov_fd = overlay_fd()
                    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as ov:
                        for ov_line in ov:
                            with open(per_pid_log, "a") as of:
                                of.write(ov_line)
                                of.flush()
                            try:
                                msg = json.loads(ov_line)
                                seq = msg.get("seq", 0)
                                if seq > 0:
                                    os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                            except Exception:
                                pass
                except Exception:
                    pass
            threading.Thread(target=watch_overlay, daemon=True).start()
        if name == "press_key":
            mode = open({mode_file:?}).read().strip()
            if mode == "error":
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"code": "permission_denied", "effect": "refused"}}, "refused")}})
                handled = True
            elif mode == "hang":
                with open({click_started:?}, "w") as sf:
                    sf.write("started\n")
                    sf.flush()
                # Held until the test releases it (then consumed), so the next hung call is
                # never queued behind this one; bounded at 10 s.
                hang_deadline = time.monotonic() + 10
                while not os.path.exists({click_release:?}) and time.monotonic() < hang_deadline:
                    time.sleep(0.01)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
                if os.path.exists({click_release:?}):
                    os.remove({click_release:?})
                handled = True
"#,
        overlay_dir = overlay_dir.display().to_string(),
        mode_file = mode_file.display().to_string(),
        click_started = click_started.display().to_string(),
        click_release = click_release.display().to_string(),
    );
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        Some(bundle_id),
        &log,
        &extra,
    );
    let exe = write_fake_mcp_executable(dir.path(), "fake-helper-resting", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let launch = DriverLaunch::through(helper, dir.path().join("cua"));
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));

    let _ = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind_app");

    // 1. Driver error path: press_key returns error -> acting must transition to resting.
    let _ = engine
        .call(bound_ctx(), AppMethod::PressKey, json!({"key": "a"}))
        .await
        .expect_err("refused press_key");

    let phases_after_err = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(entries) = std::fs::read_dir(&overlay_dir) {
                for entry in entries.flatten() {
                    let Ok(raw) = std::fs::read_to_string(entry.path()) else {
                        continue;
                    };
                    let phases: Vec<String> = raw
                        .lines()
                        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                        .filter_map(|v| v["command"]["phase"].as_str().map(str::to_owned))
                        .collect();
                    if phases.ends_with(&["acting".to_owned(), "resting".to_owned()]) {
                        return phases;
                    }
                }
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("driver error must transition acting -> resting");
    assert!(phases_after_err.ends_with(&["acting".to_owned(), "resting".to_owned()]));

    // 2. Cancellation path: future dropped mid-call -> OverlayActingGuard::drop sends resting!
    std::fs::write(&mode_file, "hang\n").unwrap();
    let eng_clone = engine.clone();
    let task = tokio::spawn(async move {
        let _ = eng_clone
            .call(bound_ctx(), AppMethod::PressKey, json!({"key": "b"}))
            .await;
    });
    let wait_start = std::time::Instant::now();
    while !click_started.exists() {
        assert!(wait_start.elapsed() < Duration::from_secs(10));
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    task.abort();
    let _ = task.await;

    let phases_after_cancel = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(entries) = std::fs::read_dir(&overlay_dir) {
                for entry in entries.flatten() {
                    let Ok(raw) = std::fs::read_to_string(entry.path()) else {
                        continue;
                    };
                    let phases: Vec<String> = raw
                        .lines()
                        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                        .filter_map(|v| v["command"]["phase"].as_str().map(str::to_owned))
                        .collect();
                    let resting_count = phases.iter().filter(|p| p.as_str() == "resting").count();
                    if resting_count >= 2 {
                        return phases;
                    }
                }
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("cancelled input must transition acting -> resting via drop guard");
    assert_eq!(
        phases_after_cancel.last().map(String::as_str),
        Some("resting"),
        "{phases_after_cancel:?}"
    );

    // 3. Secure input came on while the input was in flight, then the call was cancelled:
    //    the drop guard must hide (secure_input), never redraw the cached resting overlay
    //    over a password field.
    // Release the hung step-2 call and wait (bounded) until the fake consumed the release,
    // so step 3's call is served at once.
    std::fs::remove_file(&click_started).unwrap();
    std::fs::write(&click_release, "go").unwrap();
    let wait_release = std::time::Instant::now();
    while click_release.exists() {
        assert!(
            wait_release.elapsed() < Duration::from_secs(10),
            "fake never consumed the step-2 release"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let eng_clone = engine.clone();
    let task = tokio::spawn(async move {
        let _ = eng_clone
            .call(bound_ctx(), AppMethod::PressKey, json!({"key": "c"}))
            .await;
    });
    let wait_start = std::time::Instant::now();
    while !click_started.exists() {
        assert!(wait_start.elapsed() < Duration::from_secs(10));
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    engine
        .secure_input_override
        .store(true, std::sync::atomic::Ordering::Release);
    task.abort();
    let _ = task.await;
    let after_secure_cancel = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(entries) = std::fs::read_dir(&overlay_dir) {
                for entry in entries.flatten() {
                    let Ok(raw) = std::fs::read_to_string(entry.path()) else {
                        continue;
                    };
                    let commands: Vec<Value> = raw
                        .lines()
                        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                        .map(|v| v["command"].clone())
                        .collect();
                    let Some(third_acting) = commands
                        .iter()
                        .enumerate()
                        .filter(|(_, c)| c["phase"] == "acting")
                        .nth(2)
                        .map(|(i, _)| i)
                    else {
                        continue;
                    };
                    if commands.len() > third_acting + 1 {
                        return commands[third_acting + 1..].to_vec();
                    }
                }
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .expect("cancelled input under secure input must still hide the overlay");
    assert!(
        !after_secure_cancel
            .iter()
            .any(|c| c["op"] == "show" || c["phase"] == "resting"),
        "secure input cancellation resurrected the overlay: {after_secure_cancel:?}"
    );
    assert!(
        after_secure_cancel
            .iter()
            .any(|c| c["op"] == "hide" && c["reason"] == "secure_input"),
        "{after_secure_cancel:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn executable_app_emits_executable_entry_in_capability_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let state_dir = dir.path().join("cua");
    let extra = r#"
        if name == "list_apps":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"apps": [
                {"pid": 42, "name": "MyApp", "executable": "/usr/local/bin/my-app"}
            ]})})
            handled = True
        elif name == "list_windows":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"windows": [
                {"pid": 42, "window_id": 7, "app_name": "MyApp", "title": "Main", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 400, "height": 300}}
            ]})})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "fake-driver-exec-app", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: state_dir.clone(),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    let reply = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"name": "MyApp", "window_id": 7}),
        ),
    )
    .await
    .expect("bind executable app");
    assert_eq!(reply.value["binding"]["windowId"], json!(7));

    let manifest_text = std::fs::read_to_string(state_dir.join("capability-manifest.yaml"))
        .expect("manifest written");
    assert!(
        manifest_text.contains(r#"    - executable: "/usr/local/bin/my-app" # names: []"#),
        "manifest must admit executable path via AdmittedApp::Executable:\n{manifest_text}"
    );
    assert!(
        !manifest_text.contains(r#"bundle_id: "/usr/local/bin/my-app""#),
        "manifest must NOT emit bundle_id for executable path:\n{manifest_text}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn run_end_clears_active_session_and_lease_immediately_and_ignores_person_stop() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let ready = dir.path().join("f1.ready");
    let extra = format!(
        r#"
        if not hasattr(log_event, "_f1_started"):
            log_event._f1_started = True
            import threading
            def watch_overlay():
                try:
                    ov_fd = overlay_fd()
                    with os.fdopen(os.dup(ov_fd), "r", buffering=1) as ov:
                        with open({ready:?}, "w") as rf:
                            rf.write("ready\n")
                            rf.flush()
                        for ov_line in ov:
                            msg = json.loads(ov_line)
                            seq = msg.get("seq", 0)
                            cmd = msg.get("command", {{}})
                            if cmd.get("op") == "barrier_person_stop" and seq > 0:
                                os.write(ov_fd, b'{{"personStop":"person_esc"}}\n')
                                os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                except Exception:
                    pass
            threading.Thread(target=watch_overlay, daemon=True).start()
"#,
        ready = ready.display().to_string(),
    );
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        Some(bundle_id),
        &log,
        &extra,
    );
    let exe = write_fake_mcp_executable(dir.path(), "fake-helper-f1", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let launch = DriverLaunch::through(helper, dir.path().join("cua"));
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    // 1. Bind activates session -> clear_thread_cursors flips active to false immediately.
    let _ = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind_app");
    assert!(engine.cua_activity_state().active);
    let wait_ready = std::time::Instant::now();
    while !ready.exists() {
        assert!(wait_ready.elapsed() < Duration::from_secs(10));
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    AppEngine::clear_thread_cursors(&engine, "thread-a");
    assert!(
        !engine.cua_activity_state().active,
        "run end must clear active session immediately"
    );

    // Routine Esc over fd 3 after run end must be ignored (verified via same-socket ack barrier).
    let outcome = {
        let inner = engine.inner.lock().await;
        let driver = inner.driver.as_ref().expect("cached driver still alive");
        driver
            .send_overlay_and_wait(json!({"op": "barrier_person_stop"}), Duration::from_secs(5))
            .await
    };
    assert_eq!(outcome, OverlayHideOutcome::Confirmed);
    assert!(
        !engine.is_emergency_stopped(),
        "personStop after run end must be ignored"
    );

    // 2. PressKey opens a 60s input lease -> clear_thread_cursors clears BOTH session & lease
    //    so active flips to false immediately (not waiting 60s).
    let _ = engine
        .call(bound_ctx(), AppMethod::PressKey, json!({"key": "a"}))
        .await
        .expect("press_key");
    assert!(engine.cua_activity_state().active);
    assert!(
        engine
            .active_until
            .load(std::sync::atomic::Ordering::Acquire)
            > 0
    );
    AppEngine::clear_thread_cursors(&engine, "thread-a");
    assert!(
        !engine.cua_activity_state().active,
        "run end must immediately clear active lease too"
    );
    assert_eq!(
        engine
            .active_until
            .load(std::sync::atomic::Ordering::Acquire),
        0
    );
}

#[tokio::test(start_paused = true)]
async fn lease_and_session_expiry_automatically_publishes_inactive_activity_state() {
    let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
    let mut rx = engine.watch_cua_activity();
    assert!(!rx.borrow_and_update().active);

    let thread = ThreadId::new("thread-exp");
    engine
        .activity_handle()
        .touch_lease(&thread, now_ms().saturating_add(APP_LEASE_IDLE_MS));
    engine.activity_handle().touch_session(&thread);
    assert!(rx.borrow_and_update().active);

    // Advance Tokio virtual time past APP_LEASE_IDLE_MS with NO further calls:
    // the background expiry timer must automatically publish active == false!
    tokio::time::advance(Duration::from_millis(APP_LEASE_IDLE_MS as u64 + 50)).await;
    tokio::time::timeout(Duration::from_secs(1), rx.changed())
        .await
        .expect("expiry timer must emit CuaActivityState change")
        .expect("watch channel open");
    let after = *rx.borrow_and_update();
    assert!(
        !after.active,
        "activity must flip to inactive after lease/session expiry: {after:?}"
    );
    assert_eq!(
        engine
            .active_until
            .load(std::sync::atomic::Ordering::Acquire),
        0
    );
}

#[tokio::test]
async fn helper_mode_escape_tap_comes_from_helper_and_unlock_never_overwrites_with_host() {
    let dir = tempfile::tempdir().unwrap();
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: dir.path().join("fake-helper"),
        bundle_id: "si.goat.goat2.dev.computer-use".into(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let launch = DriverLaunch::through(helper, dir.path().join("cua"));
    let engine = CuaAppEngine::new(Some(launch), None, Arc::new(Desk::default()));

    // Helper mode starts fail-safe false until the helper itself confirms Input Monitoring.
    assert!(
        !engine.cua_activity_state().escape_tap_available,
        "helper mode must default escape_tap_available to false"
    );

    // Updating from helper's grant probe sets escape_tap_available = true.
    engine.update_escape_tap_available(true);
    assert!(engine.cua_activity_state().escape_tap_available);

    // Updating from helper's grant probe to false keeps it false even after lock/unlock
    // (unlock must NEVER overwrite with the host process's CGPreflightListenEventAccess!).
    engine.update_escape_tap_available(false);
    engine
        .on_session_lock(true, &["screen_locked".to_owned()])
        .await;
    engine
        .on_session_lock(false, &["screen_unlocked".to_owned()])
        .await;
    assert!(
        !engine.cua_activity_state().escape_tap_available,
        "unlock in helper mode must not overwrite helper escape_tap_available with host process TCC"
    );

    // Conversely, if helper confirmed true, unlock preserves true until the next helper probe.
    engine.update_escape_tap_available(true);
    engine
        .on_session_lock(false, &["screen_unlocked".to_owned()])
        .await;
    assert!(engine.cua_activity_state().escape_tap_available);
}

/// A helper engine whose fake helper's hello reports `inputMonitoring` as `input_monitoring`
/// (a Python literal, or None to leave the key out).
#[cfg(unix)]
fn helper_engine_with_hello_input_monitoring(
    dir: &std::path::Path,
    input_monitoring: Option<&str>,
) -> (CuaAppEngine, std::path::PathBuf) {
    let log = dir.join("calls.jsonl");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let mut script =
        fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, Some(bundle_id), &log, "");
    if let Some(value) = input_monitoring {
        let features = "'features':['watch','sessions','overlayAck']";
        assert!(script.contains(features), "fake helper hello changed shape");
        script = script.replacen(
            features,
            &format!("{features},'inputMonitoring':{value}"),
            1,
        );
    }
    let exe = write_fake_mcp_executable(dir, "fake-helper-escape", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(
        Some(DriverLaunch::through(helper, dir.join("cua"))),
        None,
        desk,
    );
    (engine, log)
}

/// NEW-P1-ESC: the helper's hello says whether the helper holds Input Monitoring, i.e. whether
/// its own tap catches a physical Esc while ignoring the driver's synthesized one. Dropping it
/// kept `escapeTapAvailable` false, so the desktop shell registered a bare global Escape that
/// fired the emergency stop on the driver's own Esc key presses.
#[cfg(unix)]
#[tokio::test]
async fn a_started_helper_hello_with_input_monitoring_makes_the_escape_tap_available() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, log) = helper_engine_with_hello_input_monitoring(dir.path(), Some("True"));
    let mut rx = engine.watch_cua_activity();
    assert!(!rx.borrow_and_update().escape_tap_available);

    let _ = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind_app starts the driver through the helper");

    assert!(
        engine.cua_activity_state().escape_tap_available,
        "a helper hello with inputMonitoring:true must make escape_tap_available true"
    );
    assert!(
        rx.borrow_and_update().escape_tap_available,
        "the activity stream the desktop shell reads must carry escapeTapAvailable:true"
    );
    // The driver just started with this grant, so its tap is already in place: no restart.
    assert!(
        !engine
            .restart_driver
            .load(std::sync::atomic::Ordering::SeqCst),
        "the hello of the driver that just started must not arm a driver restart"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_started_helper_hello_without_input_monitoring_keeps_the_escape_fallback() {
    for value in [Some("False"), None] {
        let dir = tempfile::tempdir().unwrap();
        let (engine, log) = helper_engine_with_hello_input_monitoring(dir.path(), value);
        let _ = wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind_app starts the driver through the helper");
        assert!(
            !engine.cua_activity_state().escape_tap_available,
            "hello inputMonitoring {value:?} must leave the desktop Escape fallback on"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn list_windows_with_pid_falls_back_to_unfiltered_listing_when_app_not_admitted() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "list_apps":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"apps": [
                {"pid": 77, "bundle_id": "com.apple.ActivityMonitor", "name": "Activity Monitor"},
                {"pid": 99, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"}
            ]})})
            handled = True
        elif name == "list_windows":
            if "pid" in args:
                # Mirror cua-driver 0.69.0-goat.1 manifest enforcement: pid-scoped list_windows
                # requires the app to be admitted in capability-manifest.yaml.
                manifest_text = ""
                if "--capability-manifest" in sys.argv:
                    idx = sys.argv.index("--capability-manifest")
                    if idx + 1 < len(sys.argv) and os.path.exists(sys.argv[idx + 1]):
                        with open(sys.argv[idx + 1]) as mf:
                            manifest_text = mf.read()
                pid_to_bundle = {77: "com.apple.ActivityMonitor", 99: "com.apple.TextEdit"}
                req_pid = args.get("pid")
                req_bundle = pid_to_bundle.get(req_pid)
                if req_bundle and req_bundle not in manifest_text:
                    send({"jsonrpc": "2.0", "id": req_id, "result": err_result({
                        "status": "refused",
                        "refusal": {
                            "code": "bounded_resource_outside_manifest",
                            "message": f"desktop application pid {req_pid} is outside the capability manifest"
                        }
                    }, f"desktop application pid {req_pid} is outside the capability manifest")})
                    handled = True
                else:
                    send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"windows": [
                        {"pid": 77, "window_id": 701, "title": "Activity Monitor", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 900, "height": 600}}
                    ]})})
                    handled = True
            else:
                send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"windows": [
                    {"pid": 77, "window_id": 701, "title": "Activity Monitor", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 900, "height": 600}},
                    {"pid": 99, "window_id": 901, "title": "Other", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 400, "height": 300}}
                ], "count": 2})})
                handled = True
"#;
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        Some(bundle_id),
        &log,
        extra,
    );
    let exe = write_fake_mcp_executable(dir.path(), "manifest-list-windows", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
    let engine = CuaAppEngine::new(
        Some(DriverLaunch::through(helper, dir.path().join("cua"))),
        None,
        desk,
    );

    // Before com.apple.ActivityMonitor is admitted, list_windows({ pid: 77 }) must succeed
    // by falling back to unfiltered display list_windows({}) and filtering to pid 77.
    let reply = wait_fake_driver_startup(
        &log,
        engine.call(startup_ctx(), AppMethod::ListWindows, json!({"pid": 77})),
    )
    .await
    .expect("list_windows({pid}) must not fail with unsupported for unadmitted app");
    let windows = reply.value["windows"].as_array().expect("windows array");
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0]["pid"], json!(77));
    assert_eq!(windows[0]["window_id"], json!(701));
    assert!(
        !engine.pause().is_paused(),
        "listing windows must not pause engine"
    );

    // Binding with camelCase bundleId/windowId succeeds and admits com.apple.ActivityMonitor.
    let bound = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundleId": "com.apple.ActivityMonitor", "windowId": 701}),
        ),
    )
    .await
    .expect("bind_app with camelCase bundleId/windowId");
    assert_eq!(bound.value["window_id"], json!(701));
    assert!(!engine.pause().is_paused());

    // Now com.apple.ActivityMonitor IS admitted (inner.admitted is non-empty), while pid 99
    // (com.apple.TextEdit) is NOT admitted: list_windows({ pid: 99 }) must fall back cleanly
    // on bounded_resource_outside_manifest without failing with unsupported.
    let reply_other = engine
        .call(ctx(None, None), AppMethod::ListWindows, json!({"pid": 99}))
        .await
        .expect("list_windows({pid}) for second unadmitted app must fall back cleanly");
    let other_windows = reply_other.value["windows"]
        .as_array()
        .expect("other windows array");
    assert_eq!(other_windows.len(), 1);
    assert_eq!(other_windows[0]["pid"], json!(99));
    assert_eq!(other_windows[0]["window_id"], json!(901));
    assert!(!engine.pause().is_paused());
}

#[tokio::test]
async fn monitored_human_event_respects_active_window_and_still_pauses_after_backward_clock_step() {
    let desk = Arc::new(Desk::default());
    let engine = CuaAppEngine::new(None, None, desk);
    let t0 = now_ms();
    engine
        .active_until
        .store(t0 + 60_000, std::sync::atomic::Ordering::Release);

    // Outside the active lease window -> ignored (does not pause).
    assert!(!record_monitored_human_input(
        &engine.pause,
        &engine.cursor_phases,
        &engine.active_cursor_targets,
        &engine.active_until,
        &engine.live_control_state,
        MonitoredHumanEvent {
            now: t0 + 60_001,
            at: t0 + 60_000,
            kind: super::super::input_log::InputKind::Pointer,
        },
    ));
    assert!(!engine.pause().is_paused());

    // Even if the wall clock stepped backward after monitor start (t_step < t0), a genuine
    // post-start event emitted by monotonic PolledKind MUST still pause the engine.
    let t_step = t0 - 2_000;
    assert!(record_monitored_human_input(
        &engine.pause,
        &engine.cursor_phases,
        &engine.active_cursor_targets,
        &engine.active_until,
        &engine.live_control_state,
        MonitoredHumanEvent {
            now: t_step + 100,
            at: t_step + 50,
            kind: super::super::input_log::InputKind::Keyboard,
        },
    ));
    assert!(engine.pause().is_paused());
    assert_eq!(
        engine
            .availability_diagnostic(&ThreadId::new("thread-a"))
            .await
            .reason,
        AppAvailabilityReason::PausedByHumanInput
    );
}

#[cfg(unix)]
#[tokio::test]
async fn screenshot_succeeds_and_sync_caches_when_driver_reports_macos_cursor_overlay_unavailable()
{
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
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
                                os.write(ov_fd, (json.dumps({"ack": item["seq"], "ok": True}) + "\n").encode())
                except Exception:
                    pass
            threading.Thread(target=ack_overlay, daemon=True).start()
        if name in ("set_agent_cursor_theme", "set_agent_cursor_motion", "set_agent_cursor_badge", "set_agent_cursor_enabled"):
            send({"jsonrpc": "2.0", "id": req_id, "result": err_result({
                "status": "refused",
                "refusal": {
                    "code": "facility_unavailable",
                    "facility": "macos_cursor_overlay",
                    "message": "macOS agent cursor overlay is unavailable"
                }
            }, "macOS agent cursor overlay is unavailable")})
            handled = True
        elif name == "get_window_state":
            # Minimal valid 1x1 PNG
            png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
            send({"jsonrpc": "2.0", "id": req_id, "result": {
                "content": [
                    {"type": "text", "text": "window"},
                    {"type": "image", "data": png_b64, "mimeType": "image/png"}
                ],
                "structuredContent": {
                    "pid": 42,
                    "window_id": 7,
                    "window_title": "Doc",
                    "snapshot_id": "snap-1",
                    "window_bounds": {"x": 0, "y": 0, "width": 400, "height": 300},
                    "screenshot_width": 1,
                    "screenshot_height": 1,
                    "tree_markdown": "- [0] AXWindow \"Doc\"",
                    "elements_complete": True
                },
                "isError": False
            }})
            handled = True
"#;
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        Some(bundle_id),
        &log,
        extra,
    );
    let exe = write_fake_mcp_executable(dir.path(), "cursor-overlay-unavail", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
    let engine = CuaAppEngine::new(
        Some(DriverLaunch::through(helper, dir.path().join("cua"))),
        None,
        desk,
    );

    let _bound = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind_app");

    // Take two screenshots back-to-back: both must succeed when overlay facility is unavailable.
    let shot1 = engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("first screenshot must succeed");
    assert!(shot1.image.is_some(), "first screenshot must return image");
    let shot2 = engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("second screenshot must succeed");
    assert!(shot2.image.is_some(), "second screenshot must return image");

    // Verify no redundant restore calls (enabled: true) were issued and sync short-circuited cleanly.
    let events: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let restore_calls: Vec<&Value> = events
        .iter()
        .filter(|e| e["tool"] == "set_agent_cursor_enabled" && e["args"]["enabled"] == json!(true))
        .collect();
    assert!(
        restore_calls.is_empty(),
        "must not attempt cursor restore when macos_cursor_overlay is unavailable: {restore_calls:?}"
    );
}
