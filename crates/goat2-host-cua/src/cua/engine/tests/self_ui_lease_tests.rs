// Leases on GOAT's own window, through the calls an agent makes (engine/self_ui.rs).

#[cfg(unix)]
use crate::cua::self_ui_lease::tests::HARD_IDS;
use crate::cua::self_ui_lease::tests::{FRAME, FakeWindows, ROUTE, Recorded};
use crate::cua::self_ui_lease::{SelfUiLeaseBoundary, SelfUiNow, SelfUiWindowRole};
#[cfg(unix)]
use crate::cua::self_ui_lease::{SelfUiReading, SelfUiZone};

fn self_ui_now() -> SelfUiNow {
    SelfUiNow {
        wall_ms: now_ms(),
        steady: std::time::Instant::now(),
    }
}

/// Window 7 of thread-a bound as GOAT's own, with a lease that covers it.
async fn leased_goat_window(engine: &mut CuaAppEngine) -> (Arc<FakeWindows>, Arc<Recorded>) {
    let events = Arc::new(Recorded::default());
    let windows = FakeWindows::isolated("offer-1");
    engine.set_self_ui_leases(Arc::new(SelfUiLeaseBoundary::with_telemetry(events.clone())));
    engine.inner.lock().await.bindings.insert(
        (ThreadId::new("thread-a"), 43, 7),
        ("si.goat.goat2".into(), Some("si.goat.goat2".into())),
    );
    engine.self_ui_leases().turn_on(windows.clone());
    accept_lease(engine);
    (windows, events)
}

fn accept_lease(engine: &CuaAppEngine) {
    let leases = engine.self_ui_leases();
    let offer = leases
        .prepare_offer(
            "offer-1",
            &ThreadId::new("thread-a"),
            7,
            &[ROUTE],
            &[FRAME],
            Duration::from_secs(300),
            self_ui_now(),
        )
        .unwrap();
    leases
        .grant("offer-1", &offer.hash(), self_ui_now())
        .unwrap();
}

fn goat_ctx() -> AppCallCtx {
    let mut c = bound_ctx();
    c.binding = Some(AppBinding {
        pid: 43,
        window_id: 7,
    });
    c
}

async fn refused_click(engine: &CuaAppEngine) -> (&'static str, Option<String>) {
    let error = engine
        .call(goat_ctx(), AppMethod::Click, json!({"x": 5, "y": 5}))
        .await
        .unwrap_err();
    assert!(error.nothing_sent());
    (error.code(), error.detail().map(|d| d.as_str().to_owned()))
}

fn lease_refused(why: &str) -> (&'static str, Option<String>) {
    ("self_ui_lease_refused", Some(why.to_owned()))
}

#[tokio::test]
async fn self_ui_leases_are_off_and_goat_answers_app_excluded() {
    let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
    assert!(!engine.self_ui_leases().is_on());
    engine.inner.lock().await.bindings.insert(
        (ThreadId::new("thread-a"), 43, 7),
        ("si.goat.goat2".into(), Some("si.goat.goat2".into())),
    );
    assert_eq!(refused_click(&engine).await, ("app_excluded", None));
}

/// The lease is a reason, never a permission: GOAT's own window stays refused and the driver is never
/// told to admit GOAT.
#[tokio::test]
async fn a_call_its_lease_covers_is_still_app_excluded() {
    let desk = Arc::new(Desk::default());
    let mut engine = CuaAppEngine::new(None, None, desk.clone());
    let (_windows, events) = leased_goat_window(&mut engine).await;
    assert_eq!(refused_click(&engine).await, ("app_excluded", None));
    assert_eq!(events.0.lock().unwrap()[0].outcome, "in_scope");
    assert!(engine.inner.lock().await.admitted.is_empty());
    assert!(desk.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_primary_window_and_a_stopped_lease_refuse_through_the_engine() {
    let mut engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
    let (windows, _events) = leased_goat_window(&mut engine).await;
    windows.change(|surface| surface.role = SelfUiWindowRole::Primary);
    assert_eq!(
        refused_click(&engine).await,
        lease_refused("primary_window")
    );

    // Every event that ends a lease, each with a fresh one.
    for event in [
        "turn_end",
        "lock",
        "stop",
        "disabled",
        "driver_drop",
        "thread_cleared",
    ] {
        let mut engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
        let _kept = leased_goat_window(&mut engine).await;
        match event {
            "turn_end" => {
                engine
                    .on_turn_ended("thread-a", 1, TurnEndReason::SubagentStop)
                    .await;
                assert_eq!(
                    refused_click(&engine).await,
                    ("app_excluded", None),
                    "a subagent's end"
                );
                engine
                    .on_turn_ended("thread-a", 2, TurnEndReason::Stop)
                    .await;
                engine.inner.lock().await.bindings.insert(
                    (ThreadId::new("thread-a"), 43, 7),
                    ("si.goat.goat2".into(), Some("si.goat.goat2".into())),
                );
            }
            "lock" => {
                engine.on_session_lock(true, &[]).await;
                engine.on_session_lock(false, &[]).await;
            }
            "stop" => {
                engine.emergency_stop_all("test").await;
                assert!(engine.resume_from_emergency_stop());
            }
            "disabled" => engine.stop_for_disabled().await,
            "driver_drop" => engine.record_driver_drop().await,
            _ => AppEngine::clear_thread_cursors(&engine, "thread-a"),
        }
        assert_eq!(
            refused_click(&engine).await,
            lease_refused("lease_revoked"),
            "{event}"
        );
    }
}

#[tokio::test]
async fn other_excluded_apps_and_remote_callers_never_reach_a_lease() {
    let mut engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
    let (windows, events) = leased_goat_window(&mut engine).await;
    windows.show("settings/vault", &[FRAME]);
    // Window 7 is GOAT's, but the binding says the refused app was another one.
    engine.inner.lock().await.bindings.insert(
        (ThreadId::new("thread-a"), 43, 7),
        (
            "com.apple.keychainaccess".into(),
            Some("com.apple.keychainaccess".into()),
        ),
    );
    assert_eq!(refused_click(&engine).await, ("app_excluded", None));

    let (thread, run) = goat2_contracts::remote_app_owner_ids("node-a", "thr_on_a", "run_on_a");
    engine.inner.lock().await.bindings.insert(
        (ThreadId::new(thread.clone()), 43, 7),
        ("si.goat.goat2".into(), Some("si.goat.goat2".into())),
    );
    let mut remote = goat_ctx();
    remote.thread = ThreadId::new(thread);
    remote.run_id = RunId::new(run);
    let error = engine
        .call(remote, AppMethod::Click, json!({"x": 5, "y": 5}))
        .await
        .unwrap_err();
    assert_eq!(error.code(), "app_excluded");
    assert!(events.0.lock().unwrap().is_empty(), "neither was judged");
}

/// bind_app is where an agent meets the refusal in practice: a GOAT window is refused before it is bound.
#[cfg(unix)]
#[tokio::test]
async fn binding_goats_own_window_refuses_in_every_zone_and_is_audited() {
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
    let (mut engine, _dir) = audit_engine_with_fake_driver(desk.clone()).await;
    let (windows, events) = leased_goat_window(&mut engine).await;
    let bind = async |args: Value| {
        let mut c = startup_ctx();
        c.binding = None;
        engine.call(c, AppMethod::BindApp, args).await.unwrap_err()
    };
    let goat = json!({"bundle_id": "si.goat.goat2", "window_id": 7});
    let mut zones = Vec::new();
    for (zone, ids) in HARD_IDS {
        windows.show(ids[0], &[FRAME]);
        let error = bind(goat.clone()).await;
        assert_eq!(error.code(), "self_ui_hard_excluded", "{zone}");
        assert_eq!(error.detail().map(|d| d.as_str()), Some(zone.as_str()));
        assert_eq!(error.recovery_action(), Some("ask_user"));
        assert!(error.nothing_sent());
        zones.push(*zone);
    }
    assert_eq!(zones, SelfUiZone::ALL);
    assert_eq!(events.0.lock().unwrap().len(), 9);
    let audit = serde_json::to_string(&*desk.audit_records.lock().unwrap()).unwrap();
    assert_eq!(audit.matches("self_ui_hard_excluded").count(), 9, "{audit}");
    assert_eq!(audit.matches("\"excluded\"").count(), 9, "{audit}");
    assert!(!engine.inner.lock().await.admitted.contains("si.goat.goat2"));

    // Another app's name beside GOAT's window id is that app's refusal.
    for args in [
        json!({"bundle_id": "com.apple.keychainaccess", "window_id": 7}),
        json!({"bundle_id": "si.goat.goat2.computer-use", "window_id": 7}),
        json!({"name": "1Password", "window_id": 7}),
        json!({"bundle_id": "si.goat.goat2", "window_id": 8}),
        json!({"bundle_id": "si.goat.goat2", "window_id": 0}),
    ] {
        let code = bind(args.clone()).await.code();
        assert!(!code.starts_with("self_ui"), "{args}: {code}");
    }
    let launch = engine
        .call(
            startup_ctx(),
            AppMethod::LaunchApp,
            json!({"bundle_id": "si.goat.goat2"}),
        )
        .await
        .unwrap_err();
    assert_eq!(launch.code(), "app_excluded");
    *windows.0.lock().unwrap() = SelfUiReading::NotGoat;
    assert_eq!(bind(goat).await.code(), "app_excluded");
    assert_eq!(
        events.0.lock().unwrap().len(),
        9,
        "none of these was judged"
    );
}

/// Which app a refused bind named, by each way an agent can name one.
#[tokio::test]
async fn a_refused_bind_is_goats_only_when_goat_was_named() {
    let mut engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
    let _kept = leased_goat_window(&mut engine).await;
    let refused = |effect| AppError::new("app_excluded", "GOAT never controls this app.", effect);
    let mut c = ctx(None, None);
    c.deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    _kept.0.show("settings/vault", &[FRAME]);
    for (args, judged) in [
        (json!({"window_id": 7}), true),
        (
            json!({"windowId": 7, "bundleId": "si.goat.goat2.nightly"}),
            true,
        ),
        (json!({"windowId": 7, "name": "GOAT 2 (Dev)"}), true),
        (
            json!({"windowId": 7, "bundleId": r"C:\Apps\GOAT 2.exe."}),
            true,
        ),
        (
            json!({"windowId": 7, "bundleId": r"C:\Apps\GOAT 2.exe::$DATA"}),
            true,
        ),
        (
            json!({"windowId": 7, "bundleId": "/opt/goat/goat2-desktop"}),
            true,
        ),
        (
            json!({"windowId": 7, "bundleId": "/opt/goat/goat2-host"}),
            false,
        ),
        (
            json!({"windowId": 7, "bundleId": "com.trycua.driver"}),
            false,
        ),
        (json!({"windowId": 7, "name": "System Settings"}), false),
        (json!({"windowId": 7, "name": "GOAT 2 Host"}), false),
        (json!({"windowId": 7, "name": ""}), true),
        (json!({"bundleId": "si.goat.goat2"}), false),
    ] {
        let error = engine
            .explain_self_ui_refusal(&c, AppMethod::BindApp, &args, refused(Effect::NotSent))
            .await;
        let expected = if judged {
            "self_ui_hard_excluded"
        } else {
            "app_excluded"
        };
        assert_eq!(error.code(), expected, "{args}");
    }
    // A call that may have done something keeps its own error and its own effect.
    for effect in [Effect::Unknown, Effect::Started] {
        let error = engine
            .explain_self_ui_refusal(
                &c,
                AppMethod::BindApp,
                &json!({"window_id": 7}),
                refused(effect),
            )
            .await;
        assert_eq!((error.code(), error.effect()), ("app_excluded", effect));
    }
    let other = AppError::new("app_denied", "Denied.", Effect::NotSent);
    let error = engine
        .explain_self_ui_refusal(&c, AppMethod::BindApp, &json!({"window_id": 7}), other)
        .await;
    assert_eq!(error.code(), "app_denied");
}

/// The desk lost track of revoked approvals, so everything a person allowed ends, leases included.
#[tokio::test]
async fn a_desk_that_revokes_everything_ends_the_lease() {
    struct RevokesAll(std::sync::atomic::AtomicBool);
    #[async_trait]
    impl ApprovalDesk for RevokesAll {
        async fn ask(&self, _: &ThreadId, _: &RunId, _: &str) -> Result<(), ()> {
            Err(())
        }
        async fn answer(&self, _: &ThreadId, _: &RunId, _: &str) -> Option<AppAnswer> {
            None
        }
        fn take_revoke_all(&self) -> bool {
            self.0.swap(false, std::sync::atomic::Ordering::SeqCst)
        }
    }
    let desk = Arc::new(RevokesAll(false.into()));
    let mut engine = CuaAppEngine::new(None, None, desk.clone());
    let _kept = leased_goat_window(&mut engine).await;
    assert_eq!(refused_click(&engine).await, ("app_excluded", None));
    desk.0.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(refused_click(&engine).await, lease_refused("lease_revoked"));
}

/// The app a refused bind named is read the way bind_app reads it: an empty bundle id gives way to the other
/// spelling, and a mentioned app is the app even when the call names GOAT's window id.
#[tokio::test]
async fn a_bind_of_another_app_is_never_taken_for_goats() {
    use goat2_host_screen::screen::{AppBindingHint, WindowBindingHint};
    let mut engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
    let _kept = leased_goat_window(&mut engine).await;
    _kept.0.show("settings/vault", &[FRAME]);
    let mut c = ctx(None, None);
    let app = |id: &str, bundle: &str| AppBindingHint {
        mention_id: id.into(),
        app_bundle_id: bundle.into(),
        name: None,
    };
    let window = |id: &str, bundle: &str| WindowBindingHint {
        mention_id: id.into(),
        app_bundle_id: bundle.into(),
        window_id: "7".into(),
        app_name: None,
        window_title: None,
    };
    c.binding_hints.apps = vec![
        app("vault-app", "com.apple.keychainaccess"),
        app("goat-app", "si.goat.goat2"),
    ];
    c.binding_hints.windows = vec![
        window("vault-window", "com.apple.keychainaccess"),
        window("goat-window", "si.goat.goat2"),
    ];
    for (args, judged) in [
        (
            json!({"bundle_id": "", "bundleId": "com.apple.keychainaccess", "windowId": 7}),
            false,
        ),
        (
            json!({"bundle_id": "", "bundleId": "si.goat.goat2", "windowId": 7}),
            true,
        ),
        (
            json!({"bundle_id": 5, "bundleId": "com.apple.keychainaccess", "windowId": 7}),
            false,
        ),
        (json!({"mentionId": "vault-app", "windowId": 7}), false),
        (json!({"mention_id": "vault-app", "window_id": 7}), false),
        (json!({"mentionId": "goat-app", "windowId": 7}), true),
        (json!({"mentionId": "vault-window"}), false),
        (json!({"mentionId": "goat-window"}), true),
        (json!({"mentionId": "unknown", "windowId": 7}), false),
    ] {
        let error = AppError::new(
            "app_excluded",
            "GOAT never controls this app.",
            Effect::NotSent,
        );
        let error = engine
            .explain_self_ui_refusal(&c, AppMethod::BindApp, &args, error)
            .await;
        let expected = if judged {
            "self_ui_hard_excluded"
        } else {
            "app_excluded"
        };
        assert_eq!(error.code(), expected, "{args}");
    }
}
