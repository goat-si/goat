// PR-074: the availability reported beside a finished screen.run cell never waits on a
// permission check that has not answered; app calls keep the full readiness wait.

/// A helper launch whose check is held in its slot: started, never answering.
#[cfg(target_os = "macos")]
async fn engine_with_a_stuck_check() -> (
    tempfile::TempDir,
    CuaAppEngine,
    tokio::sync::oneshot::Sender<()>,
) {
    let dir = tempfile::tempdir().unwrap();
    let helper_app = crate::cua::driver::HelperApp {
        app: dir.path().join("Never Started.app"),
        executable: dir.path().join("never-started"),
        bundle_id: "si.goat.goat2.dev.computer-use".into(),
        source: crate::cua::helper::HelperSource::Bundled,
    };
    let launch = DriverLaunch::through(helper_app, dir.path().join("probe"));
    let held = crate::cua::status::hold_driver_check(&launch).await;
    let engine = CuaAppEngine::new(Some(launch.clone()), Some(launch), Arc::new(Desk::default()));
    (dir, engine, held)
}

// The Linux session gate answers first on a runner without a display, before any check.
#[cfg(target_os = "macos")]
#[tokio::test(start_paused = true)]
async fn the_availability_snapshot_never_waits_on_a_stuck_permission_check() {
    let (_dir, engine, _held) = engine_with_a_stuck_check().await;
    let thread = ThreadId::new("thread-a");
    let asked = tokio::time::Instant::now();
    let diag = engine.availability_snapshot(&thread).await;
    assert_eq!(
        asked.elapsed(),
        Duration::ZERO,
        "the snapshot waited on the stuck check: {diag:?}"
    );
    assert!(!diag.available, "a check that has not answered never grants: {diag:?}");
    assert_eq!(diag.code, "computer_use_permission_pending");
    assert!(
        engine.ready.lock().unwrap().is_none(),
        "a pending check is never cached as an answer"
    );
}

/// App calls still wait for the whole check: past its hard deadline a stuck check reads as an
/// unreachable helper, never as granted.
#[cfg(target_os = "macos")]
#[tokio::test(start_paused = true)]
async fn readiness_for_an_app_call_still_waits_for_the_whole_check() {
    let (_dir, engine, _held) = engine_with_a_stuck_check().await;
    let asked = tokio::time::Instant::now();
    let readiness = engine.readiness(&ThreadId::new("thread-a")).await;
    assert!(
        asked.elapsed() >= Duration::from_secs(20),
        "readiness gave up before the check's hard deadline: {:?}",
        asked.elapsed()
    );
    assert_eq!(
        readiness,
        AppReadiness::NotReady {
            code: "computer_use_helper_unreachable",
            next_step: "Helper did not answer. Quit and reopen GOAT 2, then check again.",
        }
    );
}

/// PR-074 review P1: what the snapshot took from a check that answered after its caller left
/// is never cached as an app action's readiness (an app call checks again).
#[cfg(target_os = "macos")]
#[tokio::test(start_paused = true)]
async fn a_snapshot_answer_is_never_cached_for_app_calls() {
    let (dir, engine, held) = engine_with_a_stuck_check().await;
    held.send(()).expect("release the held check");
    let launch = DriverLaunch::through(
        crate::cua::driver::HelperApp {
            app: dir.path().join("Never Started.app"),
            executable: dir.path().join("never-started"),
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            source: crate::cua::helper::HelperSource::Bundled,
        },
        dir.path().join("probe"),
    );
    crate::cua::status::settle_driver_check(&launch).await;
    let diag = engine.availability_snapshot(&ThreadId::new("thread-a")).await;
    assert_ne!(
        diag.code, "computer_use_permission_pending",
        "the snapshot took the recorded answer: {diag:?}"
    );
    assert!(
        engine.ready.lock().unwrap().is_none(),
        "a snapshot answer was cached as app readiness: {diag:?}"
    );
}

#[cfg(windows)]
#[tokio::test]
async fn windows_restart_failed_probe_is_not_reused_by_the_next_full_check() {
    let dir = tempfile::tempdir().unwrap();
    // The driver probe runs and fails first, but a Windows preflight blocker wins the reported
    // code (#6201) and a missing cua-driver-uia.exe is one. With the helper beside the missing
    // driver, the failed probe is the answer this test checks.
    std::fs::write(dir.path().join("cua-driver-uia.exe"), b"").unwrap();
    let launch = DriverLaunch {
        executable: dir.path().join("missing-driver.exe"),
        state_dir: dir.path().join("probe"),
        helper: None,
    };
    let engine = CuaAppEngine::new(Some(launch.clone()), Some(launch), Arc::new(Desk::default()));
    let result = engine
        .readiness_waiting(crate::cua::status::ProbeWait::Full)
        .await;
    assert!(matches!(
        result,
        AppReadiness::NotReady {
            code: "computer_use_unavailable",
            ..
        }
    ));
    assert!(engine.ready.lock().unwrap().is_none());
}

// A separate process keeps the session variables private to this test, even under parallel cargo test.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn linux_display_replacement_fences_the_live_driver_even_within_one_cell() {
    use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt, net::UnixListener};
    const CHILD: &str = "LINUX_DISPLAY_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        goat2_engine_api::process::scrub_host_runtime_env(&mut command);
        let path = std::env::var_os("PATH").unwrap();
        let path = std::env::join_paths(
            std::iter::once(dir.path().to_owned()).chain(std::env::split_paths(&path)),
        )
        .unwrap();
        command.env_clear()
            .env("PATH", path)
            .env("HOME", dir.path())
            .env("GOAT2_DATA_DIR", dir.path().join("data"))
            .env("GOAT2_HOST_PORT", "0")
            .env("XDG_RUNTIME_DIR", dir.path())
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/unused")
            .env("UNRELATED_TEST_BYTES", std::ffi::OsStr::from_bytes(b"\xff"))
            .env(CHILD, "1")
            .args(["--exact", "cua::engine::tests::linux_display_replacement_fences_the_live_driver_even_within_one_cell"]);
        let result = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
            .unwrap()
            .wait()
            .unwrap();
        assert!(result.success());
        assert!(dir.path().join("checked").exists());
        return;
    }

    let dir = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap());
    let selection = dir.join("selection");
    std::fs::write(&selection, "WAYLAND_DISPLAY=wayland-test\n").unwrap();
    write_fake_mcp_executable(&dir, "systemctl", "#!/bin/sh\ncat \"$HOME/selection\"\n");
    let socket = dir.join("wayland-test");
    let mut server = UnixListener::bind(&socket).unwrap();
    let log = dir.join("calls.jsonl");
    let script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        None,
        &log,
        r#"
        if name == "list_apps":
            log_event({"selected_test_display": os.environ.get("WAYLAND_DISPLAY") == "wayland-test"})
        if name == "check_permissions":
            if os.environ.get("DISPLAY") == "localhost:10":
                with open(os.path.join(os.environ["HOME"], "selection"), "w") as selection:
                    selection.write("WAYLAND_DISPLAY=other\nCUA_DRIVER_RS_ENABLE_WAYLAND=1\n")
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"wayland": True, "wayland_enabled": True, "x11": False, "atspi": True})})
            handled = True
"#,
    );
    let exe = write_fake_mcp_executable(&dir, "display-driver", &script);
    let launch = |name: &str| DriverLaunch {
        executable: exe.clone(),
        state_dir: dir.join(name),
        helper: None,
    };
    #[derive(Default)]
    struct OnAudit(std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>);
    #[async_trait]
    impl ApprovalDesk for OnAudit {
        fn audit(&self, _: &crate::cua::audit_log::Record) -> std::io::Result<()> {
            let action = self.0.lock().unwrap().take();
            if let Some(run) = action {
                run();
            }
            Ok(())
        }
        async fn ask(&self, _: &ThreadId, _: &RunId, _: &str) -> Result<(), ()> {
            Ok(())
        }
        async fn answer(&self, _: &ThreadId, _: &RunId, _: &str) -> Option<AppAnswer> {
            Some(AppAnswer::AlwaysAllow)
        }
    }
    let desk = Arc::new(OnAudit::default());
    let engine = Arc::new(CuaAppEngine::new(
        Some(launch("active")),
        Some(launch("probe")),
        desk.clone(),
    ));
    let thread = ThreadId::new("display");
    let call = || engine.call(startup_ctx(), AppMethod::ListApps, json!({}));
    // The mixed-session driver denies X, then the service manager selects a native
    // compositor. Its new selection must not reinterpret the first driver's denial.
    let _other = UnixListener::bind(dir.join("other")).unwrap();
    std::fs::write(
        &selection,
        "DISPLAY=localhost:10\nWAYLAND_DISPLAY=wayland-test\n",
    )
    .unwrap();
    assert!(matches!(
        engine.readiness(&thread).await,
        AppReadiness::NotReady {
            code: "display_unavailable",
            ..
        }
    ));
    assert!(
        std::fs::read_to_string(&selection)
            .unwrap()
            .contains("other")
    );
    std::fs::write(&selection, "WAYLAND_DISPLAY=wayland-test\n").unwrap();
    assert_eq!(engine.readiness(&thread).await, AppReadiness::Ready);
    // systemd now points at another live session. The admitted driver must stay on the first.
    std::fs::write(&selection, "WAYLAND_DISPLAY=other\n").unwrap();
    wait_fake_driver_startup(&log, call()).await.unwrap();
    assert!(std::fs::read_to_string(&log).unwrap().lines().any(|line| {
        serde_json::from_str::<Value>(line).unwrap()["selected_test_display"] == true
    }));
    std::fs::write(&selection, "WAYLAND_DISPLAY=wayland-test\n").unwrap();
    let mut pid = respawn_cap_live_pid(&*engine.inner.lock().await);
    for same_cell in [false, true] {
        // Rebind without an intervening failed readiness check. Keep the old inode alive.
        std::fs::remove_file(&socket).unwrap();
        let next = UnixListener::bind(&socket).unwrap();
        drop(server);
        server = next;
        if same_cell {
            let before = std::fs::read(&log).unwrap();
            let error = call().await.unwrap_err();
            assert_eq!(error.code(), "display_unavailable");
            assert_eq!(error.effect(), Effect::NotSent);
            assert_eq!(call().await.unwrap_err().code(), "display_unavailable");
            let keys = [
                (bound_ctx(), json!({"key":"a"})),
                (bound_ctx(), json!({"key":"b"})),
            ];
            let batch = keys
                .clone()
                .map(|(ctx, args)| (ctx, AppMethod::PressKey, args));
            let refused = engine.preflight_batch(&batch).await.unwrap();
            assert_eq!(refused.len(), 2);
            assert!(
                refused
                    .iter()
                    .all(|(_, e)| e.code() == "display_unavailable")
            );
            assert!(engine.call_press_key_batch(&keys).await.is_none());
            assert_eq!(std::fs::read(&log).unwrap(), before);
        }
        assert_eq!(engine.readiness(&thread).await, AppReadiness::Ready);
        wait_fake_driver_startup(&log, call()).await.unwrap();
        let fresh = respawn_cap_live_pid(&*engine.inner.lock().await);
        assert_ne!(pid, fresh, "the old driver must be fenced before reuse");
        pid = fresh;
    }
    drop(server);
    assert!(matches!(
        engine.readiness(&thread).await,
        AppReadiness::NotReady {
            code: "display_unavailable",
            ..
        }
    ));
    assert!(engine.ready.lock().unwrap().is_none());
    std::fs::remove_file(&socket).unwrap();
    let restored = UnixListener::bind(&socket).unwrap();
    assert_eq!(engine.readiness(&thread).await, AppReadiness::Ready);
    wait_fake_driver_startup(&log, call()).await.unwrap();
    assert_ne!(pid, respawn_cap_live_pid(&*engine.inner.lock().await));
    engine
        .call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        )
        .await
        .unwrap();
    // A concurrent readiness check admits B during A's first batch audit write.
    // The driver lock still belongs to A, so the batch must not send through it.
    let weak = Arc::downgrade(&engine);
    *desk.0.lock().unwrap() = Some(Box::new(move || {
        drop(restored);
        std::fs::write(&selection, "WAYLAND_DISPLAY=other\n").unwrap();
        let engine = weak.upgrade().unwrap();
        let ready = tokio::runtime::Handle::current().block_on(engine.readiness(&thread));
        assert_eq!(ready, AppReadiness::Ready);
        assert!(
            engine
                .restart_driver
                .load(std::sync::atomic::Ordering::SeqCst)
        );
    }));
    let mut second = bound_ctx();
    second.call_id = 2;
    let responses = engine
        .call_press_key_batch(&[
            (bound_ctx(), json!({"key":"2"})),
            (second, json!({"key":"3"})),
        ])
        .await
        .unwrap();
    let first = responses[0].as_ref().unwrap_err();
    assert_eq!(first.code(), "display_unavailable");
    assert_eq!(first.effect(), Effect::NotSent);
    assert!(desk.0.lock().unwrap().is_none());
    assert!(!std::fs::read_to_string(&log).unwrap().contains("run_steps"));
    engine.shutdown().await;
    std::fs::write(dir.join("checked"), b"ok").unwrap();
}
