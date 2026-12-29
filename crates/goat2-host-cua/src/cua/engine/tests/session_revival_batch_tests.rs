#[cfg(unix)]
async fn df704_rig(handler: &str) -> (DriverRig, u64) {
    let rig = DriverRig::plain_with(Arc::new(Desk::default()), |dir| {
        format!(
            r#"
        state_path = {state_file:?}
        def load_state():
            return json.load(open(state_path)) if os.path.exists(state_path) else {{"starts": 0, "list_apps": 0}}
        def save_state(st):
            json.dump(st, open(state_path, "w"))
{handler}
"#,
            state_file = dir.join("state.json").display().to_string(),
        )
    });
    wait_fake_driver_startup(
        &rig.log,
        rig.engine
            .call(startup_ctx(), AppMethod::ListApps, json!({})),
    )
    .await
    .expect("first list_apps");
    let gen1 = rig.engine.inner.lock().await.generation;
    (rig, gen1)
}

#[cfg(unix)]
#[tokio::test]
async fn df704_session_ended_revives_via_start_session_with_generation_scoped_label() {
    let (rig, gen1) = df704_rig(r#"
        if name == "start_session":
            st = load_state(); st["starts"] += 1; save_state(st)
            reply_ok(req_id, {"session": args.get("session", "")}); handled = True
        elif name == "list_apps":
            st = load_state(); st["list_apps"] += 1; save_state(st)
            if st["list_apps"] == 2 and st["starts"] < 2:
                reply_err(req_id, {"status": "refused", "effect": "refused", "refusal": {"code": "session_ended"}}, "session ended"); handled = True
"#).await;

    rig.engine
        .call(ctx(None, None), AppMethod::ListApps, json!({}))
        .await
        .expect("revives via start_session");
    assert_eq!(rig.engine.inner.lock().await.generation, gen1);
    let starts: Vec<String> = read_jsonl(&rig.log)
        .into_iter()
        .filter(|e| e["tool"] == "start_session")
        .filter_map(|e| e["args"]["session"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(starts, vec!["goat-host-1", "goat-host-1"]);
}

#[cfg(unix)]
const DF704_FAILED_REVIVAL_HANDLER: &str = r#"
        if name == "start_session":
            st = load_state(); st["starts"] += 1; save_state(st)
            if st["starts"] == 2:
                reply_err(req_id, {"status": "refused", "effect": "refused", "refusal": {"code": "session_ended"}}, "cannot revive"); handled = True
        elif name == "list_apps":
            st = load_state(); st["list_apps"] += 1; save_state(st)
            if st["list_apps"] == 2:
                reply_err(req_id, {"status": "refused", "effect": "refused", "refusal": {"code": "session_ended"}}, "session ended"); handled = True
"#;

#[cfg(unix)]
#[tokio::test]
async fn df704_session_ended_recycles_driver_when_revival_fails_and_no_other_thread_in_flight() {
    let (rig, gen1) = df704_rig(DF704_FAILED_REVIVAL_HANDLER).await;

    let err = rig
        .engine
        .call(ctx(None, None), AppMethod::ListApps, json!({}))
        .await
        .expect_err("revival fails");
    assert_eq!(err.recovery_action(), Some("retry"));
    assert!(rig.engine.inner.lock().await.driver.is_none());

    rig.engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .expect("succeeds after recycle");
    assert_eq!(rig.engine.inner.lock().await.generation, gen1 + 1);
    let starts: Vec<String> = read_jsonl(&rig.log)
        .into_iter()
        .filter(|e| e["tool"] == "start_session")
        .filter_map(|e| e["args"]["session"].as_str().map(str::to_owned))
        .collect();
    assert_eq!(starts, vec!["goat-host-1", "goat-host-1", "goat-host-2"]);
}

#[cfg(unix)]
#[tokio::test]
async fn df704_drain_guard_defers_driver_recycle_while_another_thread_is_in_flight() {
    let (rig, gen1) = df704_rig(DF704_FAILED_REVIVAL_HANDLER).await;

    let other_guard = InFlightGuard::enter(
        &rig.engine.in_flight_calls,
        &rig.engine.in_flight_threads,
        ThreadId("thread-other".into()),
        rig.engine.activity_handle(),
    );
    rig.engine
        .call(ctx(None, None), AppMethod::ListApps, json!({}))
        .await
        .expect_err("revival failed");
    assert!(rig.engine.inner.lock().await.driver.is_some());
    assert_eq!(rig.engine.inner.lock().await.generation, gen1);

    drop(other_guard);
    rig.engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .expect("recycles after drain");
    assert_eq!(rig.engine.inner.lock().await.generation, gen1 + 1);
}

#[cfg(unix)]
#[tokio::test]
async fn df704_protocol_errors_session_required_and_transport_lease_required_never_revive_or_recycle()
 {
    let (rig, gen1) = df704_rig(r#"
        if name == "list_apps":
            st = load_state(); st["list_apps"] += 1; save_state(st)
            if st["list_apps"] == 2:
                reply_err(req_id, {"status": "refused", "effect": "refused", "refusal": {"code": "session_required"}}, "session required"); handled = True
            elif st["list_apps"] == 3:
                reply_err(req_id, {"status": "refused", "effect": "refused", "refusal": {"code": "transport_lease_required"}}, "lease required"); handled = True
"#).await;

    for _ in 0..2 {
        rig.engine
            .call(ctx(None, None), AppMethod::ListApps, json!({}))
            .await
            .expect_err("protocol error");
        assert!(rig.engine.inner.lock().await.driver.is_some());
        assert_eq!(rig.engine.inner.lock().await.generation, gen1);
    }
    assert_eq!(
        read_jsonl(&rig.log)
            .iter()
            .filter(|e| e["tool"] == "start_session")
            .count(),
        1
    );
}

#[test]
fn non_bundled_service_host_missing_driver_error_names_its_typed_cause() {
    let standalone = std::path::Path::new("/Users/example/.local/bin/goat2-host");
    let cause = DriverMissingCause::classify(
        Some(standalone),
        crate::cua::provision::TargetPlatform::current(),
    );
    assert_ne!(cause, DriverMissingCause::Unknown);
    let err = CuaAppEngine::missing_driver_error(Some(standalone), None, true);
    assert_eq!(
        (err.code(), err.effect(), err.message(), err.next_step()),
        (
            "computer_use_driver_missing",
            Effect::NotSent,
            cause.message(),
            Some(cause.next_step())
        )
    );
    assert!(
        !err.message()
            .contains("This build has no computer use driver.")
    );
    assert!(!err.next_step().unwrap_or_default().contains("GOAT2_CUA_"));

    let with_detail =
        CuaAppEngine::missing_driver_error(Some(standalone), Some("outside app bundle"), true);
    assert_eq!(
        (with_detail.code(), with_detail.message()),
        ("computer_use_driver_missing", cause.message())
    );

    let synthetic = CuaAppEngine::missing_driver_error(None, None, false);
    assert_eq!(
        (synthetic.code(), synthetic.message()),
        (
            "computer_use_driver_missing",
            "This build has no computer use driver."
        )
    );
}

#[test]
fn c1_per_input_rpc_deadline_caps_at_12s_and_extends_for_hold_ms() {
    let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
    assert_eq!(engine.input_rpc_timeout(), Duration::from_secs(12));
    let now = tokio::time::Instant::now();
    let long_cell = now + Duration::from_secs(60);
    assert_eq!(
        engine.capped_input_rpc_deadline(now, long_cell, &json!({"key": "a"})),
        now + Duration::from_secs(12)
    );
    let short_cell = now + Duration::from_secs(3);
    assert_eq!(
        engine.capped_input_rpc_deadline(now, short_cell, &json!({"key": "a"})),
        short_cell
    );
    assert_eq!(
        engine.capped_input_rpc_deadline(now, long_cell, &json!({"key": "a", "duration_ms": 5000})),
        now + Duration::from_secs(17)
    );
    assert_eq!(
        engine.capped_input_rpc_deadline(now, long_cell, &json!({"steps": [{"tool": "press_key", "args": {"key": "a", "duration_ms": 2000}}, {"tool": "press_key", "args": {"key": "b", "duration_ms": 3000}}]})),
        now + Duration::from_secs(17)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn c1_stuck_input_rpc_times_out_at_per_input_cap_before_long_cell_deadline() {
    let rig = DriverRig::bound_with(|dir| {
        format!(
            r#"
        if name == "press_key":
            open({received:?}, "w").write(str(os.getpid()))
            time.sleep(120)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
            handled = True
"#,
            received = dir.join("calls.stuck-received").display().to_string(),
        )
    })
    .await;
    let received = rig.dir.path().join("calls.stuck-received");

    rig.engine
        .set_input_rpc_timeout_for_test(Duration::from_millis(1500));
    let mut c = bound_ctx();
    c.deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let started = std::time::Instant::now();
    let call = rig.engine.call(c, AppMethod::PressKey, json!({"key": "a"}));
    tokio::pin!(call);
    let marker_wait = tokio::time::timeout(Duration::from_secs(10), async {
        while !received.exists() {
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    tokio::select! {
        biased;
        res = &mut call => panic!("press_key ended before marker written: {res:?}"),
        seen = marker_wait => seen.expect("fake driver must receive press_key"),
    }
    let err = call.await.expect_err("stuck input times out at cap");
    assert_eq!(
        (err.code(), err.effect()),
        ("unknown_outcome", Effect::Unknown)
    );
    assert!(started.elapsed() < Duration::from_secs(15));
    assert!(rig.engine.inner.lock().await.timeout_suspect);
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn c2_macos_windowless_app_handle_supports_invoke_menu_without_window_id_and_refuses_windowed_calls()
 {
    let extra = r#"
        if name == "list_windows":
            reply_ok(req_id, {"windows": []}); handled = True
        elif name == "invoke_menu":
            reply_ok(req_id, {"status": "ok", "dispatched": True, "effect": "confirmed", "invoked": True}); handled = True
"#;
    let rig = DriverRig::plain(extra, desk_with(Some(AppAnswer::AlwaysAllow)));
    let bound = wait_fake_driver_startup(
        &rig.log,
        rig.engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 0}),
        ),
    )
    .await
    .expect("windowless bind");
    assert_eq!(
        (
            &bound.value["windowId"],
            &bound.value["hasWindow"],
            &bound.value["binding"]["windowId"]
        ),
        (&json!(0), &json!(false), &json!(0))
    );

    let mut wl_ctx = bound_ctx();
    wl_ctx.binding = Some(AppBinding {
        pid: 42,
        window_id: 0,
    });
    let menu_reply = rig
        .engine
        .call(
            wl_ctx.clone(),
            AppMethod::InvokeMenu,
            json!({"path": ["File", "New"]}),
        )
        .await
        .expect("invoke_menu");
    assert_eq!(menu_reply.effect, Effect::Started);

    let logged = read_jsonl(&rig.log);
    let menu_call = logged
        .iter()
        .find(|e| e["tool"] == "invoke_menu")
        .expect("invoke_menu logged");
    assert_eq!(menu_call["args"]["pid"], 42);
    assert!(menu_call["args"].get("window_id").is_none(), "{menu_call}");

    let obs_err = rig
        .engine
        .call(wl_ctx, AppMethod::GetAccessibilityTree, json!({}))
        .await
        .expect_err("refuses windowed");
    assert_eq!(
        (obs_err.code(), obs_err.effect()),
        ("target_missing", Effect::NotSent)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn c3_call_press_key_batch_dispatches_single_run_steps_rpc_with_ordered_receipts() {
    let extra = r#"
        if name == "run_steps":
            scope = args.get("app_scope")
            if not isinstance(scope, dict) or set(scope.keys()) - {"apps", "delivery"}:
                reply_err(req_id, {"code": "invalid_batch", "executed": 0, "detail": "unknown field in app_scope"})
            elif not isinstance(scope.get("apps"), list) or not scope["apps"]:
                reply_err(req_id, {"code": "invalid_batch", "executed": 0, "detail": "missing app_scope.apps"})
            else:
                steps = args.get("steps", [])
                reply_ok(req_id, {"ok": True, "total": len(steps), "executed": len(steps), "failed_step": None,
                    "steps": [{"index": i, "tool": "press_key", "ok": True, "effect": "confirmed", "ms": 2} for i in range(len(steps))]})
            handled = True
"#;
    let rig = DriverRig::bound(extra).await;
    let audit_before = rig.desk.audit_records.lock().unwrap().len();
    let outcomes = rig
        .engine
        .call_press_key_batch(&[
            (ctx_at(10), json!({"key": "a"})),
            (ctx_at(11), json!({"key": "b"})),
            (ctx_at(12), json!({"key": "c"})),
        ])
        .await
        .expect("C3 batch fast-path");
    assert_eq!(outcomes.len(), 3);
    for (idx, outcome) in outcomes.into_iter().enumerate() {
        let reply = outcome.expect("step ok");
        assert_eq!(
            (
                reply.effect,
                &reply.value["category"],
                &reply.value["result"]["stepIndex"],
                &reply.value["result"]["stepDurationMs"]
            ),
            (Effect::Started, &json!("confirmed"), &json!(idx), &json!(2))
        );
    }
    assert_eq!(
        rig.desk.audit_records.lock().unwrap().len() - audit_before,
        6
    );

    let logged = read_jsonl(&rig.log);
    let run_steps: Vec<&Value> = logged.iter().filter(|e| e["tool"] == "run_steps").collect();
    assert_eq!(run_steps.len(), 1);
    assert!(logged.iter().all(|e| e["tool"] != "press_key"));
    assert_eq!(
        (
            &run_steps[0]["args"]["pid"],
            &run_steps[0]["args"]["window_id"],
            &run_steps[0]["args"]["verify"]
        ),
        (&json!(42), &json!(7), &json!("checkpoint"))
    );
    assert_eq!(
        run_steps[0]["args"]["app_scope"],
        json!({"apps": ["com.apple.TextEdit"], "delivery": "background"})
    );
    assert_eq!(run_steps[0]["args"]["steps"].as_array().unwrap().len(), 3);
}

#[cfg(unix)]
#[tokio::test]
async fn c3_press_key_batch_respects_user_in_control_revocation_and_fail_closed_audit() {
    use goat2_host_screen::screen::live_control::{ControlAlive, ControlRevokedCallback};
    use std::sync::atomic::AtomicBool;
    let extra = r#"
        if name == "get_window_state":
            reply_win(req_id, bounds={"x": 0, "y": 0, "width": 600, "height": 400}); handled = True
        elif name == "run_steps":
            steps = args.get("steps", [])
            reply_ok(req_id, {"ok": True, "total": len(steps), "executed": len(steps), "failed_step": None,
                "steps": [{"index": i, "tool": "press_key", "ok": True, "ms": 1} for i in range(len(steps))]}); handled = True
"#;
    let rig = DriverRig::bound(extra).await;
    let hub = rig.engine.build_live_frames_hub();
    let tid = startup_ctx().thread;
    rig.engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");

    let batch = vec![
        (ctx_at(10), json!({"key": "a"})),
        (ctx_at(11), json!({"key": "b"})),
    ];

    // 1. user_in_control -> None, 0 run_steps.
    let on_revoked: ControlRevokedCallback = Arc::new(|_| {});
    hub.take_control(
        88,
        ControlAlive::from(Arc::new(AtomicBool::new(true))),
        &tid,
        on_revoked,
    )
    .await
    .expect("take_control");
    assert!(rig.engine.call_press_key_batch(&batch).await.is_none());
    hub.release_all_for_connection(88);

    // 2. Revoked approval -> None.
    *rig.desk.answer.lock().unwrap() = Some(AppAnswer::Deny);
    rig.desk
        .revoked
        .lock()
        .unwrap()
        .push((tid.clone(), "COM.APPLE.TEXTEDIT".into()));
    assert!(rig.engine.call_press_key_batch(&batch).await.is_none());

    // 3. Fail-closed pre-attempt desk.audit.
    *rig.desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let mut rebind_ctx = startup_ctx();
    rebind_ctx.run_id = RunId::new("run-2");
    rig.engine
        .call(
            rebind_ctx,
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        )
        .await
        .expect("rebind");
    let batch_run2: Vec<_> = batch
        .into_iter()
        .map(|(mut c, a)| {
            c.run_id = RunId::new("run-2");
            (c, a)
        })
        .collect();
    let next_audit = rig
        .desk
        .audit_calls
        .load(std::sync::atomic::Ordering::SeqCst)
        + 1;
    rig.desk
        .audit_fail_on
        .store(next_audit, std::sync::atomic::Ordering::SeqCst);
    let audit_outcomes = rig
        .engine
        .call_press_key_batch(&batch_run2)
        .await
        .expect("fail-closed audit");
    assert_eq!(audit_outcomes.len(), 2);
    for outcome in audit_outcomes {
        let err = outcome.expect_err("audit failure fails closed");
        assert_eq!(
            (err.code(), err.effect()),
            ("computer_audit_unavailable", Effect::NotSent)
        );
    }
    assert!(
        read_jsonl(&rig.log)
            .iter()
            .all(|e| e["tool"] != "run_steps")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn c3_press_key_batch_reports_unknown_outcome_for_siblings_when_no_failed_step() {
    let extra = r#"
        if name == "run_steps":
            send({"jsonrpc": "2.0", "id": req_id, "error": {"code": -32000, "message": "driver transport interrupted mid-batch"}}); handled = True
"#;
    let rig = DriverRig::bound(extra).await;
    let outcomes = rig
        .engine
        .call_press_key_batch(&[
            (ctx_at(10), json!({"key": "a"})),
            (ctx_at(11), json!({"key": "b"})),
            (ctx_at(12), json!({"key": "c"})),
        ])
        .await
        .expect("batch returns outcomes");
    assert_eq!(outcomes.len(), 3);
    assert_eq!(outcomes[0].as_ref().unwrap_err().effect(), Effect::Unknown);
    for (idx, outcome) in outcomes.iter().enumerate().skip(1) {
        let err = outcome.as_ref().expect_err("sibling errored");
        assert_eq!(
            (err.effect(), err.code()),
            (Effect::Unknown, "unknown_outcome"),
            "step {idx}"
        );
    }
}
