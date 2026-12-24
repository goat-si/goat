#[cfg(unix)]
#[tokio::test]
async fn df704_session_ended_revives_via_start_session_with_generation_scoped_label() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let state_file = dir.path().join("state.json");
    let extra = format!(
        r#"
        state_path = {state_file:?}
        def load_state():
            if os.path.exists(state_path):
                with open(state_path) as sf:
                    return json.load(sf)
            return {{"starts": 0, "list_apps": 0}}
        def save_state(st):
            with open(state_path, "w") as sf:
                json.dump(st, sf)
        if name == "start_session":
            st = load_state()
            st["starts"] += 1
            save_state(st)
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"session": args.get("session", "")}})}})
            handled = True
        elif name == "list_apps":
            st = load_state()
            st["list_apps"] += 1
            save_state(st)
            if st["list_apps"] == 2 and st["starts"] < 2:
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"status": "refused", "effect": "refused", "refusal": {{"code": "session_ended"}}}}, "session ended")}})
                handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "fake-driver-df704-revive", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let engine = CuaAppEngine::new(Some(launch), None, Arc::new(Desk::default()));

    let _ = wait_fake_driver_startup(
        &log,
        engine.call(startup_ctx(), AppMethod::ListApps, json!({})),
    )
    .await
    .expect("first list_apps succeeds");
    let gen1 = engine.inner.lock().await.generation;

    // Second list_apps hits `session_ended` -> Step 1 must revive via `start_session` on the
    // existing transport (same generation) with `goat-host-1` and recover cleanly!
    let _ = engine
        .call(ctx(None, None), AppMethod::ListApps, json!({}))
        .await
        .expect("DF-704: session_ended must revive via start_session and succeed");
    let gen2 = engine.inner.lock().await.generation;
    assert_eq!(
        gen2, gen1,
        "DF-704 Step 1: successful revival must reuse existing driver generation"
    );

    let logged: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let start_sessions: Vec<&str> = logged
        .iter()
        .filter(|e| e["tool"].as_str() == Some("start_session"))
        .filter_map(|e| e["args"]["session"].as_str())
        .collect();
    assert_eq!(
        start_sessions,
        vec!["goat-host-1", "goat-host-1"],
        "DF-704 Step 1 + Step 4: startup and revival must use generation-scoped label goat-host-1"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn df704_session_ended_recycles_driver_when_revival_fails_and_no_other_thread_in_flight() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let state_file = dir.path().join("state.json");
    let extra = format!(
        r#"
        state_path = {state_file:?}
        def load_state():
            if os.path.exists(state_path):
                with open(state_path) as sf:
                    return json.load(sf)
            return {{"starts": 0, "list_apps": 0}}
        def save_state(st):
            with open(state_path, "w") as sf:
                json.dump(st, sf)
        if name == "start_session":
            st = load_state()
            st["starts"] += 1
            save_state(st)
            # Initial startup (1st) and post-recycle startup (3rd) succeed; in-place revival (2nd) fails.
            if st["starts"] == 2:
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"status": "refused", "effect": "refused", "refusal": {{"code": "session_ended"}}}}, "cannot revive")}})
                handled = True
        elif name == "list_apps":
            st = load_state()
            st["list_apps"] += 1
            save_state(st)
            if st["list_apps"] == 2:
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"status": "refused", "effect": "refused", "refusal": {{"code": "session_ended"}}}}, "session ended")}})
                handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "fake-driver-df704-recycle", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let engine = CuaAppEngine::new(Some(launch), None, Arc::new(Desk::default()));

    let _ = wait_fake_driver_startup(
        &log,
        engine.call(startup_ctx(), AppMethod::ListApps, json!({})),
    )
    .await
    .expect("first list_apps succeeds");
    let gen1 = engine.inner.lock().await.generation;

    // Second call hits session_ended and revival start_session fails -> Step 2 drops cached driver.
    let err = engine
        .call(ctx(None, None), AppMethod::ListApps, json!({}))
        .await
        .expect_err("revival failure returns refusal so caller retries");
    assert_eq!(
        err.recovery_action(),
        Some("retry"),
        "DF-704 Step 4: session_ended must advise retry, not stop"
    );
    assert!(
        engine.inner.lock().await.driver.is_none(),
        "DF-704 Step 2: failed revival with no other thread in flight must recycle cached driver"
    );

    // Next call spawns generation 2 with session label `goat-host-2` and succeeds!
    let _ = engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .expect("call after recycle succeeds on fresh driver");
    let gen2 = engine.inner.lock().await.generation;
    assert_eq!(gen2, gen1 + 1, "driver generation must bump after recycle");

    let logged: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let start_sessions: Vec<&str> = logged
        .iter()
        .filter(|e| e["tool"].as_str() == Some("start_session"))
        .filter_map(|e| e["args"]["session"].as_str())
        .collect();
    assert_eq!(
        start_sessions,
        vec!["goat-host-1", "goat-host-1", "goat-host-2"],
        "DF-704 Step 4: recycled driver must receive fresh generation-scoped session goat-host-2"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn df704_drain_guard_defers_driver_recycle_while_another_thread_is_in_flight() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let state_file = dir.path().join("state.json");
    let extra = format!(
        r#"
        state_path = {state_file:?}
        def load_state():
            if os.path.exists(state_path):
                with open(state_path) as sf:
                    return json.load(sf)
            return {{"starts": 0, "list_apps": 0}}
        def save_state(st):
            with open(state_path, "w") as sf:
                json.dump(st, sf)
        if name == "start_session":
            st = load_state()
            st["starts"] += 1
            save_state(st)
            if st["starts"] == 2:
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"status": "refused", "effect": "refused", "refusal": {{"code": "session_ended"}}}}, "cannot revive")}})
                handled = True
        elif name == "list_apps":
            st = load_state()
            st["list_apps"] += 1
            save_state(st)
            if st["list_apps"] == 2:
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"status": "refused", "effect": "refused", "refusal": {{"code": "session_ended"}}}}, "session ended")}})
                handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "fake-driver-df704-drain", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let engine = CuaAppEngine::new(Some(launch), None, Arc::new(Desk::default()));

    let _ = wait_fake_driver_startup(
        &log,
        engine.call(startup_ctx(), AppMethod::ListApps, json!({})),
    )
    .await
    .expect("first list_apps succeeds");
    let gen1 = engine.inner.lock().await.generation;

    // Simulate another thread having an active in-flight call on this engine.
    let other_guard = InFlightGuard::enter(
        &engine.in_flight_calls,
        &engine.in_flight_threads,
        ThreadId("thread-other".into()),
        engine.activity_handle(),
    );

    let _err = engine
        .call(ctx(None, None), AppMethod::ListApps, json!({}))
        .await
        .expect_err("revival failed");
    assert!(
        engine.inner.lock().await.driver.is_some(),
        "DF-704 Step 2 drain guard: must NOT drop cached driver while another thread is in flight"
    );
    assert_eq!(engine.inner.lock().await.generation, gen1);

    // Once the other thread finishes, the next call recycles cleanly to generation 2.
    drop(other_guard);
    let _ = engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .expect("call after drain completes recycles cleanly to generation 2");
    assert_eq!(engine.inner.lock().await.generation, gen1 + 1);
}

#[cfg(unix)]
#[tokio::test]
async fn df704_protocol_errors_session_required_and_transport_lease_required_never_revive_or_recycle()
 {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let state_file = dir.path().join("state.json");
    let extra = format!(
        r#"
        state_path = {state_file:?}
        def load_state():
            if os.path.exists(state_path):
                with open(state_path) as sf:
                    return json.load(sf)
            return {{"list_apps": 0}}
        def save_state(st):
            with open(state_path, "w") as sf:
                json.dump(st, sf)
        if name == "list_apps":
            st = load_state()
            st["list_apps"] += 1
            save_state(st)
            if st["list_apps"] == 2:
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"status": "refused", "effect": "refused", "refusal": {{"code": "session_required"}}}}, "session required")}})
                handled = True
            elif st["list_apps"] == 3:
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"status": "refused", "effect": "refused", "refusal": {{"code": "transport_lease_required"}}}}, "lease required")}})
                handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "fake-driver-df704-proto", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let engine = CuaAppEngine::new(Some(launch), None, Arc::new(Desk::default()));

    let _ = wait_fake_driver_startup(
        &log,
        engine.call(startup_ctx(), AppMethod::ListApps, json!({})),
    )
    .await
    .expect("first list_apps succeeds");
    let gen1 = engine.inner.lock().await.generation;

    let _ = engine
        .call(ctx(None, None), AppMethod::ListApps, json!({}))
        .await
        .expect_err("session_required must return error without reviving");
    assert!(engine.inner.lock().await.driver.is_some());
    assert_eq!(engine.inner.lock().await.generation, gen1);

    let _ = engine
        .call(ctx(None, None), AppMethod::ListApps, json!({}))
        .await
        .expect_err("transport_lease_required must return error without reviving");
    assert!(engine.inner.lock().await.driver.is_some());
    assert_eq!(engine.inner.lock().await.generation, gen1);

    let logged: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let start_count = logged
        .iter()
        .filter(|e| e["tool"].as_str() == Some("start_session"))
        .count();
    assert_eq!(
        start_count, 1,
        "DF-704 Step 3: session_required and transport_lease_required must NEVER trigger start_session revival or driver recycle"
    );
}

#[test]
fn non_bundled_service_host_missing_driver_error_names_its_typed_cause() {
    let standalone = std::path::Path::new("/Users/example/.local/bin/goat2-host");
    let cause =
        DriverMissingCause::classify(Some(standalone), crate::cua::provision::TargetPlatform::current());
    assert_ne!(cause, DriverMissingCause::Unknown);
    let err = CuaAppEngine::missing_driver_error(Some(standalone), None, true);
    assert_eq!(err.code(), "computer_use_driver_missing");
    assert_eq!(err.effect(), Effect::NotSent);
    assert_eq!(err.message(), cause.message());
    assert_eq!(err.next_step(), Some(cause.next_step()));
    assert!(
        !err.message()
            .contains("This build has no computer use driver."),
        "non-bundled host must not emit misleading build-has-no-driver text"
    );
    // Packaged hosts ignore environment overrides, so the advice never names them.
    assert!(!err.next_step().unwrap_or_default().contains("GOAT2_CUA_"));

    let with_detail = CuaAppEngine::missing_driver_error(
        Some(standalone),
        Some(
            "goat2-host is running outside a GOAT 2 app bundle, so no bundled Computer Use helper is available here.",
        ),
        true,
    );
    assert_eq!(with_detail.code(), "computer_use_driver_missing");
    assert_eq!(with_detail.message(), cause.message());

    // Synthetic test engine (no data_dir, no diagnostic) preserves default message.
    let synthetic = CuaAppEngine::missing_driver_error(None, None, false);
    assert_eq!(synthetic.code(), "computer_use_driver_missing");
    assert_eq!(
        synthetic.message(),
        "This build has no computer use driver."
    );
}

#[test]
fn c1_per_input_rpc_deadline_caps_at_12s_and_extends_for_hold_ms() {
    let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
    assert_eq!(engine.input_rpc_timeout(), Duration::from_secs(12));
    let now = tokio::time::Instant::now();
    let long_cell = now + Duration::from_secs(60);
    let capped = engine.capped_input_rpc_deadline(now, long_cell, &json!({"key": "a"}));
    assert_eq!(capped, now + Duration::from_secs(12));

    let short_cell = now + Duration::from_secs(3);
    assert_eq!(
        engine.capped_input_rpc_deadline(now, short_cell, &json!({"key": "a"})),
        short_cell
    );

    let held =
        engine.capped_input_rpc_deadline(now, long_cell, &json!({"key": "a", "duration_ms": 5000}));
    assert_eq!(held, now + Duration::from_secs(17));

    let batch_held = engine.capped_input_rpc_deadline(
        now,
        long_cell,
        &json!({"steps": [{"tool": "press_key", "args": {"key": "a", "duration_ms": 2000}}, {"tool": "press_key", "args": {"key": "b", "duration_ms": 3000}}]}),
    );
    assert_eq!(batch_held, now + Duration::from_secs(17));
}

#[cfg(unix)]
#[tokio::test]
async fn c1_stuck_input_rpc_times_out_at_per_input_cap_before_long_cell_deadline() {
    let dir = tempfile::Builder::new()
        .prefix("cua-c1-cap-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let received = log.with_extension("stuck-received");
    let extra = format!(
        r#"
        if name == "press_key":
            with open({received:?}, "w") as marker:
                marker.write(str(os.getpid()))
            time.sleep(120)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
            handled = True
"#,
        received = received.display().to_string(),
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "c1-cap-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind");

    // Cap per-input RPC timeout to 1.5s while the cell deadline is 60s away.
    engine.set_input_rpc_timeout_for_test(Duration::from_millis(1500));
    let mut ctx = bound_ctx();
    ctx.deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let started = std::time::Instant::now();
    let call = engine.call(ctx, AppMethod::PressKey, json!({"key": "a"}));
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
    let err = call
        .await
        .expect_err("stuck input must time out at per-input cap");
    let elapsed = started.elapsed();
    assert_eq!(err.code(), "unknown_outcome");
    assert_eq!(err.effect(), Effect::Unknown);
    assert!(
        elapsed < Duration::from_secs(15),
        "per-input cap must return well before 60s cell deadline, took {elapsed:?}"
    );
    assert!(engine.inner.lock().await.timeout_suspect);
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn c2_macos_windowless_app_handle_supports_invoke_menu_without_window_id_and_refuses_windowed_calls()
 {
    let dir = tempfile::Builder::new()
        .prefix("cua-c2-wl-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "list_windows":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"windows": []})})
            handled = True
        elif name == "invoke_menu":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"status": "ok", "dispatched": True, "effect": "confirmed", "invoked": True})})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "c2-wl-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    let bound = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 0}),
        ),
    )
    .await
    .expect("windowless bind on macOS succeeds");
    assert_eq!(bound.value["windowId"], 0);
    assert_eq!(bound.value["hasWindow"], false);
    assert_eq!(bound.value["binding"]["windowId"], 0);

    let mut wl_ctx = bound_ctx();
    wl_ctx.binding = Some(crate::screen::app_port::AppBinding {
        pid: 42,
        window_id: 0,
    });
    let menu_reply = engine
        .call(
            wl_ctx.clone(),
            AppMethod::InvokeMenu,
            json!({"path": ["File", "New"]}),
        )
        .await
        .expect("invoke_menu works on macOS windowless handle");
    assert_eq!(menu_reply.effect, Effect::Started);

    let logged: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let menu_call = logged
        .iter()
        .find(|e| e["tool"].as_str() == Some("invoke_menu"))
        .expect("driver must receive invoke_menu");
    assert_eq!(menu_call["args"]["pid"], 42);
    assert!(
        menu_call["args"].get("window_id").is_none(),
        "windowless invoke_menu must omit window_id per goat-cu #356 contract: {menu_call}"
    );

    let obs_err = engine
        .call(wl_ctx, AppMethod::GetAccessibilityTree, json!({}))
        .await
        .expect_err("observe on windowless handle must refuse cleanly");
    assert_eq!(obs_err.code(), "target_missing");
    assert_eq!(obs_err.effect(), Effect::NotSent);
}

#[cfg(unix)]
#[tokio::test]
async fn c3_call_press_key_batch_dispatches_single_run_steps_rpc_with_ordered_receipts() {
    let dir = tempfile::Builder::new()
        .prefix("cua-c3-batch-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    // Strictly validate goat-cu 0.73.1-goat.6 BatchScope schema: app_scope allows ONLY
    // `apps` (non-empty list of strings) and optional `delivery` ("background"|"foreground"),
    // rejecting unknown keys like `pid`/`window_id` inside `app_scope` with `invalid_batch`.
    let extra = r#"
        if name == "run_steps":
            scope = args.get("app_scope")
            if not isinstance(scope, dict) or set(scope.keys()) - {"apps", "delivery"}:
                send({"jsonrpc": "2.0", "id": req_id, "result": err_result({"code": "invalid_batch", "executed": 0, "detail": "unknown field in app_scope"})})
                handled = True
            elif not isinstance(scope.get("apps"), list) or not scope["apps"]:
                send({"jsonrpc": "2.0", "id": req_id, "result": err_result({"code": "invalid_batch", "executed": 0, "detail": "missing app_scope.apps"})})
                handled = True
            else:
                steps = args.get("steps", [])
                send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({
                    "ok": True,
                    "total": len(steps),
                    "executed": len(steps),
                    "failed_step": None,
                    "steps": [{"index": i, "tool": "press_key", "ok": True, "effect": "confirmed", "ms": 2} for i in range(len(steps))],
                })})
                handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "c3-batch-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk.clone());

    wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind");

    let audit_before = desk.audit_records.lock().unwrap().len();
    let mut c1 = bound_ctx();
    c1.call_id = 10;
    let mut c2 = bound_ctx();
    c2.call_id = 11;
    let mut c3 = bound_ctx();
    c3.call_id = 12;
    let outcomes = engine
        .call_press_key_batch(&[
            (c1, json!({"key": "a"})),
            (c2, json!({"key": "b"})),
            (c3, json!({"key": "c"})),
        ])
        .await
        .expect("C3 batch fast-path must handle same-target press_key");
    assert_eq!(outcomes.len(), 3);
    for (idx, outcome) in outcomes.into_iter().enumerate() {
        let reply = outcome.expect("step ok");
        assert_eq!(reply.effect, Effect::Started);
        assert_eq!(reply.value["category"], "confirmed");
        assert_eq!(reply.value["result"]["stepIndex"], idx);
        assert_eq!(reply.value["result"]["stepDurationMs"], 2);
    }
    // 3 pre-attempt + 3 terminal audit records written for the 3 batched steps.
    assert_eq!(
        desk.audit_records.lock().unwrap().len() - audit_before,
        6,
        "must emit pre-attempt + terminal audit records for every batched step"
    );

    let logged: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let run_steps_calls: Vec<&Value> = logged
        .iter()
        .filter(|e| e["tool"].as_str() == Some("run_steps"))
        .collect();
    let single_press_calls: Vec<&Value> = logged
        .iter()
        .filter(|e| e["tool"].as_str() == Some("press_key"))
        .collect();
    assert_eq!(run_steps_calls.len(), 1, "expected 1 batched run_steps RPC");
    assert!(
        single_press_calls.is_empty(),
        "must not emit individual press_key RPCs"
    );
    assert_eq!(run_steps_calls[0]["args"]["pid"], 42);
    assert_eq!(run_steps_calls[0]["args"]["window_id"], 7);
    assert_eq!(
        run_steps_calls[0]["args"]["app_scope"],
        json!({"apps": ["com.apple.TextEdit"], "delivery": "background"})
    );
    assert_eq!(run_steps_calls[0]["args"]["verify"], "checkpoint");
    assert_eq!(
        run_steps_calls[0]["args"]["steps"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[cfg(unix)]
#[tokio::test]
async fn c3_press_key_batch_respects_user_in_control_revocation_and_fail_closed_audit() {
    let dir = tempfile::Builder::new()
        .prefix("cua-c3-gates-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "get_window_state":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({
                "pid": 42, "window_id": 7, "window_title": "Doc",
                "window_bounds": {"x": 0, "y": 0, "width": 600, "height": 400},
                "tree_markdown": "- [0] AXWindow \"Doc\"",
                "elements_complete": True,
                "snapshot_id": "snap-1",
                "elements": [{"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc"}]
            })})
            handled = True
        elif name == "run_steps":
            steps = args.get("steps", [])
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({
                "ok": True,
                "total": len(steps),
                "executed": len(steps),
                "failed_step": None,
                "steps": [{"index": i, "tool": "press_key", "ok": True, "ms": 1} for i in range(len(steps))],
            })})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "c3-gates-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk.clone()));
    let hub = engine.build_live_frames_hub();
    let tid = startup_ctx().thread;

    wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind");
    let obs_ctx = bound_ctx();
    engine
        .call(obs_ctx.clone(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe populates window bounds");

    let mut c1 = bound_ctx();
    c1.call_id = 10;
    let mut c2 = bound_ctx();
    c2.call_id = 11;
    let batch = vec![
        (c1.clone(), json!({"key": "a"})),
        (c2.clone(), json!({"key": "b"})),
    ];

    // 1. user_in_control: call_press_key_batch must fall back (`None`) and send 0 run_steps.
    use goat2_host_screen::screen::live_control::{ControlAlive, ControlRevokedCallback};
    use std::sync::atomic::AtomicBool;
    let on_revoked: ControlRevokedCallback = Arc::new(|_| {});
    hub.take_control(
        88,
        ControlAlive::from(Arc::new(AtomicBool::new(true))),
        &tid,
        on_revoked,
    )
    .await
    .expect("take desktop live control");
    assert!(
        engine.call_press_key_batch(&batch).await.is_none(),
        "call_press_key_batch must not bypass user_in_control"
    );
    hub.release_all_for_connection(88);

    // 2. Revoked approval: after revoking com.apple.TextEdit and denying/clearing desk answer,
    // call_press_key_batch must drain revocations and fall back (`None`) without sending.
    *desk.answer.lock().unwrap() = Some(AppAnswer::Deny);
    desk.revoked
        .lock()
        .unwrap()
        .push((tid.clone(), "COM.APPLE.TEXTEDIT".into()));
    assert!(
        engine.call_press_key_batch(&batch).await.is_none(),
        "call_press_key_batch must not bypass revoked/denied approval"
    );

    // 3. Fail-closed pre-attempt desk.audit: re-allow & re-bind on a fresh run, then inject
    // failure on the next audit call.
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let mut rebind_ctx = startup_ctx();
    rebind_ctx.run_id = RunId::new("run-2");
    engine
        .call(
            rebind_ctx,
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        )
        .await
        .expect("rebind after revocation");
    let mut c1_run2 = c1.clone();
    c1_run2.run_id = RunId::new("run-2");
    let mut c2_run2 = c2.clone();
    c2_run2.run_id = RunId::new("run-2");
    let batch_run2 = vec![
        (c1_run2, json!({"key": "a"})),
        (c2_run2, json!({"key": "b"})),
    ];
    let next_audit = desk.audit_calls.load(std::sync::atomic::Ordering::SeqCst) + 1;
    desk.audit_fail_on
        .store(next_audit, std::sync::atomic::Ordering::SeqCst);
    let audit_outcomes = engine
        .call_press_key_batch(&batch_run2)
        .await
        .expect("fail-closed audit returns explicit errors");
    assert_eq!(audit_outcomes.len(), 2);
    for outcome in audit_outcomes {
        let err = outcome.expect_err("audit failure must fail closed");
        assert_eq!(err.code(), "computer_audit_unavailable");
        assert_eq!(err.effect(), Effect::NotSent);
    }

    let logged: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(
        !logged
            .iter()
            .any(|e| e["tool"].as_str() == Some("run_steps")),
        "zero run_steps RPCs may be dispatched under user_in_control, revocation, or audit failure"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn c3_press_key_batch_reports_unknown_outcome_for_siblings_when_no_failed_step() {
    let dir = tempfile::Builder::new()
        .prefix("cua-c3-unk-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "run_steps":
            send({"jsonrpc": "2.0", "id": req_id, "error": {"code": -32000, "message": "driver transport interrupted mid-batch"}})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "c3-unk-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind");

    let mut c1 = bound_ctx();
    c1.call_id = 10;
    let mut c2 = bound_ctx();
    c2.call_id = 11;
    let mut c3 = bound_ctx();
    c3.call_id = 12;
    let outcomes = engine
        .call_press_key_batch(&[
            (c1, json!({"key": "a"})),
            (c2, json!({"key": "b"})),
            (c3, json!({"key": "c"})),
        ])
        .await
        .expect("batch returns outcomes");
    assert_eq!(outcomes.len(), 3);
    let e0 = outcomes[0].as_ref().expect_err("step 0 errored");
    assert_eq!(e0.effect(), Effect::Unknown);
    for (idx, outcome) in outcomes.iter().enumerate().skip(1) {
        let err = outcome.as_ref().expect_err("sibling errored");
        assert_eq!(
            err.effect(),
            Effect::Unknown,
            "step {idx} must report Effect::Unknown (not NotSent) when failed_step is absent"
        );
        assert_eq!(err.code(), "unknown_outcome");
    }
}
