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
async fn windows_notepad_close_button_confirms_only_when_window_closes_cleanly() {
    use rmcp::ServiceExt as _;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    // Modes: 0=close err+gone, 1=close ok+unverifiable+gone on poll 2,
    // 2=close err+save dialog keeps window open, 3=non-close Apply err+crash gone.
    async fn run_case(mode: u8) -> (Result<AppReply, AppError>, usize) {
        let list_calls = Arc::new(AtomicUsize::new(0));
        let list_calls_srv = list_calls.clone();
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        tokio::spawn(async move {
            let (read_half, mut write_half) = tokio::io::split(server_io);
            let mut lines = BufReader::new(read_half).lines();
            let mut clicked = false;
            while let Ok(Some(line)) = lines.next_line().await {
                let message: Value = serde_json::from_str(&line).unwrap();
                let Some(id) = message.get("id") else {
                    continue;
                };
                let result = if message["method"] == "initialize" {
                    json!({
                        "protocolVersion": "2024-11-05",
                        "capabilities": {"tools": {}},
                        "serverInfo": {
                            "name": "fake-cua-driver",
                            "version": crate::cua::pin::DRIVER_VERSION,
                        },
                    })
                } else {
                    let tool = message["params"]["name"].as_str().unwrap_or_default();
                    match tool {
                        "get_window_state" => json!({
                            "content": [{"type": "text", "text": "ok"}],
                            "structuredContent": {
                                "pid": 42,
                                "window_id": 77,
                                "title": "Untitled - Notepad",
                                "snapshot_id": "snap-notepad-1",
                                "tree_markdown": "- [0] Window \"Untitled - Notepad\"\n  - [1] Button \"Close Tab\" [id=CloseButton]\n  - [2] Button \"Apply\"",
                                "elements": [
                                    {"element_index": 0, "element_token": "t0", "role": "Window", "label": "Untitled - Notepad", "frame": {"x": 0, "y": 0, "w": 640, "h": 480}},
                                    {"element_index": 1, "element_token": "t1", "parent_index": 0, "role": "Button", "label": "Close Tab", "identifier": "CloseButton", "actions": ["invoke"], "frame": {"x": 180, "y": 8, "w": 24, "h": 24}},
                                    {"element_index": 2, "element_token": "t2", "parent_index": 0, "role": "Button", "label": "Apply", "actions": ["invoke"], "frame": {"x": 20, "y": 40, "w": 60, "h": 24}}
                                ]
                            },
                            "isError": false,
                        }),
                        "click" => {
                            clicked = true;
                            let is_err = mode != 1;
                            json!({
                                "content": [{"type": "text", "text": "UIA Invoke on [1]"}],
                                "structuredContent": {"path": "ax", "verified": false, "effect": "unverifiable"},
                                "isError": is_err,
                            })
                        }
                        "list_windows" => {
                            let n = if clicked {
                                list_calls_srv.fetch_add(1, Ordering::SeqCst) + 1
                            } else {
                                0
                            };
                            let windows = match (clicked, mode, n) {
                                (false, _, _) => vec![
                                    json!({"window_id": 77, "pid": 42, "title": "Untitled - Notepad", "is_on_screen": true, "layer": 0}),
                                ],
                                (true, 0 | 3, _) => vec![],
                                (true, 1, 1) => vec![
                                    json!({"window_id": 77, "pid": 42, "title": "Untitled - Notepad", "is_on_screen": true, "layer": 0}),
                                ],
                                (true, 1, _) => vec![],
                                (true, 2, _) => vec![
                                    json!({"window_id": 77, "pid": 42, "title": "Untitled - Notepad", "is_on_screen": true, "layer": 0}),
                                    json!({"window_id": 88, "pid": 42, "title": "Notepad", "is_on_screen": true, "layer": 0}),
                                ],
                                _ => vec![],
                            };
                            // Windows driver omits enumeration_complete/authoritative_window_ids;
                            // non-Windows tests supply authoritative fields matching macOS.
                            let sc = if cfg!(windows) {
                                json!({"windows": windows, "current_space_id": Value::Null, "_legacy_windows": []})
                            } else {
                                let auth_ids: Vec<Value> =
                                    windows.iter().map(|w| w["window_id"].clone()).collect();
                                json!({"enumeration_complete": true, "authoritative_window_ids": auth_ids, "windows": windows})
                            };
                            json!({
                                "content": [{"type": "text", "text": "ok"}],
                                "structuredContent": sc,
                                "isError": false,
                            })
                        }
                        _ => json!({
                            "content": [{"type": "text", "text": "ok"}],
                            "structuredContent": {"ok": true},
                            "isError": false,
                        }),
                    }
                };
                let reply = json!({"jsonrpc": "2.0", "id": id, "result": result});
                let line = format!("{reply}\n");
                if write_half.write_all(line.as_bytes()).await.is_err() {
                    return;
                }
            }
        });
        let client = ().serve(client_io).await.expect("in-memory MCP handshake");
        let app = admitted_app_from_id("Notepad.exe".to_owned());
        let driver = CuaDriver::from_test_mcp_service(
            client,
            crate::cua::pin::DRIVER_VERSION.to_owned(),
            capability_manifest(&[app], None),
        );
        let dir = tempfile::tempdir().unwrap();
        let launch = DriverLaunch {
            executable: dir.path().join("in-memory-notepad-driver"),
            state_dir: dir.path().to_path_buf(),
            helper: None,
        };
        let desk = desk_with(Some(AppAnswer::AlwaysAllow));
        let engine = CuaAppEngine::new(Some(launch), None, desk);
        let thread = ThreadId::new("thr_notepad_close");
        {
            let mut inner = engine.inner.lock().await;
            inner.driver = Some(driver);
            inner.generation = 1;
            inner.admitted.insert("Notepad.exe".to_owned());
            inner.bindings.insert(
                (thread.clone(), 42, 77),
                ("Notepad.exe".to_owned(), Some("Notepad.exe".to_owned())),
            );
        }
        let make_ctx = |call_id: u64| AppCallCtx {
            binding_hints: crate::screen::ScreenBindingHints::default(),
            thread: thread.clone(),
            run_id: RunId::new("run_notepad"),
            turn_id: "turn-1".into(),
            cell_id: "cell-notepad".into(),
            call_id,
            binding: Some(AppBinding {
                pid: 42,
                window_id: 77,
            }),
            target_ref: Some(json!({"id": "target-np", "surfaceGeneration": 1})),
            limits: AppLimits::default(),
            secret_requests: None,
            deadline: tokio::time::Instant::now() + Duration::from_secs(10),
        };
        let obs = engine
            .call(make_ctx(1), AppMethod::GetWindowState, json!({}))
            .await
            .expect("observe");
        let target_idx = if mode == 3 { 2 } else { 1 };
        let res = engine
            .call(
                make_ctx(2),
                AppMethod::Click,
                json!({"elementRef": elem_ref(&obs, target_idx)}),
            )
            .await;
        (res, list_calls.load(Ordering::SeqCst))
    }

    // 1. #8257: CloseButton error+unverifiable + clean window disappearance -> confirmed.
    let (closed_err, _) = run_case(0).await;
    let closed_err = closed_err.expect("clean CloseButton close must confirm, not unknown_outcome");
    assert_eq!(
        closed_err.value["category"], "confirmed",
        "{}",
        closed_err.value
    );
    let ev: Vec<&str> = closed_err.value["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(ev.contains(&"observed:window_closed"), "{ev:?}");
    assert!(ev.contains(&"observed:expected_dismissal"), "{ev:?}");

    // 2. CloseButton non-error unverifiable (UIA Invoke S_OK) + delayed teardown -> confirmed.
    let (closed_ok, polls) = run_case(1).await;
    let closed_ok = closed_ok.expect("clean CloseButton S_OK close must confirm");
    assert_eq!(
        closed_ok.value["category"], "confirmed",
        "{}",
        closed_ok.value
    );
    assert_eq!(
        polls, 2,
        "expected brief settle poll to catch delayed close"
    );

    // 3. CloseButton with Save prompt keeping window open -> stays unknown_outcome and stops early.
    let (still_open, save_polls) = run_case(2).await;
    let err = still_open.expect_err("window still open with Save prompt must not confirm");
    assert_eq!(err.code(), "unknown_outcome");
    assert_eq!(
        save_polls, 1,
        "new Save dialog should abort extra close polls"
    );

    // 4. Non-close Apply button crash/disappearance -> stays unknown_outcome (never confirmed).
    let (crashed, crash_polls) = run_case(3).await;
    let crash_err =
        crashed.expect_err("unexpected crash on non-close click must stay unknown_outcome");
    assert_eq!(crash_err.code(), "unknown_outcome");
    assert_eq!(crash_polls, 0, "non-close action must not probe closure");
}
