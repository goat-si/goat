// Live field retro 20261211.1 (slice M1) through the engine with a fake driver: an input whose
// intended effect hides its own target (a Close button that closes its window, a typed value a
// token field turns into a token) is confirmed only on the host's own proof; save_panel_restricted
// keeps its sub-reason; a selected row's line says [selected].

#[cfg(unix)]
struct RetroRig {
    dir: tempfile::TempDir,
    engine: CuaAppEngine,
    refs: std::collections::HashMap<u64, Value>,
    observed: AppReply,
}

#[cfg(unix)]
async fn retro_rig() -> RetroRig {
    let dir = tempfile::Builder::new()
        .prefix("cua-live-retro-m1-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let flags = dir.path().to_path_buf();
    let extra = format!(
        r#"
        flags = {flags:?}
        def flag(n):
            return os.path.exists(os.path.join(flags, n))
        def set_flag(n):
            open(os.path.join(flags, n), "w").close()
        if name == "list_windows":
            ids = [8] if flag("closed") else [7, 8]
            all_windows = [
                {{"window_id": 7, "pid": 42, "title": "Info", "bounds": {{"x": 0, "y": 0, "width": 400, "height": 300}}, "is_on_screen": True, "layer": 0}},
                {{"window_id": 8, "pid": 42, "title": "Docs", "bounds": {{"x": 420, "y": 0, "width": 400, "height": 300}}, "is_on_screen": True, "layer": 0}}
            ]
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{
                "enumeration_complete": True,
                "authoritative_window_ids": ids,
                "windows": [w for w in all_windows if w["window_id"] in ids]
            }})}})
            handled = True
        elif name == "get_window_state":
            lines = ['- [0] AXWindow "Info"', '  - [1] AXButton "close button"', '  - [2] AXTextField "Tags"', '  - [3] AXRow "a.txt"', '  - [4] AXButton "Done"']
            elements = [
                {{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Info","frame":{{"x":0,"y":0,"w":400,"h":300}}}},
                {{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXButton","label":"close button","actions":["AXPress"],"frame":{{"x":5,"y":5,"w":12,"h":12}}}},
                {{"element_index":2,"element_token":"t2","parent_index":0,"role":"AXTextField","label":"Tags","actions":["AXConfirm"],"frame":{{"x":10,"y":40,"w":200,"h":24}}}},
                {{"element_index":3,"element_token":"t3","parent_index":0,"role":"AXRow","label":"a.txt","selected":True,"frame":{{"x":10,"y":80,"w":300,"h":20}}}},
                {{"element_index":4,"element_token":"t4","parent_index":0,"role":"AXButton","label":"Done","actions":["AXPress"],"frame":{{"x":300,"y":260,"w":60,"h":24}}}}
            ]
            if flag("token"):
                lines.append('  - [5] AXButton "Work"')
                lines.insert(3, '    - [5] AXButton "Work"')
                lines.pop()
                elements.append({{"element_index":5,"element_token":"t5","parent_index":2,"role":"AXButton","label":"Work","frame":{{"x":10,"y":40,"w":40,"h":20}}}})
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{
                "pid":42,"window_id":7,"window_title":"Info",
                "window_bounds":{{"x":0,"y":0,"width":400,"height":300}},
                "tree_markdown":"\n".join(lines),
                "elements_complete":True,"snapshot_id":"snap-retro",
                "elements":elements
            }})}})
            handled = True
        elif name == "click":
            tok = args.get("element_token")
            if not flag("keep"):
                set_flag("closed")
            if tok == "t1":
                send({{"jsonrpc":"2.0","id":req_id,"result":err_result({{"effect":"unverifiable","code":"ax_action_failed"}},"AXError cannotComplete")}})
            else:
                send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"effect":"partial"}})}})
            handled = True
        elif name in ("type_text", "type_text_chars"):
            typed = args.get("text", "")
            if typed == ".err":
                send({{"jsonrpc":"2.0","id":req_id,"result":err_result({{"effect":"refused","refusal":{{"code":"save_panel_restricted","reason":"executable_extension","message":"Driver words."}}}},"refused")}})
            elif typed.startswith("."):
                send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"status":"refused","effect":"refused","refusal":{{"code":"save_panel_restricted","reason":"dotfile_or_traversal","message":"Driver words."}}}})}})
            else:
                if typed.rstrip("\n") == "Work":
                    # The token field turned the tag into a token; the driver saw the edit end.
                    set_flag("token")
                    send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"effect":"partial","committed":"committed"}})}})
                elif typed == "Work\r":
                    # A commit verdict next to the driver's word that no key went out.
                    send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"effect":"partial","keys_sent":False,"committed":"committed"}})}})
                elif typed == "Suggested":
                    # A suggestion row with the value appears, but the edit is unproven.
                    set_flag("token")
                    send({{"jsonrpc":"2.0","id":req_id,"result":err_result({{"effect":"unverifiable","committed":"unproven"}},"unverified")}})
                else:
                    send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"effect":"partial"}})}})
            handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "retro-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);
    let mut bind_c = startup_ctx();
    bind_c.cell_id = "cell-retro".into();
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
    let observed = engine
        .call(retro_cell(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    let refs = observed.value["elements"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| Some((e["index"].as_u64()?, e["ref"].clone())))
        .collect();
    RetroRig {
        dir,
        engine,
        refs,
        observed,
    }
}

#[cfg(unix)]
fn retro_cell() -> AppCallCtx {
    let mut ctx = bound_ctx();
    ctx.cell_id = "cell-retro".into();
    ctx.deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    ctx
}

#[cfg(unix)]
fn has_evidence(reply: &AppReply, line: &str) -> bool {
    reply.value["evidence"]
        .as_array()
        .is_some_and(|e| e.iter().any(|v| v.as_str() == Some(line)))
}

#[cfg(unix)]
#[tokio::test]
async fn a_close_button_that_closes_its_window_is_confirmed_on_the_hosts_listing() {
    let rig = retro_rig().await;
    // The driver's AXPress lost its element with the window (cannotComplete, effect unverifiable).
    let closed = rig
        .engine
        .call(
            retro_cell(),
            AppMethod::Click,
            json!({"elementRef": rig.refs[&1]}),
        )
        .await
        .expect("a proven close is no unknown_outcome");
    assert_eq!(closed.value["category"], "confirmed", "{:?}", closed.value);
    assert_eq!(closed.effect, Effect::Started);
    assert!(has_evidence(&closed, "observed:window_closed"), "{:?}", closed.value);
    assert!(has_evidence(&closed, "observed:expected_dismissal"), "{:?}", closed.value);
}

#[cfg(unix)]
#[tokio::test]
async fn a_done_button_answered_partial_is_confirmed_when_its_window_closed() {
    let rig = retro_rig().await;
    let done = rig
        .engine
        .call(
            retro_cell(),
            AppMethod::Click,
            json!({"elementRef": rig.refs[&4]}),
        )
        .await
        .expect("done click");
    assert_eq!(done.value["category"], "confirmed", "{:?}", done.value);
    assert!(has_evidence(&done, "observed:expected_dismissal"), "{:?}", done.value);
}

#[cfg(unix)]
#[tokio::test]
async fn a_close_whose_window_stays_keeps_the_ambiguous_answer() {
    let rig = retro_rig().await;
    std::fs::write(rig.dir.path().join("keep"), "").unwrap();
    let err = rig
        .engine
        .call(
            retro_cell(),
            AppMethod::Click,
            json!({"elementRef": rig.refs[&1]}),
        )
        .await
        .expect_err("an unproven close stays unknown");
    assert_eq!(err.code(), "unknown_outcome");
    assert!(!err.nothing_sent());
    let done = rig
        .engine
        .call(
            retro_cell(),
            AppMethod::Click,
            json!({"elementRef": rig.refs[&4]}),
        )
        .await
        .expect("done click");
    assert_eq!(done.value["category"], "partial", "{:?}", done.value);
    // An ambiguous click on a control that is not meant to close anything stays ambiguous too.
    let row = rig
        .engine
        .call(
            retro_cell(),
            AppMethod::Click,
            json!({"elementRef": rig.refs[&3]}),
        )
        .await
        .expect("row click");
    assert_eq!(row.value["category"], "partial", "{:?}", row.value);
}

#[cfg(unix)]
#[tokio::test]
async fn a_typed_tag_is_confirmed_on_the_drivers_commit_verdict() {
    let rig = retro_rig().await;
    let tag = rig
        .engine
        .call(
            retro_cell(),
            AppMethod::TypeText,
            json!({"text": "Work\n", "elementRef": rig.refs[&2]}),
        )
        .await
        .expect("tag entry");
    assert_eq!(tag.value["category"], "confirmed", "{:?}", tag.value);
    assert!(has_evidence(&tag, "driver:committed=committed"), "{:?}", tag.value);
    assert!(
        has_evidence(&tag, "observed:expected_reconfiguration"),
        "{:?}",
        tag.value
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_typed_value_without_a_commit_verdict_stays_ambiguous() {
    let rig = retro_rig().await;
    let typed = rig
        .engine
        .call(
            retro_cell(),
            AppMethod::TypeText,
            json!({"text": "Missing", "elementRef": rig.refs[&2]}),
        )
        .await
        .expect("typed");
    assert_eq!(typed.value["category"], "partial", "{:?}", typed.value);
    assert!(!has_evidence(&typed, "observed:expected_reconfiguration"));

    // A row with the value shows up (a suggestion), but the driver calls the edit unproven.
    let suggested = rig
        .engine
        .call(
            retro_cell(),
            AppMethod::TypeText,
            json!({"text": "Suggested", "elementRef": rig.refs[&2]}),
        )
        .await
        .expect_err("an unproven edit stays unknown");
    assert_eq!(suggested.code(), "unknown_outcome");

    // A commit verdict proves nothing when the driver says no key went out.
    let unsent = rig
        .engine
        .call(
            retro_cell(),
            AppMethod::TypeText,
            json!({"text": "Work\r", "elementRef": rig.refs[&2]}),
        )
        .await
        .expect("typed without keys");
    assert_ne!(unsent.value["category"], "confirmed", "{:?}", unsent.value);
    assert!(!has_evidence(&unsent, "observed:expected_reconfiguration"));
}

#[cfg(unix)]
#[tokio::test]
async fn save_panel_refusals_carry_their_sub_reason_as_detail() {
    let rig = retro_rig().await;
    let refused = rig
        .engine
        .call(
            retro_cell(),
            AppMethod::TypeText,
            json!({"text": ".hidden", "elementRef": rig.refs[&2]}),
        )
        .await
        .expect("tier 2 refusal passes through");
    assert_eq!(refused.value["category"], "refused", "{:?}", refused.value);
    assert_eq!(refused.effect, Effect::NotSent);
    let refusal = &refused.value["refusal"];
    assert_eq!(refusal["refusalCode"], "save_panel_restricted", "{refusal}");
    assert_eq!(refusal["detail"], "dotfile_or_traversal", "{refusal}");
    assert!(refusal["reason"].as_str().unwrap().contains("starts with a dot"), "{refusal}");
    assert_eq!(refusal["playbook"], "xpc-sheets-dialogs", "{refusal}");

    let refused = rig
        .engine
        .call(
            retro_cell(),
            AppMethod::TypeText,
            json!({"text": ".err", "elementRef": rig.refs[&2]}),
        )
        .await
        .expect("tier 2 refusal passes through");
    assert_eq!(refused.value["refusal"]["detail"], "executable_extension", "{:?}", refused.value);
}

#[cfg(unix)]
#[tokio::test]
async fn a_selected_row_says_so_in_the_read() {
    let rig = retro_rig().await;
    let text = rig.observed.value["indexedText"].as_str().unwrap_or_default();
    assert!(text.contains("[3] AXRow \"a.txt\" [selected]"), "{text}");
    assert!(!text.contains("\"Tags\" [selected]"), "{text}");
}
