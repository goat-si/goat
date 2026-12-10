// Included by desk/tests.rs: one mod tests, so test paths stay cua::desk::tests::*.

/// #4146: the host's own `computer_use_disabled` diagnostic names Settings > Computer use and
/// says only a person turns computer use on (agents can only turn it off).
#[tokio::test]
async fn disabled_diagnostic_says_only_a_person_turns_computer_use_on() {
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.inner
        .settings
        .update(|s| s.computer_use_enabled = false)
        .unwrap();
    let diag = host.screen_app_diagnostic(&ThreadId::new("t")).await;
    assert_eq!(diag.code, "computer_use_disabled");
    assert!(diag.message.contains("Settings > Computer use"), "{}", diag.message);
    let next = diag.next_step.unwrap_or_default();
    assert!(next.contains("Settings > Computer use"), "{next}");
    assert!(next.contains("Only a person"), "{next}");
    assert!(!next.contains("Turn on Computer Use"), "{next}");
}

#[tokio::test]
async fn attach_with_unopenable_audit_fails_closed() {
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("computer-audit.jsonl")).unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let desk = Arc::new(HostDesk::default());
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    opts.cua_desk = Some(desk.clone());
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let engine = super::super::engine::CuaAppEngine::new(None, None, desk.clone());
    assert_eq!(
        host.cua_activity_state().audit_error,
        Some(super::super::audit_log::AuditErrorCode::AuditOpenFailed)
    );
    assert_eq!(
        engine.cua_activity_state().audit_error,
        Some(super::super::audit_log::AuditErrorCode::AuditOpenFailed)
    );
    let perms = host.read_computer_use_permissions().await;
    let diag = perms
        .diagnostic_reason
        .as_deref()
        .expect("audit open failure must surface in computer-use status");
    assert!(diag.contains("audit_open_failed"), "diag: {diag}");
    let ctx = AppCallCtx {
        thread: ThreadId::new("thread"),
        run_id: RunId::new("run"),
        turn_id: "turn".into(),
        cell_id: "cell".into(),
        call_id: 1,
        binding: None,
        target_ref: None,
        binding_hints: Default::default(),
        limits: AppLimits::default(),
        secret_requests: None,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(1),
    };
    let error = engine
        .call(ctx.clone(), AppMethod::LaunchApp, serde_json::json!({}))
        .await
        .unwrap_err();
    assert_eq!(error.code(), "computer_audit_unavailable");
    assert!(error.nothing_sent());
    // The failed desk still owns the audit directory: its retry reuses the lock it holds, so a
    // child process that inherited a released lock can never block the host's own reopen.
    let other = super::super::audit_log::AuditLog::open_detailed(dir.path())
        .err()
        .expect("a second writer must be refused while the desk owns the audit directory");
    assert_eq!(
        (other.operation, other.io_kind),
        ("lock", std::io::ErrorKind::WouldBlock)
    );

    // Repairing the directory lets the next audited call open the log without a host restart
    // and clears both CUA status surfaces.
    let mut events = engine.watch_cua_activity();
    assert_eq!(
        events.borrow_and_update().audit_error,
        Some(super::super::audit_log::AuditErrorCode::AuditOpenFailed)
    );
    std::fs::remove_dir(dir.path().join("computer-audit.jsonl")).unwrap();
    let recovered = engine
        .call(ctx, AppMethod::LaunchApp, serde_json::json!({}))
        .await
        .unwrap_err();
    assert_eq!(recovered.code(), "invalid_argument");
    assert!(events.has_changed().unwrap());
    assert_eq!(events.borrow_and_update().audit_error, None);
    assert_eq!(host.cua_activity_state().audit_error, None);
    assert_eq!(engine.cua_activity_state().audit_error, None);
    let perms_after = host.read_computer_use_permissions().await;
    if let Some(diag) = perms_after.diagnostic_reason.as_deref() {
        assert!(
            !diag.contains("audit_open_failed") && !diag.contains("computer_audit_unavailable"),
            "stale startup audit diagnostic remained after recovery: {diag}"
        );
    }
    let written = std::fs::read_to_string(dir.path().join("computer-audit.jsonl")).unwrap();
    assert_eq!(written.lines().count(), 2);
}

#[tokio::test(flavor = "current_thread")]
async fn emergency_stop_and_session_lock_do_not_block_on_stalled_audit_reopen() {
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("computer-audit.jsonl")).unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let desk = Arc::new(HostDesk::default());
    let engine = Arc::new(super::super::engine::CuaAppEngine::new(
        None,
        None,
        desk.clone(),
    ));
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    opts.cua_desk = Some(desk.clone());
    opts.app_engine = Some(engine.clone());
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();

    // Hold the desk's audit open/retry mutex on an OS thread with an independent watchdog
    // timeout so any deadlock regression fails within 10s rather than hanging forever.
    let (locked_tx, locked_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let watchdog_fired = Arc::new(AtomicBool::new(false));
    let stalled_desk = desk.clone();
    let watchdog_flag = watchdog_fired.clone();
    let stall_thread = std::thread::spawn(move || {
        let _guard = stalled_desk.audit.lock().unwrap();
        locked_tx.send(()).unwrap();
        if release_rx.recv_timeout(Duration::from_secs(10)).is_err() {
            watchdog_flag.store(true, Ordering::SeqCst);
        }
    });
    locked_rx.recv_timeout(Duration::from_secs(5)).unwrap();

    // Start a real CuaAppEngine::call on this single-worker current_thread runtime and wait
    // until it enters HostDesk::audit() and stalls on the audit mutex.
    let (entered_tx, entered_rx) = mpsc::channel();
    *desk.on_audit_enter.lock().unwrap() = Some(entered_tx);
    let ctx = AppCallCtx {
        thread: ThreadId::new("thread"),
        run_id: RunId::new("run"),
        turn_id: "turn".into(),
        cell_id: "cell".into(),
        call_id: 1,
        binding: None,
        target_ref: None,
        binding_hints: Default::default(),
        limits: AppLimits::default(),
        secret_requests: None,
        deadline: tokio::time::Instant::now() + Duration::from_secs(5),
    };
    let call_engine = engine.clone();
    let call_task = tokio::spawn(async move {
        call_engine
            .call(ctx, AppMethod::LaunchApp, serde_json::json!({}))
            .await
    });
    // Yield once so the spawned task dispatches spawn_blocking on this single-worker runtime.
    tokio::task::yield_now().await;
    entered_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("call must enter HostDesk::audit on the blocking pool");

    // While the real call is stalled inside audit I/O on a single-worker runtime, status
    // reads, emergency stop, and session lock must still complete promptly.
    let status = host.cua_activity_state();
    assert_eq!(
        status.audit_error,
        Some(super::super::audit_log::AuditErrorCode::AuditOpenFailed)
    );
    tokio::time::timeout(
        Duration::from_secs(2),
        engine.emergency_stop_all("stall test"),
    )
    .await
    .expect("emergency_stop_all must not block on stalled audit I/O");
    tokio::time::timeout(
        Duration::from_secs(2),
        engine.on_session_lock(true, &["screen_locked".into()]),
    )
    .await
    .expect("on_session_lock must not block on stalled audit I/O");
    assert!(engine.is_emergency_stopped());
    assert!(engine.is_session_locked());
    assert!(
        !call_task.is_finished(),
        "call should still be stalled until lock release"
    );
    assert!(
        !watchdog_fired.load(Ordering::SeqCst),
        "independent watchdog fired before safety paths completed"
    );

    let _ = release_tx.send(());
    stall_thread.join().unwrap();
    let err = call_task.await.unwrap().unwrap_err();
    assert_eq!(err.code(), "computer_audit_unavailable");
    assert!(err.nothing_sent());
}

#[cfg(unix)]
#[tokio::test]
async fn runtime_rotation_failure_surfaces_in_cua_status_and_recovers() {
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    // SAFETY: geteuid has no preconditions or memory side effects.
    if unsafe { libc::geteuid() == 0 } {
        return;
    }
    struct RestorePerms(std::path::PathBuf);
    impl Drop for RestorePerms {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let audit_dir = dir.path().join("audit");
    let ctx = AppCallCtx {
        thread: ThreadId::new("thread"),
        run_id: RunId::new("run"),
        turn_id: "turn".into(),
        cell_id: "cell".into(),
        call_id: 1,
        binding: None,
        target_ref: None,
        binding_hints: Default::default(),
        limits: AppLimits::default(),
        secret_requests: None,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(1),
    };
    let sample =
        super::super::audit_log::Record::new(&ctx, AppMethod::LaunchApp, None, false, None);
    let sample_len = serde_json::to_vec(&sample).unwrap().len() as u64 + 1;
    // Large enough for a single attempt or terminal record, small enough that a second record rotates.
    let limit = sample_len + 128;
    let desk = Arc::new(HostDesk::default());
    let log = desk.open_test_audit_log(&audit_dir, limit).unwrap();
    log.append(&sample).unwrap();
    let engine = Arc::new(super::super::engine::CuaAppEngine::new(
        None,
        None,
        desk.clone(),
    ));
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    opts.cua_desk = Some(desk.clone());
    opts.app_engine = Some(engine.clone());
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();

    let mut events = engine.watch_cua_activity();
    assert_eq!(host.cua_activity_state().audit_error, None);

    // Make audit dir unwritable so the next effecting call's rotation fails closed.
    let (
        error,
        active_len,
        status_during_failure,
        event_changed,
        event_state,
        perms_during_failure,
    ) = {
        std::fs::set_permissions(&audit_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let _restore = RestorePerms(audit_dir.clone());
        let error = engine
            .call(ctx.clone(), AppMethod::LaunchApp, serde_json::json!({}))
            .await
            .unwrap_err();
        let event_changed = events.has_changed().unwrap();
        let event_state = *events.borrow_and_update();
        let active_len = std::fs::metadata(audit_dir.join("computer-audit.jsonl"))
            .unwrap()
            .len();
        let status_during_failure = host.cua_activity_state();
        let perms_during_failure = host.read_computer_use_permissions().await;
        (
            error,
            active_len,
            status_during_failure,
            event_changed,
            event_state,
            perms_during_failure,
        )
    };

    assert_eq!(error.code(), "computer_audit_unavailable");
    assert!(error.nothing_sent());
    assert!(active_len <= limit);
    assert_eq!(
        status_during_failure.audit_error,
        Some(super::super::audit_log::AuditErrorCode::AuditRotationFailed)
    );
    assert!(event_changed);
    assert_eq!(
        event_state.audit_error,
        Some(super::super::audit_log::AuditErrorCode::AuditRotationFailed)
    );
    let diag = perms_during_failure
        .diagnostic_reason
        .as_deref()
        .expect("rotation failure must surface in computer_use_permissions");
    assert!(diag.contains("audit_rotation_failed"), "diag: {diag}");
    assert!(diag.contains("permission denied"), "diag: {diag}");
    assert!(
        !diag.contains(&audit_dir.to_string_lossy().to_string()),
        "diagnostic must not leak audit directory path"
    );

    // Restoring write permissions lets the next audit write rotate and clear the status error.
    let _ = engine
        .call(ctx, AppMethod::ListApps, serde_json::json!({}))
        .await;
    assert!(events.has_changed().unwrap());
    assert_eq!(events.borrow_and_update().audit_error, None);
    assert_eq!(host.cua_activity_state().audit_error, None);
    let perms_after_recovery = host.read_computer_use_permissions().await;
    if let Some(diag) = perms_after_recovery.diagnostic_reason.as_deref() {
        assert!(
            !diag.contains("audit_rotation_failed")
                && !diag.contains("computer_audit_unavailable"),
            "stale audit diagnostic remained after recovery: {diag}"
        );
    }
}
