#[cfg(target_os = "macos")]
#[tokio::test]
async fn c2_macos_windowless_bind_by_name_approves_live_bundle_even_if_stale_row_precedes_it() {
    struct PerAppDesk;
    #[async_trait]
    impl ApprovalDesk for PerAppDesk {
        async fn ask(&self, _: &ThreadId, _: &RunId, _: &str) -> Result<(), ()> {
            Ok(())
        }
        async fn answer(&self, _: &ThreadId, _: &RunId, app: &str) -> Option<AppAnswer> {
            Some(if app == "com.stale.App" {
                AppAnswer::AlwaysAllow
            } else {
                AppAnswer::Deny
            })
        }
    }
    let dir = tempfile::Builder::new()
        .prefix("cua-c2-name-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "list_apps":
            reply_ok(req_id, {"apps": [{"pid": 0, "running": False, "bundle_id": "com.stale.App", "name": "SharedName"}, {"pid": 55, "running": True, "bundle_id": "com.real.DeniedApp", "name": "SharedName"}]}); handled = True
        elif name == "list_windows":
            reply_ok(req_id, {"windows": []}); handled = True
"#;
    let engine = CuaAppEngine::new(
        Some(make_driver_launch(dir.path(), &log, extra)),
        None,
        Arc::new(PerAppDesk),
    );
    let err = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"name": "SharedName", "window_id": 0}),
        ),
    )
    .await
    .expect_err("denied");
    assert_eq!((err.code(), err.effect()), ("app_denied", Effect::NotSent));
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
    let rig = DriverRig::bound_with(|dir| {
        format!(
            r#"
        if not hasattr(log_event, "_sig_setup"):
            log_event._sig_setup = True; import signal; log_event._wedge_this_proc = False
        if name == "get_window_state":
            reply_win(req_id, title="Calculator", bounds={{"x": 0, "y": 0, "width": 300, "height": 400}},
                md='- [0] AXWindow "Calculator"\n  - [1] AXButton "AllClear"',
                elems=[
                    {{"element_index": 0, "element_token": "tok-win", "role": "AXWindow", "label": "Calculator", "frame": {{"x": 0, "y": 0, "w": 300, "h": 400}}}},
                    {{"element_index": 1, "element_token": "tok-allclear", "parent_index": 0, "role": "AXButton", "label": "AllClear", "actions": ["AXPress"], "frame": {{"x": 10, "y": 10, "w": 40, "h": 40}}}}
                ]); handled = True
        elif name == "click" and not os.path.exists({wedged_flag:?}):
            open({wedged_flag:?}, "w").write(str(os.getpid()))
            log_event._wedge_this_proc = True
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
            reply_err(req_id, {{"effect": "unverifiable", "code": "ax_perform_timeout", "possible_commit": True, "verified": False, "message": "AX press timed out"}})
            import atexit
            def _hang_on_exit():
                if log_event._wedge_this_proc:
                    time.sleep(30)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
            atexit.register(_hang_on_exit); handled = True
        elif name == "press_key" and log_event._wedge_this_proc:
            reply_err(req_id, {{"effect": "refused", "status": "refused", "code": "desktop_busy", "refusal": {{"code": "desktop_busy", "message": "desktop input is busy"}}, "message": "desktop input is busy"}}); handled = True
"#,
            wedged_flag = dir.join("wedged").display().to_string(),
        )
    })
    .await;
    let (gen1, pid1) = {
        let inner = rig.engine.inner.lock().await;
        (inner.generation, inner.driver.as_ref().unwrap().pid())
    };

    let obs = rig
        .engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    let click_err = rig
        .engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": elem_ref(&obs, 1)}),
        )
        .await
        .expect_err("ax_perform_timeout");
    assert_eq!(
        (click_err.code(), click_err.effect()),
        ("unknown_outcome", Effect::Unknown)
    );
    assert!(rig.engine.inner.lock().await.timeout_suspect);

    rig.engine
        .call(
            startup_ctx_from(bound_ctx()),
            AppMethod::PressKey,
            json!({"key": "Escape"}),
        )
        .await
        .expect("recovers");
    {
        let inner = rig.engine.inner.lock().await;
        assert_eq!(inner.generation, gen1 + 1);
        assert_ne!(inner.driver.as_ref().unwrap().pid(), pid1);
        assert!(!inner.timeout_suspect && !inner.unconfirmed_stop_fence);
    }
    assert_eq!(
        read_jsonl(&rig.log)
            .iter()
            .filter(|e| e["tool"] == "click")
            .count(),
        1
    );
}

#[cfg(unix)]
#[tokio::test]
async fn bug1_consecutive_desktop_busy_across_reads_recycles_and_preserves_crash_loop_cap() {
    let rig = DriverRig::bound_with(|dir| {
        format!(
            r#"
        if name == "press_key":
            first_pid = open({busy_pid:?}).read().strip() if os.path.exists({busy_pid:?}) else ""
            if not first_pid:
                first_pid = str(os.getpid()); open({busy_pid:?}, "w").write(first_pid)
            if first_pid == str(os.getpid()):
                reply_err(req_id, {{"effect": "refused", "status": "refused", "code": "desktop_busy", "refusal": {{"code": "desktop_busy", "message": "desktop input is busy"}}, "message": "desktop input is busy"}}); handled = True
"#,
            busy_pid = dir.join("busy_pid.txt").display().to_string(),
        )
    })
    .await;
    let gen1 = rig.engine.inner.lock().await.generation;

    let e1 = rig
        .engine
        .call(bound_ctx(), AppMethod::PressKey, json!({"key": "a"}))
        .await
        .expect_err("1st busy");
    assert_eq!((e1.code(), e1.effect()), ("unavailable", Effect::NotSent));
    assert!(!rig.engine.inner.lock().await.timeout_suspect);

    rig.engine
        .call(startup_ctx(), AppMethod::ListWindows, json!({}))
        .await
        .expect("interleaved read");
    let e2 = rig
        .engine
        .call(bound_ctx(), AppMethod::PressKey, json!({"key": "b"}))
        .await
        .expect_err("2nd busy");
    assert_eq!(e2.code(), "unavailable");
    assert!(rig.engine.inner.lock().await.timeout_suspect);

    rig.engine
        .call(
            startup_ctx_from(bound_ctx()),
            AppMethod::PressKey,
            json!({"key": "c"}),
        )
        .await
        .expect("recycled");
    {
        let mut inner = rig.engine.inner.lock().await;
        assert_eq!(
            (inner.generation, inner.consecutive_desktop_busy),
            (gen1 + 1, 0)
        );
        inner.answered_calls_in_generation = 0;
        inner.zero_rt_consecutive_crashes = 0;
        inner.crash_loop_cooldown_until = None;
        let ax_timeout_env = json!({"status": "settled", "result": {"isError": true, "structuredContent": {"effect": "unverifiable", "code": "ax_perform_timeout", "possible_commit": true}}});
        CuaAppEngine::record_driver_call_outcome_for_tool(
            &mut inner,
            Some("click"),
            &ax_timeout_env,
        );
        assert!(inner.timeout_suspect && inner.answered_calls_in_generation == 0);
        for _ in 0..CRASH_LOOP_THRESHOLD {
            rig.engine.record_zero_rt_crash(&mut inner);
        }
        assert!(inner.crash_loop_cooldown_until.is_some());
    }
    let loop_err = rig
        .engine
        .call(bound_ctx(), AppMethod::PressKey, json!({"key": "d"}))
        .await
        .expect_err("crash loop");
    assert_eq!(
        (loop_err.code(), loop_err.effect()),
        ("computer_use_crash_loop", Effect::NotSent)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn bug2_call_press_key_batch_matches_goat6_run_steps_and_action_target_schema() {
    let extra = r#"
        if name == "run_steps":
            top_pid, top_wid, steps = args.get("pid"), args.get("window_id"), args.get("steps", [])
            failed, reports = None, []
            for idx, step in enumerate(steps):
                sa = dict(step.get("args") or {})
                if "pid" not in sa and top_pid is not None:
                    sa["pid"] = top_pid
                    if top_wid is not None and "window_id" not in sa: sa["window_id"] = top_wid
                if "target" in sa and any(k in sa for k in ("scope", "pid", "window_id")):
                    failed = idx
                    reports.append({"index": idx, "tool": step.get("tool", "press_key"), "ok": False, "code": "invalid_action_target", "message": "target conflict", "phase": "action"})
                    break
                reports.append({"index": idx, "tool": step.get("tool", "press_key"), "ok": True, "ms": 3})
            body = {"ok": failed is None, "total": len(steps), "executed": len(steps) if failed is None else failed, "failed_step": failed, "steps": reports}
            if failed is not None:
                body["effect"] = "refused"; reply_err(req_id, body)
            else:
                reply_ok(req_id, body)
            handled = True
"#;
    let rig = DriverRig::bound(extra).await;
    let outcomes = rig
        .engine
        .call_press_key_batch(&[
            (ctx_at(20), json!({"key": "2"})),
            (ctx_at(21), json!({"key": "3"})),
        ])
        .await
        .expect("handled");
    assert_eq!(outcomes.len(), 2);
    for outcome in outcomes {
        let reply = outcome.expect("step ok");
        assert_eq!(
            (reply.effect, &reply.value["category"]),
            (Effect::Unknown, &json!("unverifiable"))
        );
    }

    let logged = read_jsonl(&rig.log);
    let rs = logged
        .iter()
        .find(|e| e["tool"] == "run_steps")
        .expect("run_steps logged");
    assert_eq!(
        need_for("run_steps", &rs["args"], Some("com.apple.TextEdit")),
        AppNeed::App {
            pid: 42,
            window_id: 7,
            app: Some("com.apple.TextEdit".to_owned())
        }
    );
    for step in rs["args"]["steps"].as_array().unwrap() {
        let sargs = step["args"].as_object().unwrap();
        assert!(!sargs.contains_key("target") && !sargs.contains_key("scope"));
        assert_eq!(
            (sargs.get("pid"), sargs.get("window_id")),
            (Some(&json!(42)), Some(&json!(7)))
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn b6_b7_call_press_key_batch_preserves_desktop_busy_error_and_falls_back_on_shifted_symbols()
{
    let extra = r#"
        if name == "run_steps":
            steps = args.get("steps", [])
            reply_err(req_id, {"ok": False, "effect": "refused", "status": "refused", "total": len(steps), "executed": 0, "failed_step": 0,
                "steps": [{"index": 0, "tool": "press_key", "ok": False, "code": "desktop_busy", "message": "desktop input is busy", "phase": "action"}]}); handled = True
"#;
    let rig = DriverRig::bound(extra).await;
    let audit_before = rig.desk.audit_records.lock().unwrap().len();
    for bad_args in [
        json!({"key": "+"}),
        json!({"key": "plus"}),
        json!({"key": "a", "holdMs": 100}),
        json!({"key": "a", "settle": true}),
    ] {
        assert!(
            rig.engine
                .call_press_key_batch(&[
                    (ctx_at(30), json!({"key": "1"})),
                    (ctx_at(31), bad_args.clone())
                ])
                .await
                .is_none(),
            "{bad_args}"
        );
    }
    assert_eq!(rig.desk.audit_records.lock().unwrap().len(), audit_before);

    let outcomes = rig
        .engine
        .call_press_key_batch(&[
            (ctx_at(40), json!({"key": "2"})),
            (ctx_at(41), json!({"key": "3"})),
        ])
        .await
        .expect("handled");
    assert_eq!(outcomes.len(), 2);
    let e0 = outcomes[0].as_ref().expect_err("desktop_busy");
    let e1 = outcomes[1].as_ref().expect_err("not_run");
    assert_eq!(
        (e0.code(), e0.effect(), e1.code(), e1.effect()),
        ("unavailable", Effect::NotSent, "not_run", Effect::NotSent)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn b6_parent_refused_never_masks_possible_commit_or_ax_perform_timeout_step() {
    let extra = r#"
        if name == "run_steps":
            steps = args.get("steps", [])
            reply_err(req_id, {"ok": False, "effect": "refused", "status": "refused", "total": len(steps), "executed": 0, "failed_step": 0,
                "steps": [{"index": 0, "tool": "press_key", "ok": False, "code": "ax_perform_timeout", "possible_commit": True, "message": "AX perform timed out", "phase": "action"}]}); handled = True
"#;
    let rig = DriverRig::bound(extra).await;
    let outcomes = rig
        .engine
        .call_press_key_batch(&[
            (ctx_at(50), json!({"key": "2"})),
            (ctx_at(51), json!({"key": "3"})),
        ])
        .await
        .expect("handled");
    assert_eq!(outcomes.len(), 2);
    assert!(
        outcomes[0]
            .as_ref()
            .expect_err("fail closed")
            .effect()
            .may_have_landed()
    );
    assert!(rig.engine.inner.lock().await.timeout_suspect);
}
