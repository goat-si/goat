// discipline-allow: test-bloat-ratio These tests cover CUA engine and window_stack production paths under sibling modules.
#[cfg(unix)]
#[tokio::test]
async fn unknown_driver_refusal_passes_through_while_tier1_hard_blocks_and_batch_preflight_rejects_atomically()
 {
    let extra = r#"
        if name == "get_window_state":
            labels = ["Pass", "Hard", "Partial", "RpcErr", "Busy"]
            elems = [{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{"x":0,"y":0,"w":400,"h":300}}] + [
                {"element_index":i+1,"element_token":f"t{i+1}","parent_index":0,"role":"AXButton","label":l,"actions":["AXPress"],"frame":{"x":10+60*i,"y":10,"w":50,"h":20}}
                for i, l in enumerate(labels)
            ]
            md = '- [0] AXWindow "Doc"\n' + "\n".join(f'  - [{i+1}] AXButton "{l}"' for i, l in enumerate(labels))
            reply_win(req_id, md=md, snap="snap-w1a", elems=elems, extra_sc={"observations": [{"role":"AXStaticText","depth":1,"value":"12"}]})
            handled = True
        elif name == "click":
            tok, x = args.get("element_token"), args.get("x")
            if tok == "t1" or x == 11:
                reply_err(req_id, {"effect":"refused","code":"future_unknown_code_xyz","retry_after_ms":150,"next_call":{"tool":"get_window_state","arguments":{"pid":42}}}, "unknown")
            elif tok == "t2" or x == 22:
                reply_err(req_id, {"effect":"refused","code":"accessibility_denied"}, "TCC missing")
            elif tok == "t3" or x == 33:
                reply_err(req_id, {"effect":"partial","code":"interrupted"}, "interrupted")
            elif tok == "t4" or x == 44:
                send({"jsonrpc":"2.0","id":req_id,"error":{"code":-32000,"message":"driver failed after posting click"}})
            elif tok == "t5" or x == 55:
                reply_err(req_id, {"effect":"refused","code":"desktop_busy"}, "lease busy")
            handled = True
        elif name == "bring_to_front":
            assert "target" not in args
            reply_ok(req_id, {"effect":"confirmed","activated":True}); handled = True
"#;
    let rig = DriverRig::plain(extra, desk_with(Some(AppAnswer::AlwaysAllow)));
    rig.engine.set_strict_input_guards(true);
    bind_textedit(&rig.engine, &rig.log).await;

    let obs = rig
        .engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");

    // 1. Tier 2 unknown refusal -> non-fatal Ok(AppReply) Pass-Through.
    let pass = rig
        .engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": elem_ref(&obs, 1)}),
        )
        .await
        .expect("Pass-Through");
    assert_eq!(
        (pass.effect, &pass.value["category"]),
        (Effect::NotSent, &json!("refused"))
    );
    let r = &pass.value["refusal"];
    assert_eq!(
        (
            &r["recoverable"],
            &r["nothingSent"],
            &r["effectStarted"],
            &r["code"],
            &r["refusalCode"],
            &r["retryAfterMs"],
            &r["nextCall"]
        ),
        (
            &json!(true),
            &json!(true),
            &json!(false),
            &json!("driver_refused"),
            &json!("future_unknown_code_xyz"),
            &json!(150),
            &json!("await app.observe()")
        )
    );

    // 2. Tier 1 OS TCC refusal -> Err Hard-Block; 2b. effect:partial -> Err(Unknown).
    let hard = rig
        .engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": elem_ref(&obs, 2)}),
        )
        .await
        .expect_err("Hard-Block");
    assert_eq!(hard.code(), "permission_denied");
    assert!(hard.nothing_sent());

    let partial_err = rig
        .engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": elem_ref(&obs, 3)}),
        )
        .await
        .expect_err("partial");
    assert_eq!(
        (partial_err.code(), partial_err.effect()),
        ("downstream_failure", Effect::Unknown)
    );
    assert!(!partial_err.nothing_sent());

    // 2c. JSON-RPC -32000 -> Err(Unknown).
    let obs2 = rig
        .engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("re-observe");
    let rpc_err = rig
        .engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": elem_ref(&obs2, 4)}),
        )
        .await
        .expect_err("rpc -32000");
    assert!(
        matches!(rpc_err.code(), "unknown_outcome" | "downstream_failure")
            && rpc_err.effect() == Effect::Unknown
            && !rpc_err.nothing_sent()
    );

    // Unit checks on can_pass_through_refusal for -32000 and status:not_started.
    let rpc_env = json!({"jsonrpc": "2.0", "id": 44, "error": {"code": -32000, "message": "failed", "data": {"safety": {"possibleCommit": true}}}});
    let rpc_screen_err = driver_error(&rpc_env, Some("click"), None).unwrap();
    assert!(
        rpc_screen_err.effect_started
            && !can_pass_through_refusal("click", &rpc_env, &json!({}), &rpc_screen_err)
    );
    let ns_env = json!({"status": "not_started", "error": {"message": "pipe closed"}});
    let ns_err = driver_error(&ns_env, Some("click"), None).unwrap();
    assert_eq!(ns_err.code, "unavailable");
    assert!(!can_pass_through_refusal(
        "click",
        &ns_env,
        &json!({}),
        &ns_err
    ));

    // 2d. unavailable (desktop_busy) -> Err(unavailable), not Pass-Through.
    let obs3 = rig
        .engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("re-observe");
    let busy_err = rig
        .engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": elem_ref(&obs3, 5)}),
        )
        .await
        .expect_err("busy");
    assert_eq!(busy_err.code(), "unavailable");
    assert!(busy_err.nothing_sent());

    // 3. bring_to_front enforces foreground gate; 4. VerifyState checks condition.
    assert_eq!(
        rig.engine
            .call(bound_ctx(), AppMethod::BringToFront, json!({}))
            .await
            .unwrap_err()
            .code(),
        "foreground_not_approved"
    );
    let verified = rig
        .engine
        .call(
            bound_ctx(),
            AppMethod::VerifyState,
            json!({"role": "AXStaticText", "value": "12", "timeoutMs": 500}),
        )
        .await
        .expect("verifyState");
    assert_eq!(
        (&verified.value["met"], &verified.value["category"]),
        (&json!(true), &json!("confirmed"))
    );

    // 5. preflight_batch atomically rejects [click, press(ctrl+v)].
    let refused_batch = rig
        .engine
        .preflight_batch(&[
            (
                ctx_at(101),
                AppMethod::Click,
                json!({"elementRef": elem_ref(&obs3, 1)}),
            ),
            (ctx_at(102), AppMethod::PressKey, json!({"key": "ctrl+v"})),
        ])
        .await
        .expect("batch rejected");
    assert_eq!(
        (
            refused_batch.len(),
            refused_batch[0].0,
            refused_batch[0].1.code(),
            refused_batch[1].0,
            refused_batch[1].1.code(),
            refused_batch[1].1.detail().map(|d| d.as_str())
        ),
        (
            2,
            101,
            "not_run",
            102,
            "permission_denied",
            Some("clipboard_paste_blocked")
        )
    );
}

#[cfg(unix)]
#[tokio::test]
async fn evidence_pipeline_wires_window_tracker_other_windows_close_guard_confirm_by_tree_and_stale_targets()
 {
    let extra = r#"
        state_reads = globals().get("_state_reads", 0)
        if name == "list_windows":
            windows = [
                {"window_id": 7, "pid": 42, "title": "Doc", "bounds": {"x": 0, "y": 0, "width": 400, "height": 300}, "is_on_screen": True, "layer": 0},
                {"window_id": 8, "pid": 42, "title": "Inspector", "bounds": {"x": 420, "y": 0, "width": 200, "height": 300}, "is_on_screen": True, "layer": 0}
            ]
            auth_ids = [7, 8]
            if globals().get("_clicked", False):
                windows.append({"window_id": 9, "pid": 42, "title": "Popup", "bounds": {"x": 100, "y": 100, "width": 240, "height": 180}, "is_on_screen": True, "layer": 0})
                auth_ids.append(9)
            reply_ok(req_id, {"enumeration_complete": True, "authoritative_window_ids": auth_ids, "windows": windows}); handled = True
        elif name == "get_window_state":
            state_reads += 1; globals()["_state_reads"] = state_reads
            la = "Apply" if state_reads == 1 else "Applied"
            reply_win(req_id, snap=f"snap-{state_reads}", md=f'- [0] AXWindow "Doc"\n  - [1] AXButton "{la}"\n  - [2] AXButton "Close"',
                elems=[
                    {"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{"x":0,"y":0,"w":400,"h":300}},
                    {"element_index":1,"element_token":"t1","parent_index":0,"role":"AXButton","label":la,"actions":["AXPress"],"frame":{"x":10,"y":10,"w":60,"h":24}},
                    {"element_index":2,"element_token":"t2","parent_index":0,"role":"AXButton","label":"Close","actions":["AXPress"],"frame":{"x":80,"y":10,"w":60,"h":24}}
                ]); handled = True
        elif name == "click":
            globals()["_clicked"] = True
            if args.get("element_token") == "t1":
                reply_ok(req_id, {"effect":"suspected_noop"}); handled = True
            elif args.get("element_token") == "t2":
                reply_ok(req_id, {"effect":"confirmed","hit":{"role":"AXButton","name":"close button"}}); handled = True
"#;
    let rig = DriverRig::plain(extra, desk_with(Some(AppAnswer::AlwaysAllow)));
    let mut bind_c = startup_ctx();
    bind_c.cell_id = "cell-ev".into();
    wait_fake_driver_startup(
        &rig.log,
        rig.engine.call(
            bind_c,
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind");

    let cell_ctx = |secs: u64| {
        let mut c = bound_ctx();
        c.cell_id = "cell-ev".into();
        c.deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
        c
    };
    let obs = rig
        .engine
        .call(cell_ctx(5), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    let other = obs.value["otherWindows"].as_array().expect("otherWindows");
    assert_eq!(
        (other.len(), &other[0]["window_id"], &other[0]["title"]),
        (1, &json!(8), &json!("Inspector"))
    );

    // 1. confirm_by_tree promotes suspected_noop -> confirmed and verify:true reports opened window 9.
    let apply = rig
        .engine
        .call(
            cell_ctx(15),
            AppMethod::Click,
            json!({"elementRef": elem_ref(&obs, 1), "verify": true}),
        )
        .await
        .expect("apply");
    assert_eq!(apply.value["category"], "confirmed");
    assert!(apply.value["evidence"].as_array().unwrap().iter().any(|e| {
        e.as_str()
            .is_some_and(|s| s.starts_with("observed:tree_changed:"))
    }));
    assert_eq!(apply.value["windows"]["opened"][0]["window_id"], 9);

    // 2. Unverified close button hit demotes to unverifiable.
    let close = rig
        .engine
        .call(
            cell_ctx(5),
            AppMethod::Click,
            json!({"elementRef": elem_ref(&obs, 2)}),
        )
        .await
        .expect("close");
    assert_eq!(
        (&close.value["category"], close.effect),
        (&json!("unverifiable"), Effect::Unknown)
    );

    // 3. finish_cell_windows reports windowsOpened.
    let finished = rig
        .engine
        .finish_cell_windows(&ThreadId::new("thread-a"), "cell-ev", false, None)
        .await
        .expect("finish");
    assert!(
        finished
            .windows_opened
            .as_ref()
            .is_some_and(|w| w.iter().any(|x| x["window_id"] == 9))
    );

    // 4. StaleTargets tracks dropped bindings on turn end and refuses with stale_reference.
    rig.engine
        .on_turn_ended("thread-a", 1, TurnEndReason::Stop)
        .await;
    {
        let inner = rig.engine.inner.lock().await;
        let step = inner
            .stale_targets
            .get(&ThreadId::new("thread-a"))
            .and_then(|st| st.stale_target_step_for(None, "t1", None))
            .expect("stale step");
        assert!(
            step.contains("earlier turn") && step.contains("com.apple.TextEdit"),
            "{step}"
        );
    }
    rig.engine.inner.lock().await.bindings.clear();
    assert_eq!(
        rig.engine
            .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
            .await
            .unwrap_err()
            .code(),
        "stale_reference"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn list_windows_deduplicates_list_apps_and_marks_held_windows() {
    let extra = r#"
        if name == "list_apps":
            reply_ok(req_id, {"apps": [{"pid": 42, "name": "TextEdit", "bundle_id": "com.apple.TextEdit"}, {"pid": 99, "name": "Notes", "bundle_id": "com.apple.Notes"}]}); handled = True
        elif name == "list_windows":
            reply_ok(req_id, {"windows": [{"window_id": 7, "pid": 42, "title": "Doc"}, {"window_id": 11, "pid": 99, "title": "Note"}]}); handled = True
"#;
    let rig = DriverRig::plain(extra, Arc::new(Desk::default()));
    rig.engine.inner.lock().await.leases.record_use(
        &ThreadId::new("holder"),
        &AppNeed::App {
            pid: 100,
            window_id: 1,
            app: Some("com.apple.TextEdit".into()),
        },
        now_ms(),
    );
    let mut c1 = startup_ctx();
    c1.thread = ThreadId::new("caller");
    wait_fake_driver_startup(
        &rig.log,
        rig.engine.call(c1, AppMethod::ListApps, json!({})),
    )
    .await
    .expect("list_apps");

    let mut c2 = ctx(None, None);
    c2.thread = ThreadId::new("caller");
    let win = rig
        .engine
        .call(c2, AppMethod::ListWindows, json!({}))
        .await
        .expect("list_windows");
    let rows = win.value["windows"].as_array().unwrap();
    assert_eq!(
        (&rows[0]["inUse"], &rows[0]["holderThreadId"]),
        (&json!(true), &json!("holder"))
    );
    assert!(rows[1].get("inUse").is_none() && win.value.get("holdersUnknown").is_none());
    assert_eq!(
        read_jsonl(&rig.log)
            .iter()
            .filter(|e| e["tool"] == "list_apps")
            .count(),
        1
    );
}

#[cfg(unix)]
#[tokio::test]
async fn escape_tap_transition_restarts_driver_and_person_stop_triggers_during_pending_approval() {
    use std::sync::atomic::Ordering;
    let rig = DriverRig::plain("", Arc::new(Desk::default()));

    #[cfg(not(target_os = "macos"))]
    assert!(!CuaAppEngine::host_escape_tap_available());

    rig.engine.update_escape_tap_available(false);
    rig.engine.restart_driver.store(false, Ordering::SeqCst);
    rig.engine.update_escape_tap_available(true);
    assert!(rig.engine.restart_driver.load(Ordering::SeqCst));
    rig.engine.restart_driver.store(false, Ordering::SeqCst);
    rig.engine.update_escape_tap_available(true);
    assert!(!rig.engine.restart_driver.load(Ordering::SeqCst));

    let err = rig
        .engine
        .call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        )
        .await
        .expect_err("needs approval");
    assert_eq!(err.code(), "app_needs_approval");
    assert_eq!(rig.engine.pending_approval_count.load(Ordering::Acquire), 1);

    rig.engine
        .build_driver_callbacks()
        .on_emergency_stop
        .unwrap()(EMERGENCY_STOP_ESC_REASON.to_owned());
    assert!(rig.engine.is_emergency_stopped());
}

#[cfg(unix)]
#[tokio::test]
async fn embedded_daemon_wires_emergency_stop_human_input_callbacks_and_cross_os_readiness() {
    let dir = tempfile::Builder::new()
        .prefix("cua-emb-cb-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("daemon-calls.jsonl");
    let extra = r#"
        if name == "check_permissions":
            reply_ok(req_id, {"accessibility": True, "screen_recording": True, "source": {"attribution": "host", "embedded": True, "pid": os.getpid(), "responsible_pid": os.getpid()}}); handled = True
"#;
    let launch = make_driver_launch(dir.path(), &log, extra);
    #[cfg(not(target_os = "macos"))]
    let launch_exe = launch.executable.clone();
    let engine = CuaAppEngine::new(
        Some(launch.clone()),
        Some(launch),
        desk_with(Some(AppAnswer::AlwaysAllow)),
    )
    .with_transport_override(DriverTransport::EmbeddedDaemon);

    let readiness = engine.readiness(&ThreadId::new("thread-a")).await;
    if let AppReadiness::NotReady { next_step, .. } = &readiness {
        assert!(!next_step.contains("macOS for now"), "{readiness:?}");
    }
    #[cfg(not(target_os = "macos"))]
    {
        let preflight =
            super::super::permissions::probe_platform_preflight(Some(&launch_exe), None);
        assert_eq!(
            matches!(readiness, AppReadiness::Ready),
            !preflight.has_blocking(),
            "{readiness:?}"
        );
    }

    bind_textedit(&engine, &log).await;
    assert_eq!(
        engine
            .inner
            .lock()
            .await
            .driver
            .as_ref()
            .map(CuaDriver::transport),
        Some(DriverTransport::EmbeddedDaemon)
    );
    assert!(engine.trigger_embedded_daemon_emergency_stop("person_esc"));
    assert!(engine.is_emergency_stopped());
    assert!(engine.resume_from_emergency_stop());
}

#[cfg(unix)]
#[tokio::test]
async fn engine_wires_strict_input_guards_hold_ms_and_replace_forwarding() {
    let extra = r#"
        if name in ("press_key", "type_text"):
            reply_ok(req_id, {"effect": "confirmed"}); handled = True
"#;
    let rig = DriverRig::bound(extra).await;

    rig.engine.set_strict_input_guards(true);
    assert_eq!(
        rig.engine
            .call(
                bound_ctx(),
                AppMethod::PressKey,
                json!({"key": "v", "modifiers": ["ctrl"]})
            )
            .await
            .unwrap_err()
            .code(),
        "permission_denied"
    );
    rig.engine.set_strict_input_guards(false);
    rig.engine
        .call(
            bound_ctx(),
            AppMethod::PressKey,
            json!({"key": "v", "modifiers": ["ctrl"]}),
        )
        .await
        .expect("allowed");

    rig.engine
        .call(
            bound_ctx(),
            AppMethod::PressKey,
            json!({"key": "a", "holdMs": 180}),
        )
        .await
        .expect("holdMs");
    rig.engine
        .call(
            bound_ctx(),
            AppMethod::TypeText,
            json!({"text": "replaced", "replace": true}),
        )
        .await
        .expect("replace");

    let logged = read_jsonl(&rig.log);
    assert!(
        logged
            .iter()
            .any(|e| e["tool"] == "press_key" && e["args"]["duration_ms"] == 180),
        "{logged:?}"
    );
    assert!(
        logged
            .iter()
            .any(|e| e["tool"] == "type_text" && e["args"]["replace"] == true),
        "{logged:?}"
    );
}

#[tokio::test]
async fn unbound_refused_call_never_leaks_untrusted_args_bundle_id_into_audit_jsonl() {
    struct FileAuditDesk {
        log: std::sync::Mutex<super::super::audit_log::AuditLog>,
    }
    #[async_trait]
    impl ApprovalDesk for FileAuditDesk {
        async fn ask(&self, _: &ThreadId, _: &RunId, _: &str) -> Result<(), ()> {
            Ok(())
        }
        async fn answer(&self, _: &ThreadId, _: &RunId, _: &str) -> Option<AppAnswer> {
            None
        }
        fn audit(&self, record: &super::super::audit_log::Record) -> std::io::Result<()> {
            self.log.lock().unwrap().append(record)
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let desk = Arc::new(FileAuditDesk {
        log: std::sync::Mutex::new(super::super::audit_log::AuditLog::open(dir.path()).unwrap()),
    });
    let engine = CuaAppEngine::new(None, None, desk);

    let err = engine.call(ctx(None, None), AppMethod::BindApp, json!({"bundle_id": "SECRET-CANARY-123", "bundleId": "SECRET-CANARY-123", "app_id": "SECRET-CANARY-123", "window_id": 999})).await.expect_err("refused");
    assert_eq!(err.code(), "computer_use_driver_missing");

    let raw = std::fs::read_to_string(dir.path().join("computer-audit.jsonl")).expect("audit log");
    assert!(!raw.contains("SECRET-CANARY-123"), "{raw}");
    for line in raw.lines() {
        let rec: Value = serde_json::from_str(line).unwrap();
        assert!(rec["bundle"].is_null() && rec["window"].is_null(), "{rec}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn cua_n1_mutation_on_ghost_window_stays_fail_closed_and_attaches_candidate_windows() {
    let extra = r#"
        if name == "invoke_menu":
            reply_err(req_id, {"effect":"refused","code":"window_not_key"}, "window 7 is not key"); handled = True
        elif name == "list_windows":
            prior = [json.loads(line) for line in open(LOG_PATH) if line.strip()]
            has_menu = any(p.get("tool") == "invoke_menu" for p in prior)
            wins = [{"window_id": 7, "pid": 42, "title": "Open", "app_name": "TextEdit", "is_on_screen": not has_menu, "layer": 0, "bounds": {"x": 0, "y": 0, "width": 500, "height": 400}}]
            if has_menu:
                wins.append({"window_id": 99, "pid": 42, "title": "Untitled", "app_name": "TextEdit", "is_on_screen": True, "layer": 0, "bounds": {"x": 100, "y": 50, "width": 600, "height": 400}})
            reply_ok(req_id, {"windows": wins}); handled = True
"#;
    let rig = DriverRig::plain(extra, desk_with(Some(AppAnswer::AlwaysAllow)));
    wait_fake_driver_startup(
        &rig.log,
        rig.engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7, "explicit_window_id": false}),
        ),
    )
    .await
    .expect("implicit bind");

    let mut call_ctx = ctx(
        Some(AppBinding {
            pid: 42,
            window_id: 7,
        }),
        Some(json!({"kind": "app", "id": "t_cuan1", "generation": 1})),
    );
    call_ctx.deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let reply = rig
        .engine
        .call(
            call_ctx,
            AppMethod::InvokeMenu,
            json!({"path": ["TextEdit", "Quit TextEdit"]}),
        )
        .await
        .expect("Tier 2 refusal");
    assert_eq!(
        (
            reply.effect,
            &reply.value["category"],
            &reply.value["refusal"]["refusalCode"]
        ),
        (Effect::NotSent, &json!("refused"), &json!("window_not_key"))
    );
    assert_eq!(
        reply.value["refusal"]["candidateWindows"],
        json!([{"windowId": 99, "title": "Untitled"}])
    );
    assert_eq!(
        rig.engine.inner.lock().await.bound[&(ThreadId::new("thread-a"), "t_cuan1".to_owned())]
            .window_id,
        7
    );
}

#[tokio::test]
async fn macos_script_runner_apps_are_refused_for_observation_focus_and_input() {
    use crate::cua::desktop::window_stack::{DeliveryMode, DesktopTargetSafetyOutcome, LiveWindowRecord, WindowStackTarget, check_desktop_target_safe};
    use crate::cua::manifest::SCRIPT_RUNNER_EXCLUDED_DETAIL;
    let check_refusal = |err: &AppError, label: &str| {
        assert_eq!((err.code(), err.effect(), err.detail().map(|d| d.as_str())), ("app_excluded", Effect::NotSent, Some(SCRIPT_RUNNER_EXCLUDED_DETAIL)), "{label}");
        let next = err.next_step().unwrap_or("");
        assert!(next.contains("sandboxed shell") && next.contains("directly"), "{label}: {next:?}");
    };
    for (idx, bundle_id) in ["com.apple.scripteditor2", "com.apple.ScriptEditor2", "com.apple.automator", "com.apple.Automator", "com.apple.shortcuts", "com.apple.Shortcuts"].iter().enumerate() {
        let desk = Arc::new(Desk::default());
        let engine = CuaAppEngine::new(None, None, desk.clone());
        let (pid, window_id, target_id) = (700 + idx as i64, 70 + idx as u64, format!("t-runner-{idx}"));
        let binding = AppBinding { pid, window_id };
        let target_ref = json!({"id": target_id, "kind": "app", "environmentId": "e", "runId": "r", "turnId": "turn-1", "generation": 1});
        let thread = ctx(None, None).thread;
        {
            let mut inner = engine.inner.lock().await;
            inner.bindings.insert((thread.clone(), pid as u64, window_id), ((*bundle_id).to_owned(), Some((*bundle_id).to_owned())));
            let mut bw = BoundWindow::new(target_ref.clone(), pid as u64, window_id, (*bundle_id).to_owned());
            bw.bundle_id = Some((*bundle_id).to_owned());
            bw.connection_generation = 1;
            inner.bound.insert((thread.clone(), target_id.clone()), bw);
        }
        check_refusal(&engine.call(ctx(None, None), AppMethod::LaunchApp, json!({"bundle_id": bundle_id})).await.unwrap_err(), bundle_id);
        for (method, args) in [(AppMethod::GetWindowState, json!({})), (AppMethod::Screenshot, json!({})), (AppMethod::BringToFront, json!({})), (AppMethod::Click, json!({"x": 10, "y": 10})), (AppMethod::TypeText, json!({"text": "do shell script"})), (AppMethod::PressKey, json!({"key": "Return"}))] {
            check_refusal(&engine.call(ctx(Some(binding), Some(target_ref.clone())), method, args).await.unwrap_err(), bundle_id);
        }
        check_refusal(&engine.read_structured_text_via_helper(pid as u32, Some(bundle_id)).await.unwrap_err(), bundle_id);
        check_refusal(&engine.refresh_menubar_shortcuts(&thread, &target_id).await.unwrap_err(), bundle_id);
        assert!(desk.asked.lock().unwrap().is_empty(), "excluded script runner {bundle_id} must never open an approval card");
        let win = LiveWindowRecord { window_id, pid: pid as u32, bundle_id: Some((*bundle_id).to_owned()), title: Some("Untitled".into()), title_readable: true, bounds: crate::cua::desktop::frames::Rect { x: 0.0, y: 0.0, w: 800.0, h: 600.0 }, layer: 0, z_order: 0, is_on_screen: true, alpha: 1.0, is_host_owned: false, is_goat_overlay: false };
        let target = WindowStackTarget { pid: pid as u32, window_id, bundle_id: Some((*bundle_id).to_owned()), private_mode_enabled: false, secure_input_active: false, helper_verifies_private_titles: true, overlay_pid: None, target_pid_alive: true };
        match check_desktop_target_safe(&target, DeliveryMode::CoordinateOrForeground, &[win], &[(100.0, 100.0)], &[]) {
            DesktopTargetSafetyOutcome::Unsafe(r) => assert!(r.code == "app_excluded" && r.detail == SCRIPT_RUNNER_EXCLUDED_DETAIL && r.next_step.contains("sandboxed shell") && r.next_step.contains("directly")),
            other => panic!("expected Unsafe refusal for {bundle_id}, got {other:?}"),
        }
    }
}
