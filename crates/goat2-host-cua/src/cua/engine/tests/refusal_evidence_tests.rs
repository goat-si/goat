#[cfg(unix)]
#[tokio::test]
async fn unknown_driver_refusal_passes_through_while_tier1_hard_blocks_and_batch_preflight_rejects_atomically()
 {
    let dir = tempfile::Builder::new()
        .prefix("cua-w1a-e2e-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "get_window_state":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "pid":42,"window_id":7,"window_title":"Doc",
                "window_bounds":{"x":0,"y":0,"width":400,"height":300},
                "tree_markdown":"- [0] AXWindow \"Doc\"\n  - [1] AXButton \"Pass\"\n  - [2] AXButton \"Hard\"\n  - [3] AXButton \"Partial\"\n  - [4] AXButton \"RpcErr\"\n  - [5] AXButton \"Busy\"",
                "elements_complete":True,"snapshot_id":"snap-w1a",
                "elements":[
                    {"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{"x":0,"y":0,"w":400,"h":300}},
                    {"element_index":1,"element_token":"t1","parent_index":0,"role":"AXButton","label":"Pass","actions":["AXPress"],"frame":{"x":10,"y":10,"w":50,"h":20}},
                    {"element_index":2,"element_token":"t2","parent_index":0,"role":"AXButton","label":"Hard","actions":["AXPress"],"frame":{"x":70,"y":10,"w":50,"h":20}},
                    {"element_index":3,"element_token":"t3","parent_index":0,"role":"AXButton","label":"Partial","actions":["AXPress"],"frame":{"x":130,"y":10,"w":50,"h":20}},
                    {"element_index":4,"element_token":"t4","parent_index":0,"role":"AXButton","label":"RpcErr","actions":["AXPress"],"frame":{"x":190,"y":10,"w":50,"h":20}},
                    {"element_index":5,"element_token":"t5","parent_index":0,"role":"AXButton","label":"Busy","actions":["AXPress"],"frame":{"x":250,"y":10,"w":50,"h":20}}
                ]
            })})
            handled = True
        elif name == "click":
            if args.get("element_token") == "t1" or args.get("x") == 11:
                send({"jsonrpc":"2.0","id":req_id,"result":err_result({
                    "effect":"refused",
                    "code":"future_unknown_code_xyz",
                    "retry_after_ms": 150,
                    "next_call": {"tool": "get_window_state", "arguments": {"pid": 42}}
                },"unknown operational refusal")})
                handled = True
            elif args.get("element_token") == "t2" or args.get("x") == 22:
                send({"jsonrpc":"2.0","id":req_id,"result":err_result({
                    "effect":"refused",
                    "code":"accessibility_denied"
                },"TCC missing")})
                handled = True
            elif args.get("element_token") == "t3" or args.get("x") == 33:
                send({"jsonrpc":"2.0","id":req_id,"result":err_result({
                    "effect":"partial",
                    "code":"interrupted"
                },"interrupted mid-click")})
                handled = True
            elif args.get("element_token") == "t4" or args.get("x") == 44:
                send({"jsonrpc":"2.0","id":req_id,"error":{
                    "code":-32000,
                    "message":"driver failed after posting click"
                }})
                handled = True
            elif args.get("element_token") == "t5" or args.get("x") == 55:
                send({"jsonrpc":"2.0","id":req_id,"result":err_result({
                    "effect":"refused",
                    "code":"desktop_busy"
                },"lease busy")})
                handled = True
        elif name == "bring_to_front":
            assert "target" not in args, f"bring_to_front must not include target: {args}"
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"confirmed","activated":True})})
            handled = True
        elif name == "verify_state":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"status":"satisfied"})})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "w1a-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk.clone());
    engine.set_strict_input_guards(true);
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
    let obs = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe window bounds");
    let elems = obs.value["elements"].as_array().unwrap();
    let ref_pass = elems.iter().find(|e| e["index"] == 1).unwrap()["ref"].clone();
    let ref_hard = elems.iter().find(|e| e["index"] == 2).unwrap()["ref"].clone();
    let ref_partial = elems.iter().find(|e| e["index"] == 3).unwrap()["ref"].clone();

    // 1. Tier 2 unknown driver refusal -> non-fatal Ok(AppReply) Pass-Through!
    let pass = engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": ref_pass}),
        )
        .await
        .expect("future_unknown_code_xyz must return non-fatal Pass-Through AppReply");
    assert_eq!(pass.effect, Effect::NotSent);
    assert_eq!(pass.value["category"], "refused");
    assert_eq!(pass.value["refusal"]["recoverable"], true);
    assert_eq!(pass.value["refusal"]["nothingSent"], true);
    assert_eq!(pass.value["refusal"]["effectStarted"], false);
    assert_eq!(pass.value["refusal"]["code"], "driver_refused");
    assert_eq!(
        pass.value["refusal"]["refusalCode"],
        "future_unknown_code_xyz"
    );
    assert_eq!(pass.value["refusal"]["retryAfterMs"], 150);
    assert_eq!(pass.value["refusal"]["nextCall"], "await app.observe()");

    // 2. Tier 1 OS TCC refusal -> Err(AppError) Hard-Block!
    let hard = engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": ref_hard}),
        )
        .await
        .expect_err("accessibility_denied must Hard-Block");
    assert_eq!(hard.code(), "permission_denied");
    assert!(hard.nothing_sent());

    // 2b. `isError: true` + `effect: "partial"` (possible_commit == true) MUST return
    //     Err(AppError) with Effect::Unknown (NEVER Pass-Through / nothingSent: true)!
    let partial_err = engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": ref_partial}),
        )
        .await
        .expect_err("isError: true + effect: partial must never pass through as NotSent");
    assert_eq!(partial_err.code(), "downstream_failure");
    assert_eq!(partial_err.effect(), Effect::Unknown);
    assert!(!partial_err.nothing_sent());

    // Re-observe after an Effect::Unknown click so subsequent elementRef calls stay fresh
    // across both macOS and Linux (window_points are macOS-only).
    let obs2 = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("re-observe before -32000 click");
    let ref_rpc_err = obs2.value["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["index"] == 4)
        .unwrap()["ref"]
        .clone();

    // 2c. JSON-RPC `-32000` error envelope MUST return Err(AppError) with Effect::Unknown!
    let rpc_err = engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": ref_rpc_err}),
        )
        .await
        .expect_err("JSON-RPC -32000 error must never pass through as NotSent");
    assert!(
        matches!(rpc_err.code(), "unknown_outcome" | "downstream_failure"),
        "unexpected code for JSON-RPC -32000 error: {}",
        rpc_err.code()
    );
    assert_eq!(rpc_err.effect(), Effect::Unknown);
    assert!(!rpc_err.nothing_sent());

    // Direct unit check on `can_pass_through_refusal` for JSON-RPC -32000 + status: not_started.
    let rpc_env = json!({
        "jsonrpc": "2.0",
        "id": 44,
        "error": {
            "code": -32000,
            "message": "driver failed after posting click",
            "data": {"safety": {"possibleCommit": true}}
        }
    });
    let rpc_screen_err = driver_error(&rpc_env, Some("click"), None).unwrap();
    assert!(rpc_screen_err.effect_started);
    assert!(!can_pass_through_refusal(
        "click",
        &rpc_env,
        &json!({}),
        &rpc_screen_err
    ));
    let not_started_env = json!({"status": "not_started", "error": {"message": "pipe closed"}});
    let not_started_err = driver_error(&not_started_env, Some("click"), None).unwrap();
    assert_eq!(not_started_err.code, "unavailable");
    assert!(!can_pass_through_refusal(
        "click",
        &not_started_env,
        &json!({}),
        &not_started_err
    ));

    // 2d. `unavailable` (e.g. desktop_busy / transport not_started) MUST return Err(AppError),
    //     never Tier 2 Pass-Through RefusedResult!
    let obs3 = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("re-observe before desktop_busy click");
    let elems3 = obs3.value["elements"].as_array().unwrap();
    let ref_pass = elems3.iter().find(|e| e["index"] == 1).unwrap()["ref"].clone();
    let ref_busy = elems3.iter().find(|e| e["index"] == 5).unwrap()["ref"].clone();
    let busy_err = engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": ref_busy}),
        )
        .await
        .expect_err("unavailable must return Err(AppError), not PassThroughRefusal");
    assert_eq!(busy_err.code(), "unavailable");
    assert!(busy_err.nothing_sent());

    // 3. `bring_to_front` enforces `wants_foreground` gate (`DF-601`).
    let front_err = engine
        .call(bound_ctx(), AppMethod::BringToFront, json!({}))
        .await
        .expect_err("bring_to_front without foreground approval must be refused");
    assert_eq!(front_err.code(), "foreground_not_approved");

    // 4. `AppMethod::VerifyState` with condition routes to `verify_state` (`DF-607`).
    let verified = engine
        .call(
            bound_ctx(),
            AppMethod::VerifyState,
            json!({"role": "AXStaticText", "value": "12", "timeoutMs": 500}),
        )
        .await
        .expect("verifyState with condition ok");
    assert_eq!(verified.value["met"], true);
    assert_eq!(verified.value["category"], "confirmed");

    // 5. `preflight_batch` atomically rejects `[click, press(ctrl+v)]` before dispatch (`DF-604`, `WL-406`).
    let mut ctx1 = bound_ctx();
    ctx1.call_id = 101;
    let mut ctx2 = bound_ctx();
    ctx2.call_id = 102;
    let refused_batch = engine
        .preflight_batch(&[
            (ctx1, AppMethod::Click, json!({"elementRef": ref_pass})),
            (ctx2, AppMethod::PressKey, json!({"key": "ctrl+v"})),
        ])
        .await
        .expect("batch containing ctrl+v must be atomically rejected by preflight_batch");
    assert_eq!(refused_batch.len(), 2);
    assert_eq!(refused_batch[0].0, 101);
    assert_eq!(refused_batch[0].1.code(), "not_run");
    assert_eq!(refused_batch[1].0, 102);
    assert_eq!(refused_batch[1].1.code(), "permission_denied");
    assert_eq!(
        refused_batch[1].1.detail().map(|d| d.as_str()),
        Some("clipboard_paste_blocked")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn evidence_pipeline_wires_window_tracker_other_windows_close_guard_confirm_by_tree_and_stale_targets()
 {
    let dir = tempfile::Builder::new()
        .prefix("cua-evidence-df205-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        state_reads = globals().get("_state_reads", 0)
        win_reads = globals().get("_win_reads", 0)
        if name == "list_windows":
            win_reads += 1
            globals()["_win_reads"] = win_reads
            # Initial bind sees window 7 and sibling window 8 (for obs.otherWindows).
            # Once a click was sent, window 9 is open so CellWindowTracker / verify report it.
            windows = [
                {"window_id": 7, "pid": 42, "title": "Doc", "bounds": {"x": 0, "y": 0, "width": 400, "height": 300}, "is_on_screen": True, "layer": 0},
                {"window_id": 8, "pid": 42, "title": "Inspector", "bounds": {"x": 420, "y": 0, "width": 200, "height": 300}, "is_on_screen": True, "layer": 0}
            ]
            auth_ids = [7, 8]
            if globals().get("_clicked", False):
                windows.append({"window_id": 9, "pid": 42, "title": "Popup", "bounds": {"x": 100, "y": 100, "width": 240, "height": 180}, "is_on_screen": True, "layer": 0})
                auth_ids.append(9)
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "enumeration_complete": True,
                "authoritative_window_ids": auth_ids,
                "windows": windows
            })})
            handled = True
        elif name == "get_window_state":
            state_reads += 1
            globals()["_state_reads"] = state_reads
            label_after = "Apply" if state_reads == 1 else "Applied"
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "pid":42,"window_id":7,"window_title":"Doc",
                "window_bounds":{"x":0,"y":0,"width":400,"height":300},
                "tree_markdown":f"- [0] AXWindow \"Doc\"\n  - [1] AXButton \"{label_after}\"\n  - [2] AXButton \"Close\"",
                "elements_complete":True,"snapshot_id":f"snap-{state_reads}",
                "elements":[
                    {"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{"x":0,"y":0,"w":400,"h":300}},
                    {"element_index":1,"element_token":"t1","parent_index":0,"role":"AXButton","label":label_after,"actions":["AXPress"],"frame":{"x":10,"y":10,"w":60,"h":24}},
                    {"element_index":2,"element_token":"t2","parent_index":0,"role":"AXButton","label":"Close","actions":["AXPress"],"frame":{"x":80,"y":10,"w":60,"h":24}}
                ]
            })})
            handled = True
        elif name == "click":
            globals()["_clicked"] = True
            tok = args.get("element_token")
            if tok == "t1":
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"suspected_noop"})})
                handled = True
            elif tok == "t2":
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                    "effect":"confirmed",
                    "hit":{"role":"AXButton","name":"close button"}
                })})
                handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "evidence-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk.clone());
    let mut bind_c = startup_ctx();
    bind_c.cell_id = "cell-ev".into();
    wait_fake_driver_startup(
        &log,
        engine.call(
            bind_c,
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind");
    let mut obs_c = bound_ctx();
    obs_c.cell_id = "cell-ev".into();
    let obs = engine
        .call(obs_c, AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    // known_windows from bind populates obs.otherWindows.
    let other = obs.value["otherWindows"]
        .as_array()
        .expect("otherWindows populated from CellWindowTracker/bound_windows");
    assert_eq!(other.len(), 1);
    assert_eq!(other[0]["window_id"], 8);
    assert_eq!(other[0]["title"], "Inspector");

    let elems = obs.value["elements"].as_array().unwrap();
    let ref_apply = elems.iter().find(|e| e["index"] == 1).unwrap()["ref"].clone();
    let ref_close = elems.iter().find(|e| e["index"] == 2).unwrap()["ref"].clone();

    // 1. confirm_by_tree promotes suspected_noop -> confirmed when tree changed, and verify: true reports opened window 9.
    let mut click_c = bound_ctx();
    click_c.cell_id = "cell-ev".into();
    click_c.deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let apply = engine
        .call(
            click_c,
            AppMethod::Click,
            json!({"elementRef": ref_apply, "verify": true}),
        )
        .await
        .expect("apply click");
    assert_eq!(apply.value["category"], "confirmed");
    let evs = apply.value["evidence"].as_array().unwrap();
    assert!(
        evs.iter().any(|e| e
            .as_str()
            .is_some_and(|s| s.starts_with("observed:tree_changed:"))),
        "confirm_by_tree evidence missing: {evs:?}"
    );
    assert_eq!(apply.value["windows"]["opened"][0]["window_id"], 9);

    // 2. Unverified close button hit is demoted by without_unproven_close to unverifiable.
    let mut close_c = bound_ctx();
    close_c.cell_id = "cell-ev".into();
    let close = engine
        .call(close_c, AppMethod::Click, json!({"elementRef": ref_close}))
        .await
        .expect("close click");
    assert_eq!(close.value["category"], "unverifiable");
    assert_eq!(close.effect, Effect::Unknown);

    // 3. finish_cell_windows finishes the cell tracker and reports windowsOpened.
    let finished = engine
        .finish_cell_windows(&ThreadId::new("thread-a"), "cell-ev", false, None)
        .await
        .expect("finish_cell_windows");
    assert!(
        finished
            .windows_opened
            .as_ref()
            .is_some_and(|w| w.iter().any(|x| x["window_id"] == 9)),
        "expected window 9 in finished cell outcome: {finished:?}"
    );

    // 4. StaleTargets tracks dropped bindings on turn end and gives stale_reference.
    engine
        .on_turn_ended("thread-a", 1, TurnEndReason::Stop)
        .await;
    {
        let inner = engine.inner.lock().await;
        let step = inner
            .stale_targets
            .get(&ThreadId::new("thread-a"))
            .and_then(|st| st.stale_target_step_for(None, "t1", None))
            .expect("StaleTargets must record turn_ended drop");
        assert!(step.contains("earlier turn"), "{step}");
        assert!(step.contains("com.apple.TextEdit"), "{step}");
    }
    // Clear bindings as a new turn would, then verify bound_window consults StaleTargets.
    engine.inner.lock().await.bindings.clear();
    let stale_err = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect_err("stale target must be refused");
    assert_eq!(stale_err.code(), "stale_reference");
}

#[cfg(unix)]
#[tokio::test]
async fn list_windows_deduplicates_list_apps_and_marks_held_windows() {
    let dir = tempfile::Builder::new()
        .prefix("cua-list-dedup-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "list_apps":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "apps":[
                    {"pid": 42, "name": "TextEdit", "bundle_id": "com.apple.TextEdit"},
                    {"pid": 99, "name": "Notes", "bundle_id": "com.apple.Notes"}
                ]
            })})
            handled = True
        elif name == "list_windows":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "windows":[
                    {"window_id": 7, "pid": 42, "title": "Doc"},
                    {"window_id": 11, "pid": 99, "title": "Note"}
                ]
            })})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "list-dedup-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    // Thread "holder" holds a lease on com.apple.TextEdit (different pid 100 so only app-key match finds pid 42!).
    {
        let mut inner = engine.inner.lock().await;
        inner.leases.record_use(
            &ThreadId::new("holder"),
            &AppNeed::App {
                pid: 100,
                window_id: 1,
                app: Some("com.apple.TextEdit".into()),
            },
            now_ms(),
        );
    }

    // First list_apps caches app rows; subsequent list_windows reuses them without a second list_apps RPC.
    let mut c1 = startup_ctx();
    c1.thread = ThreadId::new("caller");
    wait_fake_driver_startup(&log, engine.call(c1, AppMethod::ListApps, json!({})))
        .await
        .expect("list_apps");

    let mut c2 = ctx(None, None);
    c2.thread = ThreadId::new("caller");
    let win = engine
        .call(c2, AppMethod::ListWindows, json!({}))
        .await
        .expect("list_windows");
    let rows = win.value["windows"].as_array().unwrap();
    assert_eq!(
        rows[0]["inUse"], true,
        "pid 42 must be marked inUse via app listing"
    );
    assert_eq!(rows[0]["holderThreadId"], "holder");
    assert!(rows[1].get("inUse").is_none());
    assert!(win.value.get("holdersUnknown").is_none());

    let list_apps_count = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter(|line| {
            serde_json::from_str::<Value>(line)
                .ok()
                .and_then(|v| {
                    v.get("tool")
                        .and_then(Value::as_str)
                        .map(|s| s == "list_apps")
                })
                .unwrap_or(false)
        })
        .count();
    assert_eq!(
        list_apps_count, 1,
        "list_windows must reuse cached list_apps instead of firing a duplicate RPC"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn escape_tap_transition_restarts_driver_and_person_stop_triggers_during_pending_approval() {
    let dir = tempfile::Builder::new()
        .prefix("cua-df705-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, "");
    let exe = write_fake_mcp_executable(dir.path(), "df705-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    // Leave `desk.answer = None` so `approved()` opens a pending approval and returns `app_needs_approval`.
    let engine = CuaAppEngine::new(Some(launch), None, desk.clone());

    // On non-macOS, host_escape_tap_available reflects real hook capability (false), not blind true.
    #[cfg(not(target_os = "macos"))]
    assert!(
        !CuaAppEngine::host_escape_tap_available(),
        "non-macOS host_escape_tap_available must not blindly return true"
    );

    // Transition false -> true sets restart_driver so the driver rebinds the Esc tap.
    engine.update_escape_tap_available(false);
    engine
        .restart_driver
        .store(false, std::sync::atomic::Ordering::SeqCst);
    engine.update_escape_tap_available(true);
    assert!(
        engine
            .restart_driver
            .load(std::sync::atomic::Ordering::SeqCst),
        "false -> true escape_tap_available transition must arm restart_driver"
    );
    // Repeating true -> true does not re-arm restart_driver.
    engine
        .restart_driver
        .store(false, std::sync::atomic::Ordering::SeqCst);
    engine.update_escape_tap_available(true);
    assert!(
        !engine
            .restart_driver
            .load(std::sync::atomic::Ordering::SeqCst)
    );

    // Open a pending approval (with no active session or lease yet) and verify personStop triggers emergency stop.
    let err = engine
        .call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        )
        .await
        .expect_err("unapproved app must ask for approval");
    assert_eq!(err.code(), "app_needs_approval");
    assert_eq!(
        engine
            .pending_approval_count
            .load(std::sync::atomic::Ordering::Acquire),
        1
    );

    let callbacks = engine.build_driver_callbacks();
    callbacks
        .on_emergency_stop
        .expect("on_emergency_stop callback")(EMERGENCY_STOP_ESC_REASON.to_owned());
    assert!(
        engine.is_emergency_stopped(),
        "personStop must trigger emergency stop while an approval prompt is pending"
    );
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
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "accessibility": True,
                "screen_recording": True,
                "source": {"attribution": "host", "embedded": True, "pid": os.getpid(), "responsible_pid": os.getpid()}
            })})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "emb-cb-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch.clone()), Some(launch.clone()), desk.clone())
        .with_transport_override(DriverTransport::EmbeddedDaemon);

    // Cross-OS readiness must NOT return "macOS for now" when a direct transport is configured.
    let readiness = engine.readiness(&ThreadId::new("thread-a")).await;
    if let AppReadiness::NotReady { next_step, .. } = &readiness {
        assert!(
            !next_step.contains("macOS for now"),
            "configured cross-OS transport must not hit macOS-for-now hard-refusal: {readiness:?}"
        );
    }
    #[cfg(not(target_os = "macos"))]
    {
        let preflight =
            super::super::permissions::probe_platform_preflight(Some(&launch.executable), None);
        if preflight.has_blocking() {
            assert!(
                matches!(readiness, AppReadiness::NotReady { .. }),
                "blocking cross-OS preflight must fail closed: {readiness:?}"
            );
        } else {
            assert_eq!(readiness, AppReadiness::Ready);
        }
    }

    // Start EmbeddedDaemon via bind_app and verify EmbeddedDaemon callbacks are wired.
    wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind over EmbeddedDaemon");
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
    // Active session is touched on bind; EmbeddedDaemon emergency-stop callback must trigger immediately.
    assert!(engine.trigger_embedded_daemon_emergency_stop("person_esc"));
    assert!(
        engine.is_emergency_stopped(),
        "EmbeddedDaemon emergency-stop callback must trigger host-wide emergency stop"
    );
    assert!(engine.resume_from_emergency_stop());
}

#[cfg(unix)]
#[tokio::test]
async fn engine_wires_strict_input_guards_hold_ms_and_replace_forwarding() {
    let dir = tempfile::Builder::new()
        .prefix("cua-df307-df411-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "press_key":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"confirmed"})})
            handled = True
        elif name == "type_text":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"confirmed"})})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "df307-driver", &script);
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

    // Strict input guards are opt-in: opted in they block paste; turned off again they allow it.
    engine.set_strict_input_guards(true);
    let blocked = engine
        .call(
            bound_ctx(),
            AppMethod::PressKey,
            json!({"key": "v", "modifiers": ["ctrl"]}),
        )
        .await
        .expect_err("strict guards must block ctrl+v");
    assert_eq!(blocked.code(), "permission_denied");

    engine.set_strict_input_guards(false);
    engine
        .call(
            bound_ctx(),
            AppMethod::PressKey,
            json!({"key": "v", "modifiers": ["ctrl"]}),
        )
        .await
        .expect("disabling strict_input_guards allows ctrl+v");

    // holdMs -> duration_ms and type_text replace: true forward cleanly to the driver.
    engine
        .call(
            bound_ctx(),
            AppMethod::PressKey,
            json!({"key": "a", "holdMs": 180}),
        )
        .await
        .expect("holdMs forwarded");
    engine
        .call(
            bound_ctx(),
            AppMethod::TypeText,
            json!({"text": "replaced", "replace": true}),
        )
        .await
        .expect("replace forwarded");

    let logged: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect();
    assert!(
        logged
            .iter()
            .any(|e| e["tool"] == "press_key" && e["args"]["duration_ms"] == 180),
        "expected duration_ms=180 in driver log: {logged:?}"
    );
    assert!(
        logged
            .iter()
            .any(|e| e["tool"] == "type_text" && e["args"]["replace"] == true),
        "expected replace=true in driver log: {logged:?}"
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
    let audit_log = super::super::audit_log::AuditLog::open(dir.path()).unwrap();
    let desk = Arc::new(FileAuditDesk {
        log: std::sync::Mutex::new(audit_log),
    });
    let engine = CuaAppEngine::new(None, None, desk);

    let err = engine
        .call(
            ctx(None, None),
            AppMethod::BindApp,
            json!({
                "bundle_id": "SECRET-CANARY-123",
                "bundleId": "SECRET-CANARY-123",
                "app_id": "SECRET-CANARY-123",
                "window_id": 999
            }),
        )
        .await
        .expect_err("unbound call without driver must be refused");
    assert_eq!(err.code(), "computer_use_driver_missing");

    let audit_path = dir.path().join("computer-audit.jsonl");
    let raw = std::fs::read_to_string(&audit_path).expect("computer-audit.jsonl exists");
    assert!(
        !raw.contains("SECRET-CANARY-123"),
        "untrusted caller args.bundle_id must NEVER leak into computer-audit.jsonl: {raw}"
    );
    for line in raw.lines() {
        let rec: Value = serde_json::from_str(line).unwrap();
        assert!(
            rec["bundle"].is_null(),
            "unbound refused call must not attribute caller bundle_id: {rec}"
        );
        assert!(
            rec["window"].is_null(),
            "unbound refused call must not attribute caller window_id: {rec}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn cua_n1_mutation_on_ghost_window_stays_fail_closed_and_attaches_candidate_windows() {
    let dir = tempfile::Builder::new()
        .prefix("cua-n1-mut-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "invoke_menu":
            send({"jsonrpc":"2.0","id":req_id,"result":err_result({"effect":"refused","code":"window_not_key"},"window 7 is not key")})
            handled = True
        elif name == "list_windows":
            # After initial bind (when window 7 is on-screen), subsequent list_windows reports
            # window 7 hidden (`is_on_screen: False`) and replacement window 99 ("Untitled") live.
            with open(LOG_PATH, "r") as f:
                prior = [json.loads(line) for line in f if line.strip()]
            has_menu = any(p.get("tool") == "invoke_menu" for p in prior)
            if has_menu:
                wins = [
                    {"window_id": 7, "pid": 42, "title": "Open", "app_name": "TextEdit", "is_on_screen": False, "layer": 0, "bounds": {"x": 0, "y": 0, "width": 500, "height": 400}},
                    {"window_id": 99, "pid": 42, "title": "Untitled", "app_name": "TextEdit", "is_on_screen": True, "layer": 0, "bounds": {"x": 100, "y": 50, "width": 600, "height": 400}},
                ]
            else:
                wins = [
                    {"window_id": 7, "pid": 42, "title": "Open", "app_name": "TextEdit", "is_on_screen": True, "layer": 0, "bounds": {"x": 0, "y": 0, "width": 500, "height": 400}},
                ]
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"windows": wins})})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "cuan1-mut-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    // Implicit bind (`explicit_window_id: false`) on window 7 ("Open" panel).
    wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7, "explicit_window_id": false}),
        ),
    )
    .await
    .expect("implicit bind_app");

    // Mutation (`invoke_menu`) on ghost window 7 MUST fail closed (refused, never retargeted to 99)
    // and attach `candidateWindows` pointing at live window 99 ("Untitled").
    let target_ref = json!({"kind": "app", "id": "t_cuan1", "generation": 1});
    let mut call_ctx = ctx(Some(AppBinding { pid: 42, window_id: 7 }), Some(target_ref));
    call_ctx.deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let reply = engine
        .call(
            call_ctx,
            AppMethod::InvokeMenu,
            json!({"path": ["TextEdit", "Quit TextEdit"]}),
        )
        .await
        .expect("Tier 2 window_not_key pass-through refusal");
    assert_eq!(reply.effect, Effect::NotSent);
    assert_eq!(reply.value["category"], json!("refused"));
    assert_eq!(reply.value["refusal"]["refusalCode"], json!("window_not_key"));
    assert_eq!(
        reply.value["refusal"]["candidateWindows"],
        json!([{"windowId": 99, "title": "Untitled"}])
    );
    // Bound window MUST NOT have been silently rebound by a mutation!
    let inner = engine.inner.lock().await;
    let bound = inner
        .bound
        .get(&(ThreadId::new("thread-a"), "t_cuan1".to_owned()))
        .expect("bound window exists");
    assert_eq!(bound.window_id, 7, "mutation must NEVER silently retarget bound.window_id");
}
