// End-to-end engine & driver tests for PRD Part 4 (Desktop CUA Reliability & Safety).

#[cfg(unix)]
#[tokio::test]
async fn silent_ax_value_drop_downgrades_to_not_sent_refusal_while_applied_write_confirms() {
    // Field 1 is AX and answers "confirmed". Field 2 is in a Windows file dialog, which leaves an
    // empty value out, and answers with an error that does not say whether it wrote.
    let rig = DriverRig::bound_with(|dir| {
        format!(
            r#"
        state_file = {state_file:?}
        held = lambda t, d: open(state_file + t).read() if os.path.exists(state_file + t) else d
        if name == "get_window_state":
            name_field = {{"element_index":2,"element_token":"t2","parent_index":0,"role":"Edit","label":"File name:","automation_id":"1148","actions":["set_value"],"frame":{{"x":10,"y":50,"w":200,"h":30}}}}
            if held("t2", ""): name_field["value"] = held("t2", "")
            reply_win(req_id, title="Editor", bounds={{"x":0,"y":0,"width":500,"height":400}}, snap="snap-ax", complete=held("asked", "t1") == "t1",
                md='- [0] AXWindow "Editor"\n  - [1] AXTextField "Title"\n  - [2] Edit "File name:"',
                extra_sc={{"observation_incomplete_reasons":[{{"kind":"policy_omission","detail":"offscreen"}}]}},
                elems=[
                    {{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Editor","frame":{{"x":0,"y":0,"w":500,"h":400}}}},
                    {{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXTextField","label":"Title","identifier":"doc-title","value":held("t1", "initial_val"),"editable":True,"settable":True,"frame":{{"x":10,"y":10,"w":200,"h":30}}}},
                    name_field
                ]); handled = True
        elif name == "set_value":
            open(state_file + "asked", "w").write(args["element_token"])
            if args["value"] == "applied_value": open(state_file + args["element_token"], "w").write("applied_value")
            reply_ok(req_id, {{"effect":"confirmed"}}) if args["element_token"] == "t1" else reply_err(req_id, {{}}); handled = True
"#,
            state_file = dir.join("field_val.").display().to_string(),
        )
    })
    .await;

    for (field, effect) in [(1, Effect::NotSent), (2, Effect::Unknown)] {
        let obs = rig
            .engine
            .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
            .await
            .expect("observe");
        let set = |value: &str| {
            let args = json!({"elementRef": elem_ref(&obs, field), "value": value});
            rig.engine.call(bound_ctx(), AppMethod::SetValue, args)
        };
        let dropped = set("silent_drop_secret_value").await.expect("silent drop");
        let refusal = &dropped.value["refusal"];
        assert_eq!(
            (dropped.effect, &refusal["code"], &refusal["nothingSent"]),
            (
                effect,
                &json!("ax_value_not_applied"),
                &json!(effect == Effect::NotSent)
            )
        );
        let serialized = dropped.value.to_string();
        assert!(
            !serialized.contains("silent_drop_secret_value") && !serialized.contains("initial_val")
        );

        let applied = set("applied_value").await.expect("applied");
        assert_eq!(
            (applied.effect, &applied.value["category"]),
            (Effect::Started, &json!("confirmed"))
        );
        let evidence = applied.value["evidence"].as_array().unwrap();
        assert!(evidence.iter().any(|v| v == "observed:ax_value_verified"));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn stale_element_recovery_retries_once_after_fresh_read_and_succeeds() {
    let rig = DriverRig::bound_with(|dir| {
        format!(
            r#"
        cf = {count_file:?}
        if name == "get_window_state":
            n = (int(open(cf).read()) if os.path.exists(cf) else 0) + 1
            open(cf, "w").write(str(n))
            reply_win(req_id, bounds={{"x":0,"y":0,"width":500,"height":400}}, snap=f"snap-{{n}}",
                md='- [0] AXWindow "Doc"\n  - [1] AXButton "Save"',
                elems=[
                    {{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{{"x":0,"y":0,"w":500,"h":400}}}},
                    {{"element_index":1,"element_token":"t1_v1" if n == 1 else "t1_v2","parent_index":0,"role":"AXButton","label":"Save","automation_id":"save-btn","actions":["AXPress"],"frame":{{"x":20,"y":20,"w":80,"h":30}}}}
                ]); handled = True
        elif name == "click":
            if args.get("element_token") == "t1_v1":
                reply_err(req_id, {{"effect":"refused","code":"stale_element_token"}}, "stale token")
            else:
                reply_ok(req_id, {{"effect":"confirmed"}})
            handled = True
"#,
            count_file = dir.join("obs_count.txt").display().to_string(),
        )
    })
    .await;

    let obs = rig
        .engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    let clicked = rig
        .engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": elem_ref(&obs, 1)}),
        )
        .await
        .expect("auto-recover");
    assert_eq!(
        (clicked.effect, &clicked.value["category"]),
        (Effect::Started, &json!("confirmed"))
    );
    assert!(
        clicked.value["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "observed:element_recovered:id")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn snapshot_since_delta_scrubs_secure_fields_and_purges_on_emergency_stop() {
    let rig = DriverRig::bound_with(|dir| {
        format!(
            r#"
        cf = {count_file:?}
        if name == "get_window_state":
            n = (int(open(cf).read()) if os.path.exists(cf) else 0) + 1
            open(cf, "w").write(str(n))
            u, p = ("alice", "s3cr3t") if n == 1 else ("bob", "new_s3cr3t")
            els = [
                {{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Auth","frame":{{"x":0,"y":0,"w":500,"h":400}}}},
                {{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXTextField","label":"User","identifier":"user","value":u,"frame":{{"x":10,"y":10,"w":200,"h":30}}}},
                {{"element_index":2,"element_token":"t2","parent_index":0,"role":"Edit","is_password":True,"label":"Pass","automation_id":"pass","value":p,"frame":{{"x":10,"y":50,"w":200,"h":30}}}}
            ]
            md = f'- [0] AXWindow "Auth"\n  - [1] AXTextField "User" value="{{u}}"\n  - [2] Edit "Pass" value="{{p}}"'
            if n > 1:
                els.append({{"element_index":3,"element_token":"t3","parent_index":0,"role":"AXButton","label":"Continue","identifier":"cont","frame":{{"x":10,"y":90,"w":100,"h":30}}}})
                md += '\n  - [3] AXButton "Continue"'
            reply_win(req_id, title="Auth", bounds={{"x":0,"y":0,"width":500,"height":400}}, snap=f"snap-{{n}}", md=md, elems=els); handled = True
"#,
            count_file = dir.join("snap_n.txt").display().to_string(),
        )
    })
    .await;

    rig.engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("obs1");
    let obs2 = rig
        .engine
        .call(
            bound_ctx(),
            AppMethod::GetWindowState,
            json!({"since": "snap-1"}),
        )
        .await
        .expect("obs2");
    let delta = &obs2.value["snapshotDelta"];
    assert_eq!(
        (&delta["sinceSnapshotId"], &delta["unchanged"]),
        (&json!("snap-1"), &json!(false))
    );
    assert!(
        !delta["added"].as_array().unwrap().is_empty()
            && !delta["updated"].as_array().unwrap().is_empty()
    );
    let delta_str = delta.to_string();
    assert!(!delta_str.contains("s3cr3t") && !delta_str.contains("new_s3cr3t"));

    let _ = rig.engine.emergency_stop_all("test_purge").await;
    assert!(rig.engine.resume_from_emergency_stop());
    let err = rig
        .engine
        .call(
            bound_ctx(),
            AppMethod::GetWindowState,
            json!({"since": "snap-1"}),
        )
        .await
        .expect_err("purged");
    assert_eq!(
        (err.code(), err.detail().map(|d| d.as_str())),
        ("SNAPSHOT_NOT_FOUND", Some("unknown"))
    );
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
            reply_win(req_id, bounds={"x":0,"y":0,"width":500,"height":400}, snap="snap-ro", extra_sc={"compact_seen": bool(args.get("compact_tree"))}); handled = True
"#;
    let launch = make_driver_launch(dir.path(), &log, extra);
    let manifest = crate::cua::manifest::read_only_capability_manifest(&[AdmittedApp::BundleId(
        "com.example.doc".into(),
    )]);
    for forbidden in [
        "\"click\"",
        "\"run_steps\"",
        "\"type_secret\"",
        "launch: true",
    ] {
        assert!(!manifest.contains(forbidden), "{forbidden}");
    }

    let driver = CuaDriver::start_with_mcp_flags(
        &launch,
        DriverTransport::McpStdio,
        &manifest,
        DriverCallbacks::default(),
        &[],
        crate::cua::driver::McpSessionFlags {
            compact: true,
            read_only: true,
        },
    )
    .await
    .expect("start read-only compact driver");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);

    let read = driver
        .call_envelope(
            "get_window_state",
            json!({"pid": 42, "window_id": 7, "include_accessibility_tree": true}),
            deadline,
        )
        .await;
    assert_eq!(
        driver_value(&read.envelope).and_then(|v| v["compact_seen"].as_bool()),
        Some(true)
    );

    for (tool, args) in [
        ("click", json!({"element_token": "t0"})),
        ("run_steps", json!({"steps": []})),
        (
            "menu_bar_extras",
            json!({"operation": "list", "item": "Wi-Fi"}),
        ),
    ] {
        assert_eq!(
            driver_refusal_code(&driver.call_envelope(tool, args, deadline).await.envelope),
            Some("read_only_mode"),
            "{tool}"
        );
    }
    assert_eq!(
        driver_refusal_code(
            &driver
                .call_host_type_secret(json!({"text": "x"}), deadline)
                .await
                .envelope
        ),
        Some("read_only_mode")
    );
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

    let extra = r#"
        if name == "get_window_state":
            reply_win(req_id, title="App", bounds={"x":0,"y":0,"width":500,"height":400}, snap="snap-disp"); handled = True
"#;
    let rig = DriverRig::plain(extra, desk_with(Some(AppAnswer::AlwaysAllow)));
    rig.engine
        .set_display_probe(Arc::new(StageManagerNarrowProbe));
    bind_textedit(&rig.engine, &rig.log).await;

    let advisory = rig
        .engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("advisory");
    assert_eq!(
        (
            &advisory.value["displayLayout"]["stageManagerEnabled"],
            &advisory.value["displayLayout"]["belowMinWidth1280"]
        ),
        (&json!(true), &json!(true))
    );
    assert!(
        advisory.value["warnings"]
            .as_array()
            .is_some_and(|w| w.len() >= 2)
    );

    let strict_err = rig
        .engine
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
    let extra = r#"
        if name == "get_window_state":
            reply_win(req_id, title="App", bounds={"x":0,"y":0,"width":200,"height":200}, shot=True); handled = True
"#;
    let rig = DriverRig::bound(extra).await;
    let bctx = bound_ctx();

    let reply = rig
        .engine
        .capture_ephemeral_final_screenshot(&bctx, &json!({}))
        .await
        .expect("ephemeral");
    assert_eq!(reply.value["ephemeral"], true);
    assert!(reply.image.is_some());
    {
        let inner = rig.engine.inner.lock().await;
        let bound = inner.bound.values().find(|b| b.window_id == 7).unwrap();
        assert!(
            bound.latest_screenshot.is_none()
                && bound.screenshots.is_empty()
                && bound.last_screenshot_hash.is_none()
        );
    }
    assert!(
        rig.engine
            .take_ephemeral_screenshot(&bctx.thread, 7)
            .await
            .is_some()
    );
    assert!(
        rig.engine
            .take_ephemeral_screenshot(&bctx.thread, 7)
            .await
            .is_none()
    );

    rig.engine
        .capture_ephemeral_final_screenshot(&bctx, &json!({}))
        .await
        .expect("second ephemeral");
    rig.engine
        .on_turn_ended(bctx.thread.as_str(), 1, TurnEndReason::Stop)
        .await;
    assert!(
        rig.engine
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
    let versions = driver_versions_for_input(crate::cua::pin::DRIVER_VERSION);
    let run = |bound: &mut BoundWindow, args: Value| {
        prepare_desktop_input(
            "press_key",
            args.as_object().unwrap(),
            bound,
            &|_, _| None,
            None,
            versions,
        )
    };

    bound.menubar_shortcuts = MenubarShortcutCache::from_helper_json(&json!({
        "pid": 42, "items": [{"path": ["Mailbox", "Erase Deleted Items..."], "title": "Erase Deleted Items...", "modifiers": ["cmd", "shift"], "key": "d", "enabled": true}]
    }));
    let err = run(
        &mut bound,
        json!({"key": "d", "modifiers": ["cmd", "shift"]}),
    )
    .unwrap_err();
    assert_eq!(
        (err.code, err.detail.as_deref()),
        (
            "permission_denied",
            Some("destructive_menubar_shortcut_requires_flag")
        )
    );
    assert!(
        run(
            &mut bound,
            json!({"key": "d", "modifiers": ["cmd", "shift"], "destructive": true})
        )
        .is_ok()
    );

    bound.menubar_shortcuts = MenubarShortcutCache::from_helper_json(&json!({
        "pid": 42, "items": [{"path": ["Finder", "Delete Immediately..."], "title": "Delete Immediately...", "modifiers": ["cmd", "option"], "key": "backspace", "enabled": true}]
    }));
    let err2 = run(
        &mut bound,
        json!({"key": "backspace", "modifiers": ["cmd", "option"]}),
    )
    .unwrap_err();
    assert_eq!(
        (err2.code, err2.detail.as_deref()),
        (
            "permission_denied",
            Some("destructive_menubar_shortcut_requires_flag")
        )
    );
}

#[test]
fn snapshot_delta_store_keys_unidentified_rows_stably_across_token_rotation_and_persists() {
    use crate::cua::desktop::observe_read::DesktopRow;
    use crate::cua::desktop::snapshot_delta::{
        SnapshotDeltaStore, SnapshotRowDigest, SnapshotScopeKey,
    };

    let digest = |tok: &str, text: &str| {
        SnapshotRowDigest::build_list(
            &[DesktopRow {
                role: "AXTextField".into(),
                name: "Notes".into(),
                text: Some(text.into()),
                driver_token: tok.into(),
                index: Some(1),
                parent: Some(0),
                ..DesktopRow::default()
            }],
            |_| None,
            |_, _| false,
        )
    };
    let dir = tempfile::tempdir().unwrap();
    let cache_path = dir.path().join("cli-baselines.json");
    let scope = |sid: &str| SnapshotScopeKey {
        thread_id: "cli".into(),
        pid: 42,
        window_id: 7,
        snapshot_id: sid.into(),
    };

    let mut store = SnapshotDeltaStore::default();
    assert!(store.record_full_baseline(scope("snap-1"), digest("s1:1", "hello"), 1000));
    store.save_to_file(&cache_path).expect("save");

    let mut reloaded = SnapshotDeltaStore::load_from_file(&cache_path);
    let same = reloaded
        .diff_since(
            &scope("snap-1"),
            "snap-2",
            &digest("s2:1", "hello"),
            false,
            1500,
        )
        .expect("snap-2");
    assert_eq!(
        (
            same.unchanged,
            same.added.is_empty(),
            same.updated.is_empty(),
            same.removed.as_deref()
        ),
        (Some(true), true, true, Some(&[][..]))
    );

    let changed = reloaded
        .diff_since(
            &scope("snap-1"),
            "snap-3",
            &digest("s3:1", "world"),
            false,
            1600,
        )
        .expect("snap-3");
    assert_eq!(
        (
            changed.unchanged,
            changed.added.is_empty(),
            changed.updated.len(),
            changed.removed.as_deref()
        ),
        (Some(false), true, 1, Some(&[][..]))
    );
}
