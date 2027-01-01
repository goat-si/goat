/// The gate opens the lease idle window after an admitted input, but no human-input monitor
/// starts: a person's ordinary pointer or keyboard use never pauses computer use (GOAT 1
/// parity, owner 2026-12-03), so moving the mouse elsewhere leaves a background app call alone.
#[tokio::test]
async fn the_judging_window_opens_with_an_admitted_input() {
    let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
    assert_eq!(
        engine
            .active_until
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    assert!(engine.inner.lock().await.monitor.is_none());
    let now = now_ms();
    let mut inner = engine.inner.lock().await;
    engine
        .gate(&mut inner, &ctx(None, None), &AppNeed::None, now)
        .await
        .unwrap();
    assert_eq!(
        engine
            .active_until
            .load(std::sync::atomic::Ordering::SeqCst),
        now + APP_LEASE_IDLE_MS
    );
    assert!(inner.monitor.is_none());
}

/// An explicit person hold refuses every app call at once, reads included: list_windows and
/// list_apps answer screen_paused, nothing sent, without reaching a driver, and the run is
/// asked for Resume (owner 2026-12-03: a paused listWindows waited 15 s for its deadline).
#[tokio::test]
async fn a_paused_read_is_refused_at_once_without_the_driver() {
    let desk = Arc::new(Desk::default());
    let engine = CuaAppEngine::new(None, None, desk.clone());
    let now = now_ms();
    engine.pause().hold_for_person(now);
    let paused_at = engine.pause().paused_at().expect("paused");
    let started = std::time::Instant::now();
    for method in [AppMethod::ListWindows, AppMethod::ListApps] {
        let err = engine
            .call(ctx(None, None), method, json!({}))
            .await
            .expect_err("a paused read is refused");
        assert_eq!(err.code(), "screen_paused");
        assert!(err.nothing_sent());
    }
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(
        *desk.resume_asked.lock().unwrap(),
        vec![paused_at, paused_at]
    );
}

fn ctx(binding: Option<AppBinding>, target: Option<Value>) -> AppCallCtx {
    AppCallCtx {
        binding_hints: crate::screen::ScreenBindingHints::default(),
        thread: ThreadId::new("thread-a"),
        run_id: RunId::new("run-1"),
        turn_id: "turn-1".into(),
        cell_id: "cell-1".into(),
        call_id: 1,
        binding,
        target_ref: target,
        limits: AppLimits::default(),
        secret_requests: None,
        deadline: tokio::time::Instant::now() + Duration::from_secs(5),
    }
}

pub(super) fn bound_ctx() -> AppCallCtx {
    ctx(
        Some(AppBinding {
            pid: 42,
            window_id: 7,
        }),
        Some(
            json!({"id": "t1", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1}),
        ),
    )
}

#[cfg(unix)]
fn startup_ctx() -> AppCallCtx {
    startup_ctx_from(ctx(None, None))
}

#[cfg(unix)]
fn startup_ctx_from(mut context: AppCallCtx) -> AppCallCtx {
    context.deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    context
}

#[cfg(unix)]
async fn wait_fake_driver_startup<T>(
    log: &std::path::Path,
    call: impl std::future::Future<Output = T>,
) -> T {
    let ready = log.with_extension("initialize-ready");
    // Each wrapped call must prove the generation it starts, not reuse an earlier child's marker.
    let _ = std::fs::remove_file(&ready);
    let wait = async {
        tokio::time::timeout(Duration::from_secs(30), async {
            while !ready.exists() {
                // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("fake driver did not answer initialize");
    };
    let (result, ()) = tokio::join!(call, wait);
    result
}

async fn engine_with_binding(desk: Arc<Desk>) -> CuaAppEngine {
    let engine = CuaAppEngine::new(None, None, desk);
    engine.inner.lock().await.bindings.insert(
        (ThreadId::new("thread-a"), 42, 7),
        (
            "com.apple.TextEdit".into(),
            Some("com.apple.TextEdit".into()),
        ),
    );
    engine
}

/// #4147: a real host (it has a data dir) with no driver says why for its own platform and
/// install kind (a macOS host outside the GOAT 2 app, a Linux/Windows host that can run the
/// verified installer, ...) instead of the generic "install a build" text, and still sends nothing.
#[tokio::test]
async fn real_host_without_a_driver_names_its_platform_specific_recovery() {
    let data = tempfile::tempdir().unwrap();
    let engine = CuaAppEngine::new_with_data_dir(
        Some(data.path().to_path_buf()),
        None,
        None,
        Arc::new(Desk::default()),
    );
    let ready = engine.readiness(&ThreadId::new("t")).await;
    let AppReadiness::NotReady { code, next_step } = ready else {
        panic!("a host without a driver must not be ready");
    };
    assert_eq!(code, "computer_use_driver_missing");
    assert_ne!(
        next_step, "Install a GOAT 2 build that includes computer use.",
        "a real host must name its platform-specific recovery"
    );
    assert_eq!(next_step, DriverMissingCause::for_this_host(true).next_step());
    let error = engine
        .call(ctx(None, None), AppMethod::ListApps, json!({}))
        .await
        .unwrap_err();
    assert_eq!(error.code(), "computer_use_driver_missing");
    assert!(error.nothing_sent());
    assert_eq!(
        error.next_step(),
        Some(DriverMissingCause::for_this_host(true).next_step())
    );
}

#[tokio::test]
async fn without_a_driver_nothing_is_sent_and_readiness_says_so() {
    let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
    let ready = engine.readiness(&ThreadId::new("t")).await;
    assert_eq!(
        ready,
        AppReadiness::NotReady {
            code: "computer_use_driver_missing",
            next_step: "Install a GOAT 2 build that includes computer use."
        }
    );
    let error = engine
        .call(ctx(None, None), AppMethod::ListApps, json!({}))
        .await
        .unwrap_err();
    assert_eq!(error.code(), "computer_use_driver_missing");
    assert!(error.nothing_sent());
}

#[tokio::test]
async fn methods_this_build_does_not_send_are_refused_as_not_sent() {
    let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
    // Hover is now routed through the bound-window input pipeline (stale_reference when unbound).
    let hover_err = engine
        .call(bound_ctx(), AppMethod::Hover, json!({"x": 10, "y": 20}))
        .await
        .unwrap_err();
    assert_eq!(hover_err.code(), "stale_reference");
    assert!(hover_err.nothing_sent());

    // ListMenuBarExtras is now routed read-only: rejects mutating keys before driver lookup,
    // and reports driver_missing when no driver is configured.
    let mutating_err = engine
        .call(
            bound_ctx(),
            AppMethod::ListMenuBarExtras,
            json!({"operation": "click", "item": "Wi-Fi"}),
        )
        .await
        .unwrap_err();
    assert_eq!(mutating_err.code(), "invalid_argument");
    assert!(mutating_err.nothing_sent());

    let missing_driver = engine
        .call(bound_ctx(), AppMethod::ListMenuBarExtras, json!({}))
        .await
        .unwrap_err();
    assert_eq!(missing_driver.code(), "computer_use_driver_missing");
    assert!(missing_driver.nothing_sent());

    let ended = engine
        .call(bound_ctx(), AppMethod::EndForeground, json!({}))
        .await
        .unwrap();
    assert_eq!(ended.effect, Effect::NotSent);
}

#[test]
fn structured_refusal_codes_map_to_actionable_static_app_errors() {
    for (code, expected_substr) in [
        ("save_panel_restricted", "Open/Save"),
        ("security_prompt", "security or permission prompt"),
        ("pointer_busy", "pointer is currently busy"),
        ("private_mode", "private mode"),
    ] {
        let err = app_error(&fail(code, "raw detail"));
        assert_eq!(err.code(), code);
        assert!(err.nothing_sent());
        assert!(
            err.next_step().unwrap().contains(expected_substr),
            "{code}: {:?}",
            err.next_step()
        );
    }
}

#[tokio::test]
async fn a_target_the_engine_never_bound_is_stale() {
    let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
    for method in [
        AppMethod::GetWindowState,
        AppMethod::Click,
        AppMethod::SelectText,
        AppMethod::VerifyState,
        AppMethod::WaitFor,
    ] {
        let error = engine
            .call(bound_ctx(), method, json!({"x": 1, "y": 1}))
            .await
            .unwrap_err();
        assert_eq!(error.code(), "stale_reference", "{method:?}");
        assert!(error.nothing_sent());
    }
}

#[tokio::test]
async fn an_unanswered_app_opens_one_request_and_sends_nothing() {
    let desk = Arc::new(Desk::default());
    let engine = engine_with_binding(desk.clone()).await;
    for method in [AppMethod::Click, AppMethod::GetWindowState] {
        let error = engine
            .call(bound_ctx(), method, json!({"x": 1, "y": 1}))
            .await
            .unwrap_err();
        assert_eq!(error.code(), "app_needs_approval", "{method:?}");
        assert!(error.nothing_sent());
    }
    assert_eq!(
        *desk.asked.lock().unwrap(),
        vec![
            "com.apple.TextEdit".to_owned(),
            "com.apple.TextEdit".to_owned()
        ]
    );
}

#[tokio::test]
async fn the_persons_answer_decides_the_next_call() {
    let desk = Arc::new(Desk::default());
    let engine = engine_with_binding(desk.clone()).await;
    *desk.answer.lock().unwrap() = Some(AppAnswer::Deny);
    let denied = engine
        .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
        .await
        .unwrap_err();
    assert_eq!(denied.code(), "app_denied");
    assert!(denied.nothing_sent());

    let desk = Arc::new(Desk::default());
    let engine = engine_with_binding(desk.clone()).await;
    *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
    // Allowed: the call reaches the driver, which this test has none of.
    let next = engine
        .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
        .await
        .unwrap_err();
    assert_eq!(next.code(), "computer_use_driver_missing");
    assert!(desk.asked.lock().unwrap().is_empty());
}

/// Always allow lasts across runs (and host restarts, through the log): a later run is
/// admitted without a new request; this run's Deny still outranks it.
#[tokio::test]
async fn an_earlier_runs_always_allow_admits_the_app_without_asking() {
    let desk = Arc::new(Desk::default());
    desk.always.store(true, std::sync::atomic::Ordering::SeqCst);
    let engine = engine_with_binding(desk.clone()).await;
    let next = engine
        .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
        .await
        .unwrap_err();
    assert_eq!(
        next.code(),
        "computer_use_driver_missing",
        "admitted, then no driver"
    );
    assert!(desk.asked.lock().unwrap().is_empty());

    let desk = Arc::new(Desk::default());
    desk.always.store(true, std::sync::atomic::Ordering::SeqCst);
    let engine = engine_with_binding(desk.clone()).await;
    engine
        .inner
        .lock()
        .await
        .approvals
        .answer(
            &bound_ctx().thread,
            &bound_ctx().run_id,
            "com.apple.TextEdit",
            AppAnswer::Deny,
        )
        .unwrap();
    let denied = engine
        .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
        .await
        .unwrap_err();
    assert_eq!(denied.code(), "app_denied");
}

/// Owner 2027-01-01: an Always allow of an earlier run holds in every later run of the thread, from the
/// engine's memory and, after a restart, from the thread's log. Another app still asks.
#[tokio::test]
async fn always_allow_holds_in_a_run_whoever_started_it() {
    for in_memory in [true, false] {
        let desk = Arc::new(Desk::default());
        desk.always
            .store(!in_memory, std::sync::atomic::Ordering::SeqCst);
        let engine = CuaAppEngine::new(None, None, desk.clone());
        if in_memory {
            let mut inner = engine.inner.lock().await;
            let (thread, earlier) = (bound_ctx().thread, RunId::new("earlier"));
            inner
                .approvals
                .answer(&thread, &earlier, "com.apple.TextEdit", AppAnswer::AlwaysAllow)
                .unwrap();
        }
        let launch = |app: &str| {
            engine.call(
                ctx(None, None),
                AppMethod::LaunchApp,
                json!({ "bundle_id": app }),
            )
        };
        let allowed = launch("com.apple.TextEdit").await.unwrap_err();
        assert_eq!(allowed.code(), "computer_use_driver_missing");
        assert!(desk.asked.lock().unwrap().is_empty());
        if in_memory {
            let other = launch("com.apple.Notes").await.unwrap_err();
            assert_eq!(other.code(), "app_needs_approval");
        }
    }
}

/// A person's revoke reaches the running engine before its next call: the app (with this
/// run's Allow once of it) is asked for again.
#[tokio::test]
async fn a_revoke_drops_the_app_before_the_next_call() {
    let desk = Arc::new(Desk::default());
    let engine = engine_with_binding(desk.clone()).await;
    engine
        .inner
        .lock()
        .await
        .approvals
        .answer(
            &bound_ctx().thread,
            &bound_ctx().run_id,
            "com.apple.TextEdit",
            AppAnswer::AlwaysAllow,
        )
        .unwrap();
    desk.revoked
        .lock()
        .unwrap()
        .push((bound_ctx().thread, "COM.APPLE.TEXTEDIT".into()));
    let asked = engine
        .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
        .await
        .unwrap_err();
    assert_eq!(asked.code(), "app_needs_approval");
    assert!(asked.nothing_sent());
}

/// A revoke also releases any live app lease the revoked thread held so another thread is not
/// blocked by `app_busy`.
#[tokio::test]
async fn a_revoke_releases_the_threads_app_lease() {
    let desk = Arc::new(Desk::default());
    let engine = engine_with_binding(desk.clone()).await;
    let t1 = bound_ctx().thread;
    let t2 = ThreadId::new("other");
    let now = now_ms();
    {
        let mut inner = engine.inner.lock().await;
        inner.leases.record_use(
            &t1,
            &AppNeed::App {
                pid: 42,
                window_id: 1,
                app: Some("com.apple.TextEdit".into()),
            },
            now,
        );
        assert!(
            !inner.leases.app_holders(&t2, now).is_empty(),
            "t1 holds the lease before revoke"
        );
    }
    desk.revoked
        .lock()
        .unwrap()
        .push((t1, "COM.APPLE.TEXTEDIT".into()));
    let _ = engine
        .call(bound_ctx(), AppMethod::Click, json!({"x": 1, "y": 1}))
        .await;
    let inner = engine.inner.lock().await;
    assert!(
        inner.leases.app_holders(&t2, now).is_empty(),
        "revoke must release t1's lease on the revoked app"
    );
}

#[tokio::test]
async fn a_binding_of_another_window_is_stale() {
    let desk = Arc::new(Desk::default());
    let engine = engine_with_binding(desk).await;
    let other = ctx(
        Some(AppBinding {
            pid: 42,
            window_id: 8,
        }),
        bound_ctx().target_ref,
    );
    let error = engine
        .call(other, AppMethod::Click, json!({"x": 1, "y": 1}))
        .await
        .unwrap_err();
    assert_eq!(error.code(), "stale_reference");
}

#[test]
fn a_possibly_started_error_is_never_reported_as_not_sent() {
    let mut started = fail("downstream_failure", "x");
    started.effect_started = true;
    assert_eq!(app_error(&started).effect(), Effect::Unknown);
    assert!(!app_error(&started).nothing_sent());
    assert!(app_error(&fail("invalid_argument", "x")).nothing_sent());
}

#[tokio::test]
async fn emergency_stop_halts_multiple_sessions_and_requires_explicit_human_resume() {
    let desk = Arc::new(Desk::default());
    let engine = CuaAppEngine::new(None, None, desk);
    let t1 = ThreadId::new("thread-a");
    let t2 = ThreadId::new("thread-b");
    let now = now_ms();
    {
        let mut inner = engine.inner.lock().await;
        inner.leases.record_use(
            &t1,
            &AppNeed::App {
                pid: 101,
                window_id: 1,
                app: Some("com.apple.TextEdit".into()),
            },
            now,
        );
        inner.leases.record_use(
            &t2,
            &AppNeed::App {
                pid: 202,
                window_id: 2,
                app: Some("com.apple.Notes".into()),
            },
            now,
        );
    }

    let report = engine.emergency_stop_esc().await;
    assert_eq!(report.reason, EMERGENCY_STOP_ESC_REASON);
    assert_eq!(report.halted_threads, vec![t1.clone(), t2.clone()]);
    assert!(engine.is_emergency_stopped());
    assert!(
        engine
            .inner
            .lock()
            .await
            .leases
            .holders(&ThreadId::new("observer"), now)
            .is_empty(),
        "all active leases must be released on emergency stop"
    );

    // Readiness and availability diagnostics report EmergencyStopped.
    assert_eq!(
        engine.readiness(&t1).await,
        AppReadiness::NotReady {
            code: "computer_use_emergency_stopped",
            next_step: "Stopped computer use. Resume computer use explicitly before making a new request.",
        }
    );
    let diag = engine.availability_diagnostic(&t1).await;
    assert!(!diag.available);
    assert_eq!(diag.reason, AppAvailabilityReason::EmergencyStopped);
    assert_eq!(diag.message, EMERGENCY_STOP_ESC_REASON);

    // Subsequent calls across different threads and new runs are refused without auto-resuming.
    let mut next_turn = ctx(None, None);
    next_turn.thread = t2.clone();
    next_turn.run_id = RunId::new("run-next");
    let err = engine
        .call(next_turn.clone(), AppMethod::ListApps, json!({}))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "computer_use_emergency_stopped");
    assert_eq!(err.effect(), Effect::NotSent);

    // Normal human-pause resume NEVER clears an Esc emergency stop.
    engine.pause().resume(now_ms());
    assert!(engine.is_emergency_stopped());
    let still_stopped = engine
        .call(next_turn.clone(), AppMethod::ListApps, json!({}))
        .await
        .unwrap_err();
    assert_eq!(still_stopped.code(), "computer_use_emergency_stopped");

    // Explicit human resume clears emergency stop cleanly.
    assert!(engine.resume_from_emergency_stop());
    assert!(!engine.is_emergency_stopped());
    let after_resume = engine
        .call(next_turn, AppMethod::ListApps, json!({}))
        .await
        .unwrap_err();
    assert_eq!(
        after_resume.code(),
        "computer_use_driver_missing",
        "after explicit resume, calls reach the normal driver path"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn wait_for_grants_reports_helper_unreachable_without_false_permission_request() {
    let dir = tempfile::tempdir().unwrap();
    let exe = write_fake_mcp_executable(dir.path(), "silent-helper", "#!/bin/sh\nexit 1\n");
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("Silent.app"),
        executable: exe,
        bundle_id: "si.goat.goat2.dev.computer-use".into(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let desk = Arc::new(Desk::default());
    let engine = helper_engine(desk.clone(), helper, dir.path());
    let mut c = ctx(None, None);
    c.deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    let err = engine.wait_for_grants(&c).await.unwrap_err();
    assert_eq!(err.code(), "computer_use_helper_unreachable");
    assert_eq!(err.effect(), Effect::NotSent);
    assert!(
        desk.asked_permissions.lock().unwrap().is_empty(),
        "helper unreachable must never open a permission grant request"
    );
}

#[tokio::test]
async fn driver_drop_releases_leases_and_unconfirmed_stop_fences_followups_until_recovery() {
    let desk = Arc::new(Desk::default());
    let engine = engine_with_binding(desk.clone()).await;
    let t1 = bound_ctx().thread;
    let t2 = ThreadId::new("other-thread");
    let now = now_ms();
    {
        let mut inner = engine.inner.lock().await;
        inner.leases.record_use(
            &t1,
            &AppNeed::App {
                pid: 42,
                window_id: 1,
                app: Some("com.apple.TextEdit".into()),
            },
            now,
        );
        inner
            .approvals
            .answer(
                &t1,
                &bound_ctx().run_id,
                "com.apple.TextEdit",
                AppAnswer::AllowOnce,
            )
            .unwrap();
    }

    // Driver drop releases all leases cleanly so no app stays permanently stuck.
    engine.record_driver_drop().await;
    assert!(
        engine
            .inner
            .lock()
            .await
            .leases
            .holders(&t2, now)
            .is_empty(),
        "driver drop must release active leases"
    );

    // Unconfirmed driver stop fences effecting follow-up calls until recovery is confirmed.
    engine.record_unconfirmed_stop().await;
    assert!(engine.is_stop_fenced());
    let diag = engine.availability_diagnostic(&t1).await;
    assert!(!diag.available);
    assert_eq!(diag.reason, AppAvailabilityReason::DriverStopUnconfirmed);

    let fenced = engine
        .call(bound_ctx(), AppMethod::Click, json!({"x": 10, "y": 10}))
        .await
        .unwrap_err();
    assert_eq!(fenced.code(), "driver_stop_unconfirmed");
    assert_eq!(fenced.effect(), Effect::NotSent);

    // Confirming recovery lifts the fence so calls proceed normally.
    engine.confirm_driver_recovery().await;
    assert!(!engine.is_stop_fenced());
    let recovered = engine
        .call(bound_ctx(), AppMethod::Click, json!({"x": 10, "y": 10}))
        .await
        .unwrap_err();
    assert_eq!(
        recovered.code(),
        "computer_use_driver_missing",
        "fence lifted after recovery confirmation"
    );
}

/// `screen.app({ host })`: the owner admits a remote caller under `remoteLiveAccess.desktop` and
/// acts under its namespaced identity. That identity has no conversation, run or card here, so the
/// per-conversation desk is never asked and never ends the call as `run_ended`; excluded apps
/// stay refused.
#[tokio::test]
async fn a_remote_app_caller_skips_the_conversation_desk_but_not_excluded_apps() {
    let desk = Arc::new(Desk::default());
    let engine = CuaAppEngine::new(None, None, desk.clone());
    let (thread, run) = goat2_contracts::remote_app_owner_ids("node-a", "thr_on_a", "run_on_a");
    for (pid, app) in [(42, "com.apple.TextEdit"), (43, "com.apple.keychainaccess")] {
        engine
            .inner
            .lock()
            .await
            .bindings
            .insert((ThreadId::new(thread.clone()), pid, 7), (app.into(), Some(app.into())));
    }
    desk.stopped.lock().unwrap().insert(thread.clone());
    let remote = |pid: i64, id: &str| {
        let mut c = ctx(
            Some(AppBinding { pid, window_id: 7 }),
            Some(json!({"id": id, "kind": "app", "environmentId": "e", "runId": "r", "turnId": "turn-1", "generation": 1})),
        );
        c.thread = ThreadId::new(thread.clone());
        c.run_id = RunId::new(run.clone());
        c
    };
    let err = engine
        .call(remote(42, "t1"), AppMethod::Click, json!({"x": 5, "y": 5}))
        .await
        .unwrap_err();
    assert!(
        !matches!(err.code(), "run_ended" | "app_needs_approval"),
        "the remote caller passes the desk and reaches the driver: {}",
        err.code()
    );
    assert!(desk.asked.lock().unwrap().is_empty(), "no approval card in any conversation");
    let excluded = engine
        .call(remote(43, "t2"), AppMethod::Click, json!({"x": 5, "y": 5}))
        .await
        .unwrap_err();
    assert_eq!(excluded.code(), "app_excluded");
    assert_eq!(excluded.effect(), Effect::NotSent);
}

#[tokio::test]
async fn no_new_approval_request_is_opened_after_run_ends() {
    let desk = Arc::new(Desk::default());
    let engine = engine_with_binding(desk.clone()).await;
    let c = bound_ctx();
    desk.stopped.lock().unwrap().insert(c.thread.to_string());
    let err = engine
        .call(c, AppMethod::Click, json!({"x": 5, "y": 5}))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "run_ended");
    assert_eq!(err.effect(), Effect::NotSent);
    assert!(
        desk.asked.lock().unwrap().is_empty(),
        "must never open a new approval request after run ends"
    );
}

#[tokio::test]
async fn availability_diagnostics_cover_disabled_paused_and_cursor_settings_sync() {
    let desk = Arc::new(Desk::default());
    let engine = Arc::new(CuaAppEngine::new(None, None, desk));
    let (tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
    engine.attach_settings(rx);
    let t = ThreadId::new("diag-thread");

    // Cursor settings synchronize while keeping theme and motion host-pinned.
    tx.send_modify(|s| {
        s.show_agent_cursor = true;
        s.cursor_name_label = goat2_contracts::CursorNameLabel::Always;
        s.cursor_window_border = false;
    });
    let cfg = engine.cursor_config();
    assert!(cfg.show_agent_cursor);
    assert_eq!(
        cfg.cursor_name_label,
        goat2_contracts::CursorNameLabel::Always
    );
    assert!(!cfg.cursor_window_border);
    assert_eq!(
        cfg.theme_id(),
        super::super::cursor_sync::HOST_CURSOR_THEME_ID
    );
    assert_eq!(
        cfg.motion_style(),
        super::super::cursor_sync::HOST_CURSOR_MOTION_STYLE
    );
    assert_eq!(
        cfg.motion_timing(),
        super::super::cursor_sync::HOST_CURSOR_MOTION_TIMING
    );
    assert!(cfg.show_session_label());

    // Agent toggle cannot exceed host show_agent_cursor=false.
    tx.send_modify(|s| s.show_agent_cursor = false);
    assert!(!engine.set_agent_cursor_enabled(true).await);

    // An explicit person hold surfaces PausedByHumanInput. A window yield does not.
    let now = now_ms();
    engine.pause().hold_for_person(now);
    let paused_diag = engine.availability_diagnostic(&t).await;
    assert!(!paused_diag.available);
    assert_eq!(
        paused_diag.reason,
        AppAvailabilityReason::PausedByHumanInput
    );
    assert!(paused_diag.message.contains("Paused, you used the screen"));

    // Disabled setting takes precedence.
    tx.send_modify(|s| s.computer_use_enabled = false);
    let disabled_diag = engine.availability_diagnostic(&t).await;
    assert!(!disabled_diag.available);
    assert_eq!(
        disabled_diag.reason,
        AppAvailabilityReason::DisabledInSettings
    );
}

/// The real driver through the engine: TextEdit bound, observed and typed into. Needs
/// GOAT2_CUA_DRIVER and Accessibility for the app running the test; TextEdit is opened with
/// a new document first (open -n, goat-cu #338).
#[tokio::test]
#[ignore = "real macOS desktop: needs GOAT2_CUA_DRIVER and Accessibility for the launching app"]
async fn textedit_through_the_engine() {
    let state = tempfile::tempdir().unwrap();
    let launch = DriverLaunch::from_env(state.path().join("cua")).expect("GOAT2_CUA_DRIVER");
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
    let engine = CuaAppEngine::new(Some(launch), None, desk.clone());
    let textedit_pids = |value: &Value| -> BTreeSet<u64> {
        value["apps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|a| a["bundle_id"] == "com.apple.TextEdit")
            .filter_map(|a| a["pid"].as_u64())
            .collect()
    };
    let list_apps = || engine.call(ctx(None, None), AppMethod::ListApps, json!({}));
    let before = textedit_pids(&list_apps().await.expect("list_apps").value);
    // A document of its own, so the new instance opens a document window (with nothing to
    // restore, TextEdit opens an open panel instead).
    let doc = state.path().join("goat-engine-live.txt");
    std::fs::write(&doc, "before").unwrap();
    std::process::Command::new("open")
        .args(["-n", "-a", "TextEdit"])
        .arg(&doc)
        .status()
        .unwrap();
    // Bounded wait (10 s) for the process this test opened and its window (TextEdit lists
    // under its localized name; other instances are left alone).
    let started = std::time::Instant::now();
    let (pid, window_id) = loop {
        if started.elapsed() > Duration::from_secs(10) {
            // Leave no instance behind on this path either.
            for pid in
                textedit_pids(&list_apps().await.expect("list_apps").value).difference(&before)
            {
                let _ = std::process::Command::new("kill")
                    .args(["-9", &pid.to_string()])
                    .status();
            }
            panic!("the TextEdit this test opened never showed a window");
        }
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(250)).await;
        let Some(pid) = textedit_pids(&list_apps().await.expect("list_apps").value)
            .difference(&before)
            .next()
            .copied()
        else {
            continue;
        };
        let windows = engine
            .call(ctx(None, None), AppMethod::ListWindows, json!({}))
            .await
            .expect("list_windows");
        if let Some(window_id) = windows.value["windows"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|w| {
                // The document window, once it is on screen (a placeholder with empty
                // bounds comes first).
                w["pid"].as_u64() == Some(pid)
                    && w["layer"] == 0
                    && w["is_on_screen"] == true
                    && w["bounds"]["width"]
                        .as_f64()
                        .is_some_and(|width| width > 0.0)
            })
            .and_then(|w| w["window_id"].as_u64())
        {
            break (pid, window_id);
        }
    };
    /// Kills the instance this test opened however the test ends (a panic included).
    struct KillOnDrop(u64);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = std::process::Command::new("kill")
                .args(["-9", &self.0.to_string()])
                .status();
        }
    }
    let _kill = KillOnDrop(pid);
    async {
        let bound = engine
            .call(
                ctx(None, None),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": window_id}),
            )
            .await
            .expect("bind_app");
        assert_eq!(bound.value["binding"]["pid"].as_u64(), Some(pid));
        let target = json!({"id": "t1", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1});
        let at = |call_id| {
            let mut c = ctx(
                Some(AppBinding { pid: pid as i64, window_id }),
                Some(target.clone()),
            );
            c.call_id = call_id;
            c
        };
        let observed = engine
            .call(at(2), AppMethod::GetWindowState, json!({}))
            .await
            .expect("observe");
        assert!(observed.value.is_object());
        let typed = engine
            .call(at(3), AppMethod::TypeText, json!({"text": "GOAT engine"}))
            .await
            .expect("type_text");
        eprintln!("typed: {} ({:?})", typed.value, typed.effect);
        assert_ne!(typed.effect, Effect::NotSent, "{:?}", typed.value);
        // app.verifyState without a condition is the same read as app.observe.
        let verified = engine
            .call(at(4), AppMethod::VerifyState, json!({}))
            .await
            .expect("verify_state");
        assert!(verified.value["observationId"].is_string(), "{}", verified.value);
        // app.waitFor: the text area exists (nothing sent).
        let waited = engine
            .call(
                at(4),
                AppMethod::WaitFor,
                json!({"role": "AXTextArea", "timeoutMs": 2000}),
            )
            .await
            .expect("wait_for");
        assert_eq!(waited.effect, Effect::NotSent);
        assert_eq!(waited.value["met"], true, "{}", waited.value);
        // select_text on the text area of that read.
        let area = verified.value["elements"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|e| e["role"] == "AXTextArea")
            .unwrap_or_else(|| panic!("a text area in {}", verified.value));
        let element_ref = area["ref"].clone();
        let selected = engine
            .call(
                at(5),
                AppMethod::SelectText,
                json!({"elementRef": element_ref, "text": "GOAT engine"}),
            )
            .await
            .expect("select_text");
        eprintln!("select_text: {} ({:?})", selected.value, selected.effect);
        assert_ne!(selected.effect, Effect::NotSent, "{:?}", selected.value);
    }
    .await;
}
