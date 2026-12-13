// Bounded respawn cap: only driver faults are charged against RESPAWN_CAP_MAX per
// RESPAWN_CAP_WINDOW. A deliberate restart of a healthy driver (a newly approved app widens the
// capability manifest, or new grants / the Esc tap need a fresh process) is never charged, and a
// refused respawn never kills a healthy running driver.

#[cfg(unix)]
fn respawn_cap_engine(dir: &std::path::Path) -> CuaAppEngine {
    let log = dir.join("calls.jsonl");
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, "");
    let exe = write_fake_mcp_executable(dir, "fake-driver-respawn-cap", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    CuaAppEngine::new(Some(launch), None, desk)
}

/// Starts or restarts the driver so its manifest admits `app` (the path every approved-app call
/// takes), keeping only the outcome so the guard stays usable afterwards.
#[cfg(unix)]
async fn respawn_cap_admit(
    engine: &CuaAppEngine,
    inner: &mut Inner,
    app: Option<&str>,
) -> Result<(), AppError> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    engine
        .driver_for_thread(inner, app, None, deadline)
        .await
        .map(|_| ())
}

/// The running driver is alive and answering: present, transport up, and its pid running.
#[cfg(unix)]
fn respawn_cap_live_pid(inner: &Inner) -> u32 {
    let driver = inner.driver.as_ref().expect("a running driver");
    assert!(
        !driver.is_connection_lost(),
        "the running driver must keep its connection"
    );
    driver.pid().expect("fake driver pid")
}

/// Kills the running fake driver from outside (a real crash), then waits, bounded, until the
/// engine sees the lost connection.
#[cfg(unix)]
async fn respawn_cap_crash_driver(inner: &Inner) {
    let driver = inner.driver.as_ref().expect("a running driver to crash");
    let pid = driver.pid().expect("fake driver pid");
    let killed = std::process::Command::new("kill")
        .arg("-9")
        .arg(pid.to_string())
        .status()
        .expect("run kill");
    assert!(killed.success(), "kill -9 {pid} failed");
    tokio::time::timeout(Duration::from_secs(10), async {
        while !driver.is_connection_lost() {
            // discipline-allow: test-fixed-sleep bounded poll for the engine to notice a child it saw start
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("engine never noticed the killed driver");
}

/// The driver answered at least one call, so the zero-answer crash breaker
/// (CRASH_LOOP_THRESHOLD) stays out of the way and only the respawn cap can trip.
#[cfg(unix)]
fn respawn_cap_mark_answered(inner: &mut Inner) {
    CuaAppEngine::record_driver_call_outcome(inner, &json!({"status": "settled"}));
}

#[cfg(unix)]
#[tokio::test]
async fn respawn_cap_manifest_expansions_of_a_healthy_driver_are_never_charged() {
    let dir = tempfile::tempdir().unwrap();
    let engine = respawn_cap_engine(dir.path());
    let (max_respawns, _) = engine.respawn_cap();
    let mut inner = engine.inner.lock().await;
    respawn_cap_admit(&engine, &mut inner, Some("com.example.app0"))
        .await
        .expect("first driver start");
    // A person approves more apps within one minute than the cap allows respawns.
    // Drivers >= 0.73.1-goat.15 hot-reload the capability manifest file atomically via SHA-256
    // without restarting; older drivers fall back cleanly to Reconfigure restarts without
    // charging the respawn cap.
    let expects_hot_reload = inner
        .driver
        .as_ref()
        .expect("a running driver")
        .supports_manifest_hot_reload();
    for i in 1..=max_respawns + 3 {
        let app = format!("com.example.app{i}");
        let generation = inner.generation;
        let old_pid = respawn_cap_live_pid(&inner);
        let old_sha = inner
            .driver
            .as_ref()
            .expect("a running driver")
            .manifest_sha256();
        if let Err(error) = respawn_cap_admit(&engine, &mut inner, Some(&app)).await {
            panic!(
                "approval {i} of a healthy driver was refused: {} ({error:?})",
                error.code()
            );
        }
        if expects_hot_reload {
            assert_eq!(
                inner.generation, generation,
                "manifest hot-reload keeps the same driver generation"
            );
            assert_eq!(
                respawn_cap_live_pid(&inner),
                old_pid,
                "manifest hot-reload keeps the same live driver process"
            );
        } else {
            assert_eq!(
                inner.generation,
                generation + 1,
                "driver < 0.73.1-goat.15 falls back to Reconfigure restart"
            );
            respawn_cap_live_pid(&inner);
        }
        let new_sha = inner
            .driver
            .as_ref()
            .expect("a running driver")
            .manifest_sha256();
        assert_ne!(new_sha, old_sha, "manifest SHA-256 must advance on approval");
        let on_disk = std::fs::read_to_string(dir.path().join("cua").join("capability-manifest.yaml"))
            .expect("read hot-reloaded manifest");
        assert!(on_disk.contains(&app), "manifest file on disk must admit {app}");
        assert!(inner.admitted.contains(&app), "{app} is admitted");
    }
    assert_eq!(inner.admitted.len(), max_respawns + 4);
    assert!(inner.crash_loop_cooldown_until.is_none());
    assert_eq!(
        inner.respawn_timestamps.len(),
        1,
        "only the first start is charged to the respawn cap"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn respawn_cap_driver_crashes_still_trip_the_cap_after_free_approvals() {
    let dir = tempfile::tempdir().unwrap();
    let engine = respawn_cap_engine(dir.path());
    let (max_respawns, _) = engine.respawn_cap();
    let mut inner = engine.inner.lock().await;
    // Start (charged), then three app approvals (free).
    respawn_cap_admit(&engine, &mut inner, Some("com.example.app0"))
        .await
        .expect("first driver start");
    for i in 1..=3 {
        respawn_cap_admit(&engine, &mut inner, Some(&format!("com.example.app{i}")))
            .await
            .expect("app approval restarts a healthy driver");
    }
    // max_respawns - 1 real crashes are recovered: with the first start that fills the cap.
    // Odd crashes go through the call sites' drop handling (no driver left), even ones reach
    // driver_for_thread with the dead driver still cached; both are charged.
    for crash in 1..max_respawns {
        respawn_cap_mark_answered(&mut inner);
        respawn_cap_crash_driver(&inner).await;
        if crash % 2 == 1 {
            engine.handle_driver_drop_locked(&mut inner).await;
            assert!(inner.driver.is_none());
        }
        if let Err(error) = respawn_cap_admit(&engine, &mut inner, None).await {
            panic!(
                "respawn after crash {crash} must be admitted: {} ({error:?})",
                error.code()
            );
        }
        respawn_cap_live_pid(&inner);
    }
    assert_eq!(inner.respawn_timestamps.len(), max_respawns);
    // One more crash within the window trips the breaker.
    respawn_cap_mark_answered(&mut inner);
    respawn_cap_crash_driver(&inner).await;
    let error = respawn_cap_admit(&engine, &mut inner, None)
        .await
        .expect_err("a crash past the cap must not respawn");
    assert_eq!(error.code(), "computer_use_crash_loop");
    assert!(error.nothing_sent());
    assert!(
        inner.crash_loop_cooldown_until.is_some(),
        "the refused respawn opens the cooldown"
    );
    // While cooling down even an app approval is refused.
    let error = respawn_cap_admit(&engine, &mut inner, Some("com.example.later"))
        .await
        .expect_err("cooldown refuses every start");
    assert_eq!(error.code(), "computer_use_crash_loop");
}

#[cfg(unix)]
#[tokio::test]
async fn respawn_cap_full_cap_never_kills_a_healthy_driver_on_app_approval() {
    let dir = tempfile::tempdir().unwrap();
    let engine = respawn_cap_engine(dir.path());
    let (max_respawns, _) = engine.respawn_cap();
    let mut inner = engine.inner.lock().await;
    respawn_cap_admit(&engine, &mut inner, Some("com.example.app0"))
        .await
        .expect("first driver start");
    // The cap is full from recent fault restarts, but the cooldown is not open yet.
    let now = tokio::time::Instant::now();
    inner.respawn_timestamps = std::iter::repeat_n(now, max_respawns).collect();
    respawn_cap_admit(&engine, &mut inner, Some("com.example.approved"))
        .await
        .expect("an app approval reconfigures a healthy driver even with a full cap");
    respawn_cap_live_pid(&inner);
    assert!(inner.admitted.contains("com.example.approved"));
    assert!(inner.crash_loop_cooldown_until.is_none());

    // With the cooldown open the approval is refused before the running driver is touched.
    inner.crash_loop_cooldown_until = Some(tokio::time::Instant::now() + Duration::from_secs(60));
    let generation = inner.generation;
    let pid = respawn_cap_live_pid(&inner);
    let error = respawn_cap_admit(&engine, &mut inner, Some("com.example.second"))
        .await
        .expect_err("cooldown refuses the restart");
    assert_eq!(error.code(), "computer_use_crash_loop");
    assert_eq!(inner.generation, generation, "no restart happened");
    assert_eq!(
        respawn_cap_live_pid(&inner),
        pid,
        "the healthy driver still runs"
    );
    assert!(!inner.admitted.contains("com.example.second"));
}

#[cfg(unix)]
#[tokio::test]
async fn respawn_cap_grant_and_escape_tap_restarts_are_never_charged() {
    let dir = tempfile::tempdir().unwrap();
    let engine = respawn_cap_engine(dir.path());
    let (max_respawns, _) = engine.respawn_cap();
    engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .expect("first driver start");
    // New grants or a newly available Esc tap restart the healthy driver on the next call.
    for i in 1..=max_respawns + 3 {
        let generation = engine.inner.lock().await.generation;
        engine
            .restart_driver
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if let Err(error) = engine
            .call(startup_ctx(), AppMethod::ListApps, json!({}))
            .await
        {
            panic!(
                "reconfiguration restart {i} was refused: {} ({error:?})",
                error.code()
            );
        }
        let inner = engine.inner.lock().await;
        assert_eq!(inner.generation, generation + 1, "the driver restarted");
        respawn_cap_live_pid(&inner);
    }
    let inner = engine.inner.lock().await;
    assert!(inner.crash_loop_cooldown_until.is_none());
    assert_eq!(inner.respawn_timestamps.len(), 1);
}
