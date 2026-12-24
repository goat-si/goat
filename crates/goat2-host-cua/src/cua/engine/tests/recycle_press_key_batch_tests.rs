#[cfg(target_os = "macos")]
#[tokio::test]
async fn c2_macos_windowless_bind_by_name_approves_live_bundle_even_if_stale_row_precedes_it() {
    let dir = tempfile::Builder::new()
        .prefix("cua-c2-name-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "list_apps":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"apps": [
                {"pid": 0, "running": False, "bundle_id": "com.stale.App", "name": "SharedName"},
                {"pid": 55, "running": True, "bundle_id": "com.real.DeniedApp", "name": "SharedName"}
            ]})})
            handled = True
        elif name == "list_windows":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"windows": []})})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "c2-name-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    struct PerAppDesk;
    #[async_trait]
    impl ApprovalDesk for PerAppDesk {
        async fn ask(&self, _: &ThreadId, _: &RunId, _: &str) -> Result<(), ()> {
            Ok(())
        }
        async fn answer(&self, _: &ThreadId, _: &RunId, app: &str) -> Option<AppAnswer> {
            if app == "com.stale.App" {
                Some(AppAnswer::AlwaysAllow)
            } else {
                Some(AppAnswer::Deny)
            }
        }
    }
    let engine = CuaAppEngine::new(Some(launch), None, Arc::new(PerAppDesk));
    let err = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"name": "SharedName", "window_id": 0}),
        ),
    )
    .await
    .expect_err("windowless bind by name must check approval for the running row's bundle_id");
    assert_eq!(err.code(), "app_denied");
    assert_eq!(err.effect(), Effect::NotSent);
}

#[tokio::test]
async fn df411_attach_settings_syncs_cua_strict_input_guards_live() {
    let engine = Arc::new(CuaAppEngine::new(None, None, Arc::new(Desk::default())));
    assert!(!engine.strict_input_guards(), "opt-in: off by default");
    let (tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
    engine.attach_settings(rx);
    assert!(!engine.strict_input_guards());
    tx.send_modify(|s| s.cua_strict_input_guards = true);
    assert!(engine.strict_input_guards());
    tx.send_modify(|s| s.cua_strict_input_guards = false);
    assert!(!engine.strict_input_guards());
}

#[cfg(unix)]
#[tokio::test]
async fn bug1_ax_perform_timeout_arms_recycle_without_replaying_and_recovers_wedged_driver() {
    let dir = tempfile::Builder::new()
        .prefix("cua-bug1-ax-timeout-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let wedged_flag = dir.path().join("wedged");
    // Simulates cua-driver 0.73.1-goat.6 when AXUIElementPerformAction hits its 5s watchdog:
    // returns a settled MCP error (`ax_perform_timeout`, `possible_commit: true`) AND then
    // ignores stdin EOF + SIGTERM (simulating a detached blocking OS thread holding the lock),
    // requiring bounded cancel + SIGKILL escalation during recycle.
    let extra = format!(
        r#"
        if not hasattr(log_event, "_sig_setup"):
            log_event._sig_setup = True
            import signal
            log_event._wedge_this_proc = False
        if name == "get_window_state":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{
                "pid": 42,
                "window_id": 7,
                "window_title": "Calculator",
                "window_bounds": {{"x": 0, "y": 0, "width": 300, "height": 400}},
                "tree_markdown": "- [0] AXWindow \"Calculator\"\n  - [1] AXButton \"AllClear\"",
                "elements_complete": True,
                "snapshot_id": "snap-1",
                "elements": [
                    {{"element_index": 0, "element_token": "tok-win", "role": "AXWindow", "label": "Calculator", "frame": {{"x": 0, "y": 0, "w": 300, "h": 400}}}},
                    {{"element_index": 1, "element_token": "tok-allclear", "parent_index": 0, "role": "AXButton", "label": "AllClear", "actions": ["AXPress"], "frame": {{"x": 10, "y": 10, "w": 40, "h": 40}}}}
                ]
            }})}})
            handled = True
        elif name == "click" and not os.path.exists({wedged_flag:?}):
            open({wedged_flag:?}, "w").write(str(os.getpid()))
            log_event._wedge_this_proc = True
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
            send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{
                "effect": "unverifiable",
                "code": "ax_perform_timeout",
                "possible_commit": True,
                "verified": False,
                "message": "AX press timed out after 5000ms"
            }})}})
            # Keep process alive after EOF until SIGKILL if stdin closes while wedged.
            import atexit
            def _hang_on_exit():
                if log_event._wedge_this_proc:
                    time.sleep(30)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
            atexit.register(_hang_on_exit)
            handled = True
        elif name == "press_key" and log_event._wedge_this_proc:
            send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{
                "effect": "refused",
                "status": "refused",
                "code": "desktop_busy",
                "refusal": {{"code": "desktop_busy", "message": "desktop input is busy"}},
                "message": "desktop input is busy"
            }})}})
            handled = True
"#,
        wedged_flag = wedged_flag.display().to_string(),
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "bug1-ax-driver", &script);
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
    let (gen1, pid1) = {
        let inner = engine.inner.lock().await;
        (inner.generation, inner.driver.as_ref().unwrap().pid())
    };

    // Observe once and click the AllClear elementRef (exact Calculator repro).
    let obs = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    let all_clear_ref = obs.value["elements"]
        .as_array()
        .and_then(|els| {
            els.iter()
                .find(|el| el["index"] == 1)
                .and_then(|el| el.get("ref").cloned())
        })
        .expect("AllClear ref from observe");
    let click_err = engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": all_clear_ref}),
        )
        .await
        .expect_err("ax_perform_timeout must fail as unknown_outcome");
    assert_eq!(click_err.code(), "unknown_outcome");
    assert_eq!(click_err.effect(), Effect::Unknown);
    assert!(
        engine.inner.lock().await.timeout_suspect,
        "settled ax_perform_timeout must arm timeout_suspect for immediate recycle"
    );

    // Next effecting call must cleanly kill & recycle the wedged driver without tripping
    // unconfirmed_stop_fence and without replaying the timed-out click.
    engine
        .call(
            startup_ctx_from(bound_ctx()),
            AppMethod::PressKey,
            json!({"key": "Escape"}),
        )
        .await
        .expect("press_key must succeed after auto-recycling wedged driver");

    let (gen2, pid2, suspect_after, fenced) = {
        let inner = engine.inner.lock().await;
        (
            inner.generation,
            inner.driver.as_ref().unwrap().pid(),
            inner.timeout_suspect,
            inner.unconfirmed_stop_fence,
        )
    };
    assert_eq!(gen2, gen1 + 1, "generation must bump on recycle");
    assert_ne!(pid2, pid1, "wedged driver pid must be replaced");
    assert!(!suspect_after, "timeout_suspect must clear after recycle");
    assert!(
        !fenced,
        "force-killed wedged driver must not trip unconfirmed_stop_fence"
    );

    // Click must NEVER have been replayed.
    let logged: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let click_count = logged
        .iter()
        .filter(|e| e["tool"].as_str() == Some("click"))
        .count();
    assert_eq!(click_count, 1, "timed-out click must never be replayed");
}

#[cfg(unix)]
#[tokio::test]
async fn bug1_consecutive_desktop_busy_across_reads_recycles_and_preserves_crash_loop_cap() {
    let dir = tempfile::Builder::new()
        .prefix("cua-bug1-busy-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let busy_pid_file = dir.path().join("busy_pid.txt");
    let extra = format!(
        r#"
        if name == "press_key":
            first_pid = open({busy_pid_file:?}).read().strip() if os.path.exists({busy_pid_file:?}) else ""
            if not first_pid:
                first_pid = str(os.getpid())
                open({busy_pid_file:?}, "w").write(first_pid)
            if first_pid == str(os.getpid()):
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{
                    "effect": "refused",
                    "status": "refused",
                    "code": "desktop_busy",
                    "refusal": {{"code": "desktop_busy", "message": "desktop input is busy"}},
                    "message": "desktop input is busy"
                }})}})
                handled = True
"#,
        busy_pid_file = busy_pid_file.display().to_string(),
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "bug1-busy-driver", &script);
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
    let gen1 = engine.inner.lock().await.generation;

    // 1st desktop_busy -> unavailable (not yet recycling on single transient contention).
    let e1 = engine
        .call(bound_ctx(), AppMethod::PressKey, json!({"key": "a"}))
        .await
        .expect_err("first desktop_busy returns unavailable");
    assert_eq!(e1.code(), "unavailable");
    assert_eq!(e1.effect(), Effect::NotSent);
    assert!(!engine.inner.lock().await.timeout_suspect);

    // Interleaved read call succeeds (reads bypass desktop-input.lock); MUST NOT reset counter!
    engine
        .call(startup_ctx(), AppMethod::ListWindows, json!({}))
        .await
        .expect("list_windows read succeeds while input lock is wedged");

    // 2nd desktop_busy -> arms timeout_suspect!
    let e2 = engine
        .call(bound_ctx(), AppMethod::PressKey, json!({"key": "b"}))
        .await
        .expect_err("second desktop_busy returns unavailable and arms recycle");
    assert_eq!(e2.code(), "unavailable");
    assert!(
        engine.inner.lock().await.timeout_suspect,
        "2nd consecutive desktop_busy (even across interleaved reads) must arm timeout_suspect"
    );

    // 3rd call recycles into generation 2 and succeeds (use startup_ctx_from for child spawn
    // headroom under loaded Dev-gate runs).
    engine
        .call(
            startup_ctx_from(bound_ctx()),
            AppMethod::PressKey,
            json!({"key": "c"}),
        )
        .await
        .expect("press_key succeeds on fresh generation");
    assert_eq!(engine.inner.lock().await.generation, gen1 + 1);
    assert_eq!(engine.inner.lock().await.consecutive_desktop_busy, 0);

    // Verify anti-thrash crash-loop protection: 3 consecutive wedged generations with 0
    // healthy answers must engage `computer_use_crash_loop` (wedge errors must never reset
    // `zero_rt_consecutive_crashes`).
    {
        let mut inner = engine.inner.lock().await;
        inner.answered_calls_in_generation = 0;
        inner.zero_rt_consecutive_crashes = 0;
        inner.crash_loop_cooldown_until = None;
        let ax_timeout_env = json!({
            "status": "settled",
            "result": {
                "isError": true,
                "structuredContent": {
                    "effect": "unverifiable",
                    "code": "ax_perform_timeout",
                    "possible_commit": true
                }
            }
        });
        CuaAppEngine::record_driver_call_outcome_for_tool(
            &mut inner,
            Some("click"),
            &ax_timeout_env,
        );
        assert!(inner.timeout_suspect);
        assert_eq!(
            inner.answered_calls_in_generation, 0,
            "wedge errors must never increment answered_calls_in_generation"
        );
        for _ in 0..CRASH_LOOP_THRESHOLD {
            engine.record_zero_rt_crash(&mut inner);
        }
        assert!(
            inner.crash_loop_cooldown_until.is_some(),
            "3 consecutive zero-answer wedged generations must arm crash_loop_cooldown_until"
        );
    }
    let loop_err = engine
        .call(bound_ctx(), AppMethod::PressKey, json!({"key": "d"}))
        .await
        .expect_err("crash loop cooldown must fail closed");
    assert_eq!(loop_err.code(), "computer_use_crash_loop");
    assert_eq!(loop_err.effect(), Effect::NotSent);
}

#[cfg(unix)]
#[tokio::test]
async fn bug2_call_press_key_batch_matches_goat6_run_steps_and_action_target_schema() {
    let dir = tempfile::Builder::new()
        .prefix("cua-bug2-schema-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    // Faithfully simulates goat-cu 0.73.1-goat.6 batch_tools.rs:2312 (needs_lookup) +
    // action_target.rs:54-61 (rejects target combined with pid/window_id/scope).
    let extra = r#"
        if name == "run_steps":
            top_pid = args.get("pid")
            top_wid = args.get("window_id")
            steps = args.get("steps", [])
            failed = None
            reports = []
            for idx, step in enumerate(steps):
                step_args = dict(step.get("args") or {})
                # batch_tools.rs:2316 needs_lookup: injects default pid/window_id when flat pid is absent
                if "pid" not in step_args and top_pid is not None:
                    step_args["pid"] = top_pid
                    if top_wid is not None and "window_id" not in step_args:
                        step_args["window_id"] = top_wid
                # action_target.rs:54-61: target cannot be combined with scope, pid, or window_id
                if "target" in step_args and any(k in step_args for k in ("scope", "pid", "window_id")):
                    failed = idx
                    reports.append({
                        "index": idx,
                        "tool": step.get("tool", "press_key"),
                        "ok": False,
                        "code": "invalid_action_target",
                        "message": "target cannot be combined with legacy scope, pid, or window_id fields",
                        "phase": "action",
                    })
                    break
                reports.append({"index": idx, "tool": step.get("tool", "press_key"), "ok": True, "ms": 3})
            if failed is not None:
                send({"jsonrpc": "2.0", "id": req_id, "result": err_result({
                    "ok": False,
                    "effect": "refused",
                    "total": len(steps),
                    "executed": failed,
                    "failed_step": failed,
                    "steps": reports,
                })})
            else:
                send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({
                    "ok": True,
                    "total": len(steps),
                    "executed": len(steps),
                    "failed_step": None,
                    "steps": reports,
                })})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "bug2-schema-driver", &script);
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
    c1.call_id = 20;
    let mut c2 = bound_ctx();
    c2.call_id = 21;
    let outcomes = engine
        .call_press_key_batch(&[(c1, json!({"key": "2"})), (c2, json!({"key": "3"}))])
        .await
        .expect("call_press_key_batch must handle plain keys");
    assert_eq!(outcomes.len(), 2);
    for (idx, outcome) in outcomes.into_iter().enumerate() {
        let reply = outcome.unwrap_or_else(|e| panic!("step {idx} failed: {e:?}"));
        // This driver names no effect for a step, so the step ran and nothing more is claimed.
        assert_eq!(reply.effect, Effect::Unknown);
        assert_eq!(reply.value["category"], "unverifiable");
    }

    // Verify the sent run_steps payload keeps AppNeed::App scoping AND omits `target` in steps.
    let logged: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let rs = logged
        .iter()
        .find(|e| e["tool"].as_str() == Some("run_steps"))
        .expect("run_steps logged");
    assert_eq!(
        need_for("run_steps", &rs["args"], Some("com.apple.TextEdit")),
        AppNeed::App {
            pid: 42,
            window_id: 7,
            app: Some("com.apple.TextEdit".to_owned()),
        }
    );
    for step in rs["args"]["steps"].as_array().unwrap() {
        let sargs = step["args"].as_object().unwrap();
        assert!(
            !sargs.contains_key("target"),
            "step must not carry target: {sargs:?}"
        );
        assert!(
            !sargs.contains_key("scope"),
            "step must not carry scope: {sargs:?}"
        );
        assert_eq!(sargs.get("pid"), Some(&json!(42)));
        assert_eq!(sargs.get("window_id"), Some(&json!(7)));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn b6_b7_call_press_key_batch_preserves_desktop_busy_error_and_falls_back_on_shifted_symbols()
{
    let dir = tempfile::Builder::new()
        .prefix("cua-b6-b7-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "run_steps":
            steps = args.get("steps", [])
            send({"jsonrpc": "2.0", "id": req_id, "result": err_result({
                "ok": False,
                "effect": "refused",
                "status": "refused",
                "total": len(steps),
                "executed": 0,
                "failed_step": 0,
                "steps": [{
                    "index": 0,
                    "tool": "press_key",
                    "ok": False,
                    "code": "desktop_busy",
                    "message": "desktop input is busy",
                    "phase": "action",
                }],
            })})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "b6-b7-driver", &script);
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

    // B7: shifted symbols (`+`), named symbol keys (`plus`), `holdMs`, and `settle: true` must
    // fall back cleanly (`None`) BEFORE writing any audit records or calling `run_steps`.
    let audit_before = desk.audit_records.lock().unwrap().len();
    for bad_args in [
        json!({"key": "+"}),
        json!({"key": "plus"}),
        json!({"key": "a", "holdMs": 100}),
        json!({"key": "a", "settle": true}),
    ] {
        let mut c1 = bound_ctx();
        c1.call_id = 30;
        let mut c2 = bound_ctx();
        c2.call_id = 31;
        assert!(
            engine
                .call_press_key_batch(&[(c1, json!({"key": "1"})), (c2, bad_args.clone())])
                .await
                .is_none(),
            "call_press_key_batch must fall back cleanly for {bad_args}"
        );
    }
    assert_eq!(
        desk.audit_records.lock().unwrap().len(),
        audit_before,
        "fallback must not emit orphaned pre-attempt audit records"
    );

    // B6: step-level desktop_busy inside run_steps must stay fatal Err(unavailable), NOT
    // downgrade to Ok(PassThroughRefusal).
    let mut c1 = bound_ctx();
    c1.call_id = 40;
    let mut c2 = bound_ctx();
    c2.call_id = 41;
    let outcomes = engine
        .call_press_key_batch(&[(c1, json!({"key": "2"})), (c2, json!({"key": "3"}))])
        .await
        .expect("batch handled");
    assert_eq!(outcomes.len(), 2);
    let e0 = outcomes[0]
        .as_ref()
        .expect_err("step 0 desktop_busy must be Err(unavailable), not Ok(PassThroughRefusal)");
    assert_eq!(e0.code(), "unavailable");
    assert_eq!(e0.effect(), Effect::NotSent);
    let e1 = outcomes[1].as_ref().expect_err("step 1 must be not_run");
    assert_eq!(e1.code(), "not_run");
    assert_eq!(e1.effect(), Effect::NotSent);
}

#[cfg(unix)]
#[tokio::test]
async fn b6_parent_refused_never_masks_possible_commit_or_ax_perform_timeout_step() {
    let dir = tempfile::Builder::new()
        .prefix("cua-b6-failclosed-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    // Parent claims `effect: "refused"`, while failed step 0 omits `effect` and reports
    // `ax_perform_timeout` with `possible_commit: true`. Step 0 MUST stay fail-closed
    // `Err(...)` with `Effect::Unknown` (`may_have_landed() == true`), NEVER `Ok(PassThroughRefusal)`.
    let extra = r#"
        if name == "run_steps":
            steps = args.get("steps", [])
            send({"jsonrpc": "2.0", "id": req_id, "result": err_result({
                "ok": False,
                "effect": "refused",
                "status": "refused",
                "total": len(steps),
                "executed": 0,
                "failed_step": 0,
                "steps": [{
                    "index": 0,
                    "tool": "press_key",
                    "ok": False,
                    "code": "ax_perform_timeout",
                    "possible_commit": True,
                    "message": "AX perform timed out",
                    "phase": "action",
                }],
            })})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "b6-failclosed-driver", &script);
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
    c1.call_id = 50;
    let mut c2 = bound_ctx();
    c2.call_id = 51;
    let outcomes = engine
        .call_press_key_batch(&[(c1, json!({"key": "2"})), (c2, json!({"key": "3"}))])
        .await
        .expect("batch handled");
    assert_eq!(outcomes.len(), 2);
    let e0 = outcomes[0].as_ref().expect_err(
        "ax_perform_timeout with possible_commit must fail closed, never PassThroughRefusal",
    );
    assert!(
        e0.effect().may_have_landed(),
        "step 0 must preserve may_have_landed() == true, got {:?}",
        e0.effect()
    );
    assert!(
        engine.inner.lock().await.timeout_suspect,
        "nested step ax_perform_timeout must arm timeout_suspect"
    );
}
