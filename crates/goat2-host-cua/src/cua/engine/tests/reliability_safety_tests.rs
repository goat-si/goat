// End-to-end engine & driver tests for PRD Part 4 (Desktop CUA Reliability & Safety).

#[cfg(unix)]
#[tokio::test]
async fn silent_ax_value_drop_downgrades_to_not_sent_refusal_while_applied_write_confirms() {
    let dir = tempfile::Builder::new()
        .prefix("cua-p4-axval-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let state_file = dir.path().join("field_val.txt");
    let extra = format!(
        r#"
        state_file = {state_file:?}
        if name == "get_window_state":
            cur = "initial_val"
            if os.path.exists(state_file):
                cur = open(state_file).read()
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{
                "pid":42,"window_id":7,"window_title":"Editor",
                "window_bounds":{{"x":0,"y":0,"width":500,"height":400}},
                "tree_markdown":f'- [0] AXWindow "Editor"\n  - [1] AXTextField "Title" value="{{cur}}"',
                "elements_complete":True,"snapshot_id":"snap-ax",
                "elements":[
                    {{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Editor","frame":{{"x":0,"y":0,"w":500,"h":400}}}},
                    {{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXTextField","label":"Title","identifier":"doc-title","value":cur,"editable":True,"settable":True,"frame":{{"x":10,"y":10,"w":200,"h":30}}}}
                ]
            }})}})
            handled = True
        elif name == "set_value":
            val = args.get("value", "")
            # Simulate silent AXValue drop for "silent_drop_secret_value" while applying "applied_value".
            if val == "applied_value":
                open(state_file, "w").write(val)
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"effect":"confirmed"}})}})
            handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "p4-axval-driver", &script);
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

    let obs = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    let elems = obs.value["elements"].as_array().unwrap();
    let el_ref = elems.iter().find(|e| e["index"] == 1).unwrap()["ref"].clone();

    // 1. Silent drop: driver returns confirmed, readback proves unchanged -> Tier 2 Refused, NotSent, zero PII.
    let dropped = engine
        .call(
            bound_ctx(),
            AppMethod::SetValue,
            json!({"elementRef": el_ref, "value": "silent_drop_secret_value"}),
        )
        .await
        .expect("silent drop returns structured refusal");
    assert_eq!(dropped.effect, Effect::NotSent);
    assert_eq!(dropped.value["category"], "refused");
    assert_eq!(dropped.value["refusal"]["code"], "ax_value_not_applied");
    let serialized = dropped.value.to_string();
    assert!(!serialized.contains("silent_drop_secret_value"));
    assert!(!serialized.contains("initial_val"));

    // 2. Real applied write: readback matches -> Dispatched with observed:ax_value_verified.
    let applied = engine
        .call(
            bound_ctx(),
            AppMethod::SetValue,
            json!({"elementRef": el_ref, "value": "applied_value"}),
        )
        .await
        .expect("applied write succeeds");
    assert_eq!(applied.effect, Effect::Started);
    assert_eq!(applied.value["category"], "confirmed");
    let evidence = applied.value["evidence"].as_array().unwrap();
    assert!(evidence.iter().any(|v| v == "observed:ax_value_verified"));
}

#[cfg(unix)]
#[tokio::test]
async fn stale_element_recovery_retries_once_after_fresh_read_and_succeeds() {
    let dir = tempfile::Builder::new()
        .prefix("cua-p4-recover-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let count_file = dir.path().join("obs_count.txt");
    let extra = format!(
        r#"
        count_file = {count_file:?}
        if name == "get_window_state":
            n = int(open(count_file).read()) if os.path.exists(count_file) else 0
            n += 1
            open(count_file, "w").write(str(n))
            tok = "t1_v1" if n == 1 else "t1_v2"
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{
                "pid":42,"window_id":7,"window_title":"Doc",
                "window_bounds":{{"x":0,"y":0,"width":500,"height":400}},
                "tree_markdown":'- [0] AXWindow "Doc"\n  - [1] AXButton "Save"',
                "elements_complete":True,"snapshot_id":f"snap-{{n}}",
                "elements":[
                    {{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{{"x":0,"y":0,"w":500,"h":400}}}},
                    {{"element_index":1,"element_token":tok,"parent_index":0,"role":"AXButton","label":"Save","identifier":"save-btn","actions":["AXPress"],"frame":{{"x":20,"y":20,"w":80,"h":30}}}}
                ]
            }})}})
            handled = True
        elif name == "click":
            if args.get("element_token") == "t1_v1":
                send({{"jsonrpc":"2.0","id":req_id,"result":err_result({{
                    "effect":"refused",
                    "code":"stale_element_token"
                }},"stale token")}})
            else:
                send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"effect":"confirmed"}})}})
            handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "p4-recover-driver", &script);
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

    let obs = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    let elems = obs.value["elements"].as_array().unwrap();
    let el_ref = elems.iter().find(|e| e["index"] == 1).unwrap()["ref"].clone();

    let clicked = engine
        .call(bound_ctx(), AppMethod::Click, json!({"elementRef": el_ref}))
        .await
        .expect("stale element should auto-recover once");
    assert_eq!(clicked.effect, Effect::Started);
    assert_eq!(clicked.value["category"], "confirmed");
    let evidence = clicked.value["evidence"].as_array().unwrap();
    assert!(evidence.iter().any(|v| v == "observed:element_recovered:id"));
}

#[cfg(unix)]
#[tokio::test]
async fn snapshot_since_delta_scrubs_secure_fields_and_purges_on_emergency_stop() {
    let dir = tempfile::Builder::new()
        .prefix("cua-p4-delta-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let count_file = dir.path().join("snap_n.txt");
    let extra = format!(
        r#"
        count_file = {count_file:?}
        if name == "get_window_state":
            n = int(open(count_file).read()) if os.path.exists(count_file) else 0
            n += 1
            open(count_file, "w").write(str(n))
            if n == 1:
                els = [
                    {{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Auth","frame":{{"x":0,"y":0,"w":500,"h":400}}}},
                    {{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXTextField","label":"User","identifier":"user","value":"alice","frame":{{"x":10,"y":10,"w":200,"h":30}}}},
                    {{"element_index":2,"element_token":"t2","parent_index":0,"role":"AXTextField","subrole":"AXSecureTextField","label":"Pass","identifier":"pass","value":"s3cr3t","frame":{{"x":10,"y":50,"w":200,"h":30}}}}
                ]
                md = '- [0] AXWindow "Auth"\n  - [1] AXTextField "User" value="alice"\n  - [2] AXTextField "Pass" value="s3cr3t"'
            else:
                els = [
                    {{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Auth","frame":{{"x":0,"y":0,"w":500,"h":400}}}},
                    {{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXTextField","label":"User","identifier":"user","value":"bob","frame":{{"x":10,"y":10,"w":200,"h":30}}}},
                    {{"element_index":2,"element_token":"t2","parent_index":0,"role":"AXTextField","subrole":"AXSecureTextField","label":"Pass","identifier":"pass","value":"new_s3cr3t","frame":{{"x":10,"y":50,"w":200,"h":30}}}},
                    {{"element_index":3,"element_token":"t3","parent_index":0,"role":"AXButton","label":"Continue","identifier":"cont","frame":{{"x":10,"y":90,"w":100,"h":30}}}}
                ]
                md = '- [0] AXWindow "Auth"\n  - [1] AXTextField "User" value="bob"\n  - [2] AXTextField "Pass" value="new_s3cr3t"\n  - [3] AXButton "Continue"'
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{
                "pid":42,"window_id":7,"window_title":"Auth",
                "window_bounds":{{"x":0,"y":0,"width":500,"height":400}},
                "tree_markdown":md,
                "elements_complete":True,"snapshot_id":f"snap-{{n}}",
                "elements":els
            }})}})
            handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "p4-delta-driver", &script);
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

    let _obs1 = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("obs1");
    let obs2 = engine
        .call(
            bound_ctx(),
            AppMethod::GetWindowState,
            json!({"since": "snap-1"}),
        )
        .await
        .expect("obs2 with since");
    let delta = &obs2.value["snapshotDelta"];
    assert_eq!(delta["sinceSnapshotId"], "snap-1");
    assert_eq!(delta["unchanged"], false);
    assert!(!delta["added"].as_array().unwrap().is_empty());
    assert!(!delta["updated"].as_array().unwrap().is_empty());
    let delta_str = delta.to_string();
    assert!(!delta_str.contains("s3cr3t"));
    assert!(!delta_str.contains("new_s3cr3t"));

    // Emergency stop purges snapshot baselines (both ScreenObservations.snapshots and SnapshotDeltaStore).
    let _ = engine.emergency_stop_all("test_purge").await;
    assert!(engine.resume_from_emergency_stop());
    let obs3_err = engine
        .call(
            bound_ctx(),
            AppMethod::GetWindowState,
            json!({"since": "snap-1"}),
        )
        .await
        .expect_err("obs3 after stop must fail closed with SNAPSHOT_NOT_FOUND");
    assert_eq!(obs3_err.code(), "SNAPSHOT_NOT_FOUND");
    assert_eq!(obs3_err.detail().map(|d| d.as_str()), Some("unknown"));
}

#[cfg(unix)]
#[tokio::test]
async fn mcp_read_only_and_compact_flags_refuse_mutations_and_type_secret() {
    let dir = tempfile::Builder::new()
        .prefix("cua-p4-ro-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "get_window_state":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "pid":42,"window_id":7,"window_title":"Doc",
                "compact_seen": bool(args.get("compact_tree")),
                "window_bounds":{"x":0,"y":0,"width":500,"height":400},
                "tree_markdown":'- [0] AXWindow "Doc"',
                "elements_complete":True,"snapshot_id":"snap-ro",
                "elements":[{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{"x":0,"y":0,"w":500,"h":400}}]
            })})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "p4-ro-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let manifest = crate::cua::manifest::read_only_capability_manifest(&[
        AdmittedApp::BundleId("com.example.doc".into()),
    ]);
    assert!(!manifest.contains("\"click\""));
    assert!(!manifest.contains("\"run_steps\""));
    assert!(!manifest.contains("\"type_secret\""));
    assert!(!manifest.contains("launch: true"));

    let flags = crate::cua::driver::McpSessionFlags {
        compact: true,
        read_only: true,
    };
    let driver = CuaDriver::start_with_mcp_flags(
        &launch,
        DriverTransport::McpStdio,
        &manifest,
        DriverCallbacks::default(),
        &[],
        flags,
    )
    .await
    .expect("start read-only compact driver");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);

    // Compact flag auto-injects `compact_tree: true` on `get_window_state`.
    let read = driver
        .call_envelope(
            "get_window_state",
            json!({"pid": 42, "window_id": 7, "include_accessibility_tree": true}),
            deadline,
        )
        .await;
    assert_eq!(
        driver_value(&read.envelope)
            .and_then(|v| v.get("compact_seen"))
            .and_then(Value::as_bool),
        Some(true)
    );

    // Mutating tool refused on call_envelope.
    let click = driver
        .call_envelope("click", json!({"element_token": "t0"}), deadline)
        .await;
    assert_eq!(driver_refusal_code(&click.envelope), Some("read_only_mode"));

    // `run_steps` unconditionally refused in read-only mode.
    let batch = driver
        .call_envelope("run_steps", json!({"steps": []}), deadline)
        .await;
    assert_eq!(driver_refusal_code(&batch.envelope), Some("read_only_mode"));

    // Mutating `menu_bar_extras` with `item` refused.
    let mb_mut = driver
        .call_envelope(
            "menu_bar_extras",
            json!({"operation": "list", "item": "Wi-Fi"}),
            deadline,
        )
        .await;
    assert_eq!(driver_refusal_code(&mb_mut.envelope), Some("read_only_mode"));

    // Host-only `type_secret` is ALSO refused in read-only mode (no bypass!).
    let secret = driver
        .call_host_type_secret(json!({"text": "x"}), deadline)
        .await;
    assert_eq!(driver_refusal_code(&secret.envelope), Some("read_only_mode"));

    let _ = driver.shutdown().await;
}

#[cfg(unix)]
#[tokio::test]
async fn display_layout_guard_warns_by_default_and_refuses_when_strict_opted_in() {
    struct StageManagerNarrowProbe;
    impl crate::cua::desktop::display_guard::DisplayLayoutProbe for StageManagerNarrowProbe {
        fn stage_manager_enabled(&self) -> bool {
            true
        }
        fn active_displays(&self) -> Vec<crate::cua::desktop::display_guard::DisplayBoundsInfo> {
            vec![crate::cua::desktop::display_guard::DisplayBoundsInfo {
                display_id: 1,
                x: 0.0,
                y: 0.0,
                width: 1024.0,
                height: 768.0,
                is_main: true,
            }]
        }
    }

    let dir = tempfile::Builder::new()
        .prefix("cua-p4-disp-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "get_window_state":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "pid":42,"window_id":7,"window_title":"App",
                "window_bounds":{"x":0,"y":0,"width":500,"height":400},
                "tree_markdown":'- [0] AXWindow "App"',
                "elements_complete":True,"snapshot_id":"snap-disp",
                "elements":[{"element_index":0,"element_token":"t0","role":"AXWindow","label":"App","frame":{"x":0,"y":0,"w":500,"h":400}}]
            })})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "p4-disp-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);
    engine.set_display_probe(Arc::new(StageManagerNarrowProbe));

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

    // Advisory default: succeeds with warnings + displayLayout metadata.
    let advisory = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("advisory observe succeeds");
    assert_eq!(advisory.value["displayLayout"]["stageManagerEnabled"], true);
    assert_eq!(advisory.value["displayLayout"]["belowMinWidth1280"], true);
    assert!(
        advisory.value["warnings"]
            .as_array()
            .is_some_and(|w| w.len() >= 2)
    );

    // Strict opt-in: refuses fail-closed.
    let strict_err = engine
        .call(
            bound_ctx(),
            AppMethod::GetWindowState,
            json!({"strictDisplayGuard": true}),
        )
        .await
        .unwrap_err();
    assert_eq!(strict_err.code(), "stage_manager_active");
    assert!(strict_err.nothing_sent());
}

#[cfg(unix)]
#[tokio::test]
async fn ephemeral_final_screenshot_never_populates_cached_zoom_and_is_single_use() {
    let dir = tempfile::Builder::new()
        .prefix("cua-p4-eph-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    let extra = format!(
        r#"
        if name == "get_window_state":
            send({{"jsonrpc":"2.0","id":req_id,"result":{{
                "isError": False,
                "content": [
                    {{"type":"text","text":"ok"}},
                    {{"type":"image","data":"{png_b64}","mimeType":"image/png"}}
                ],
                "structuredContent": {{
                    "pid":42,"window_id":7,"window_title":"App",
                    "window_bounds":{{"x":0,"y":0,"width":200,"height":200}},
                    "screenshot_width":1,"screenshot_height":1
                }}
            }}}})
            handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "p4-eph-driver", &script);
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

    let bctx = bound_ctx();
    let reply = engine
        .capture_ephemeral_final_screenshot(&bctx, &json!({}))
        .await
        .expect("ephemeral capture succeeds");
    assert_eq!(reply.value["ephemeral"], true);
    assert!(reply.image.is_some());

    // BoundWindow screenshot caches MUST remain empty (never reusable by `cached_zoom`).
    {
        let inner = engine.inner.lock().await;
        let bound = inner
            .bound
            .values()
            .find(|b| b.window_id == 7)
            .expect("bound window");
        assert!(bound.latest_screenshot.is_none());
        assert!(bound.screenshots.is_empty());
        assert!(bound.last_screenshot_hash.is_none());
    }

    // Single-use consume returns the frame once, then None.
    let first_take = engine.take_ephemeral_screenshot(&bctx.thread, 7).await;
    assert!(first_take.is_some());
    assert!(
        engine
            .take_ephemeral_screenshot(&bctx.thread, 7)
            .await
            .is_none()
    );

    // Unconsumed frame is purged on `on_turn_ended`.
    let _ = engine
        .capture_ephemeral_final_screenshot(&bctx, &json!({}))
        .await
        .expect("second ephemeral capture");
    engine
        .on_turn_ended(bctx.thread.as_str(), 1, TurnEndReason::Stop)
        .await;
    assert!(
        engine
            .take_ephemeral_screenshot(&bctx.thread, 7)
            .await
            .is_none()
    );
}

#[test]
fn cached_menubar_shortcuts_block_destructive_app_chord_synchronously() {
    use crate::cua::desktop::menubar_shortcuts::MenubarShortcutCache;
    let mut bound = BoundWindow::new(
        json!({"id": "t1", "generation": 1}),
        42,
        7,
        "com.example.mail".into(),
    );
    let helper_reply = json!({
        "pid": 42,
        "items": [
            {
                "path": ["Mailbox", "Erase Deleted Items..."],
                "title": "Erase Deleted Items...",
                "modifiers": ["cmd", "shift"],
                "key": "d",
                "enabled": true
            }
        ]
    });
    bound.menubar_shortcuts = MenubarShortcutCache::from_helper_json(&helper_reply);

    let chord = json!({"key": "d", "modifiers": ["cmd", "shift"]});
    let err = prepare_desktop_input(
        "press_key",
        chord.as_object().unwrap(),
        &mut bound,
        &|_, _| None,
        None,
        driver_versions_for_input(crate::cua::pin::DRIVER_VERSION),
    )
    .unwrap_err();
    assert_eq!(err.code, "permission_denied");
    assert_eq!(
        err.detail.as_deref(),
        Some("destructive_menubar_shortcut_requires_flag")
    );

    // Explicit `destructive: true` allows the shortcut when requested.
    let allowed = json!({"key": "d", "modifiers": ["cmd", "shift"], "destructive": true});
    assert!(
        prepare_desktop_input(
            "press_key",
            allowed.as_object().unwrap(),
            &mut bound,
            &|_, _| None,
            None,
            driver_versions_for_input(crate::cua::pin::DRIVER_VERSION),
        )
        .is_ok()
    );

    // Virtual-key normalization: Cmd+Option+Backspace ("Delete Immediately...") matches
    // `press_key(backspace)` through the cached menubar guard (Cmd+Shift+Backspace is already
    // guarded by the static floor).
    let finder_reply = json!({
        "pid": 42,
        "items": [
            {
                "path": ["Finder", "Delete Immediately..."],
                "title": "Delete Immediately...",
                "modifiers": ["cmd", "option"],
                "key": "backspace",
                "enabled": true
            }
        ]
    });
    bound.menubar_shortcuts = MenubarShortcutCache::from_helper_json(&finder_reply);
    let delete_immediately = json!({"key": "backspace", "modifiers": ["cmd", "option"]});
    let err2 = prepare_desktop_input(
        "press_key",
        delete_immediately.as_object().unwrap(),
        &mut bound,
        &|_, _| None,
        None,
        driver_versions_for_input(crate::cua::pin::DRIVER_VERSION),
    )
    .unwrap_err();
    assert_eq!(err2.code, "permission_denied");
    assert_eq!(
        err2.detail.as_deref(),
        Some("destructive_menubar_shortcut_requires_flag")
    );
}

#[test]
fn snapshot_delta_store_keys_unidentified_rows_stably_across_token_rotation_and_persists() {
    use crate::cua::desktop::observe_read::DesktopRow;
    use crate::cua::desktop::snapshot_delta::{
        SnapshotDeltaStore, SnapshotRowDigest, SnapshotScopeKey,
    };

    let row = |tok: &str, text: &str| DesktopRow {
        role: "AXTextField".into(),
        name: "Notes".into(),
        text: Some(text.into()),
        driver_token: tok.into(),
        index: Some(1),
        parent: Some(0),
        ..DesktopRow::default()
    };

    let d1 = SnapshotRowDigest::build_list(&[row("s1:1", "hello")], |_| None, |_, _| false);
    // Token rotated from "s1:1" -> "s2:1" with NO identifier and identical value -> unchanged!
    let d2 = SnapshotRowDigest::build_list(&[row("s2:1", "hello")], |_| None, |_, _| false);
    // Token rotated from "s2:1" -> "s3:1" with updated text -> updated (not added+removed)!
    let d3 = SnapshotRowDigest::build_list(&[row("s3:1", "world")], |_| None, |_, _| false);

    let dir = tempfile::tempdir().unwrap();
    let cache_path = dir.path().join("cli-baselines.json");
    let scope = |sid: &str| SnapshotScopeKey {
        thread_id: "cli".into(),
        pid: 42,
        window_id: 7,
        snapshot_id: sid.into(),
    };
    let mut store = SnapshotDeltaStore::default();
    assert!(store.record_full_baseline(scope("snap-1"), d1, 1000));
    store.save_to_file(&cache_path).expect("save cache");

    let mut reloaded = SnapshotDeltaStore::load_from_file(&cache_path);
    let same = reloaded
        .diff_since(&scope("snap-1"), "snap-2", &d2, false, 1500)
        .expect("diff snap-2");
    assert_eq!(same.unchanged, Some(true));
    assert!(same.added.is_empty());
    assert!(same.updated.is_empty());
    assert_eq!(same.removed.as_deref(), Some(&[][..]));

    let changed = reloaded
        .diff_since(&scope("snap-1"), "snap-3", &d3, false, 1600)
        .expect("diff snap-3");
    assert_eq!(changed.unchanged, Some(false));
    assert!(changed.added.is_empty());
    assert_eq!(changed.updated.len(), 1);
    assert_eq!(changed.removed.as_deref(), Some(&[][..]));
}
