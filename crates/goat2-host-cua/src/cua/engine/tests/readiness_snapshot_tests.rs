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
