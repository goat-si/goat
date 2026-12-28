// Regression tests for macOS CUA issues #4435, #4436, and #4443.

#[cfg(unix)]
#[tokio::test]
async fn issue_4435_end_foreground_preserves_full_access_reentry_while_gating_non_full_access_and_explicit_deny()
{
    let dir = tempfile::Builder::new()
        .prefix("cua-issue-4435-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "bring_to_front":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"confirmed","activated":True})})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "issue-4435-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    desk.full_access
        .store(true, std::sync::atomic::Ordering::SeqCst);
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

    // 1. Cell 1 in full-access person-started turn: bringToFront -> endForeground.
    let mut cell1 = bound_ctx();
    cell1.cell_id = "cell-1".into();
    engine
        .call(cell1.clone(), AppMethod::BringToFront, json!({"settle": false}))
        .await
        .expect("first bringToFront in full-access turn succeeds");
    let ended = engine
        .call(cell1, AppMethod::EndForeground, json!({}))
        .await
        .expect("endForeground succeeds");
    assert_eq!(ended.value["ended"], true);

    // 2. Cell 2 of the SAME full-access turn: bringToFront MUST succeed again!
    let mut cell2 = bound_ctx();
    cell2.cell_id = "cell-2".into();
    cell2.call_id = 2;
    engine
        .call(cell2.clone(), AppMethod::BringToFront, json!({"settle": false}))
        .await
        .expect("second bringToFront in same full-access turn must succeed after endForeground");

    // 3. Explicit foreground decline in the same full-access turn MUST still refuse.
    desk.foreground_denied
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let denied_err = engine
        .call(cell2.clone(), AppMethod::BringToFront, json!({"settle": false}))
        .await
        .expect_err("explicit foreground decline must refuse even in full-access");
    assert_eq!(denied_err.code(), "foreground_not_approved");
    desk.foreground_denied
        .store(false, std::sync::atomic::Ordering::SeqCst);

    // 4. Non-full-access turn with explicit foreground approval: endForeground MUST revoke
    //    foreground authority for the rest of that run.
    desk.full_access
        .store(false, std::sync::atomic::Ordering::SeqCst);
    desk.foreground_allowed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let mut non_fa = bound_ctx();
    non_fa.run_id = RunId::new("run-non-fa");
    non_fa.cell_id = "cell-non-fa-1".into();
    engine
        .call(non_fa.clone(), AppMethod::BringToFront, json!({"settle": false}))
        .await
        .expect("explicitly approved bringToFront succeeds in non-full-access run");
    engine
        .call(non_fa.clone(), AppMethod::EndForeground, json!({}))
        .await
        .expect("endForeground succeeds in non-full-access run");
    non_fa.cell_id = "cell-non-fa-2".into();
    non_fa.call_id = 3;
    let non_fa_err = engine
        .call(non_fa, AppMethod::BringToFront, json!({"settle": false}))
        .await
        .expect_err("endForeground must still revoke explicit foreground grant in non-full-access");
    assert_eq!(non_fa_err.code(), "foreground_not_approved");

    // 5. A desk that does not answer `full_access_foreground_run` gives an unattended run no
    //    foreground: the trait's default asks for a person's run.
    desk.full_access
        .store(true, std::sync::atomic::Ordering::SeqCst);
    desk.foreground_allowed
        .store(false, std::sync::atomic::Ordering::SeqCst);
    desk.not_person
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut unattended = bound_ctx();
    unattended.run_id = RunId::new("run-unattended");
    let unattended_err = engine
        .call(unattended, AppMethod::BringToFront, json!({"settle": false}))
        .await
        .expect_err("non-person-started run must not get implicit foreground");
    assert_eq!(unattended_err.code(), "foreground_not_approved");
}

#[cfg(unix)]
#[tokio::test]
async fn issue_4436_background_type_not_editable_keys_sent_false_with_unchanged_readback_returns_tier2_refusal()
{
    let dir = tempfile::Builder::new()
        .prefix("cua-issue-4436-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "get_window_state":
            count = sum(1 for line in open(LOG_PATH) if '"get_window_state"' in line)
            text_val = "mutated" if count >= 4 else ""
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "pid":42,"window_id":7,"window_title":"Grok Bot",
                "window_bounds":{"x":0,"y":0,"width":800,"height":600},
                "tree_markdown":f"- [0] AXWindow \"Grok Bot\"\n  - [1] AXWebArea\n    - [2] AXTextArea = \"{text_val}\" (Prompt)",
                "elements_complete":True,"snapshot_id":f"snap-{count}",
                "elements":[
                    {"element_index":0,"element_token":"t0","role":"AXWindow","label":"Grok Bot","frame":{"x":0,"y":0,"w":800,"h":600}},
                    {"element_index":1,"element_token":"t1","parent_index":0,"role":"AXWebArea","frame":{"x":0,"y":40,"w":800,"h":560}},
                    {"element_index":2,"element_token":"t2","parent_index":1,"role":"AXTextArea","label":"Prompt","value":text_val,"actions":["AXPress"],"frame":{"x":20,"y":500,"w":700,"h":60}}
                ]
            })})
            handled = True
        elif name == "type_text":
            if args.get("text") == "window-not-key":
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                    "code":"window_not_key",
                    "effect":"partial",
                    "keys_sent":False,
                    "message":"window did not become key; no keys sent"
                })})
            else:
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                    "code":"not_editable",
                    "effect":"partial",
                    "keys_sent":False,
                    "message":"the focus action was not confirmed; no value or keys were sent."
                })})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "issue-4436-driver", &script);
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

    // 1. Full observe populates baseline rows + elements_by_token.
    let obs = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    let text_area_ref = obs.value["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["index"] == 2)
        .unwrap()["ref"]
        .clone();

    // 2. Background type_text returns partial + not_editable + keys_sent: false, and readback
    //    proves the tree is unchanged -> MUST return clean Tier 2 Pass-Through refusal (NotSent)
    //    suggesting app.setValue(ref, text), NOT partial/unknown_outcome!
    let reply = engine
        .call(
            bound_ctx(),
            AppMethod::TypeText,
            json!({"text": "hello draft", "elementRef": text_area_ref}),
        )
        .await
        .expect("clean Tier 2 pass-through refusal");
    assert_eq!(reply.effect, Effect::NotSent, "{reply:?}");
    assert_eq!(reply.value["category"], "refused", "{}", reply.value);
    assert_eq!(reply.value["refusal"]["recoverable"], true);
    assert_eq!(reply.value["refusal"]["effectStarted"], false);
    assert_eq!(reply.value["refusal"]["nothingSent"], true);
    assert_eq!(reply.value["refusal"]["code"], "not_editable");
    assert_eq!(reply.value["refusal"]["refusalCode"], "not_editable");
    assert_eq!(
        reply.value["refusal"]["nextCall"],
        "await app.setValue(ref, text)"
    );
    assert_eq!(reply.value["refusal"]["playbook"], "electron-webview");
    assert!(
        reply.value["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e.as_str() == Some("observed:readback_unchanged")),
        "{}",
        reply.value
    );

    // 3. Same for window_not_key + keys_sent: false with unchanged readback.
    let reply_wnk = engine
        .call(
            bound_ctx(),
            AppMethod::TypeText,
            json!({"text": "window-not-key", "elementRef": text_area_ref}),
        )
        .await
        .expect("clean Tier 2 refusal for window_not_key");
    assert_eq!(reply_wnk.effect, Effect::NotSent);
    assert_eq!(reply_wnk.value["category"], "refused");
    assert_eq!(reply_wnk.value["refusal"]["code"], "window_not_key");
    assert_eq!(reply_wnk.value["refusal"]["nothingSent"], true);
    assert_eq!(
        reply_wnk.value["refusal"]["nextCall"],
        "await app.setValue(ref, text)"
    );

    // 4. Fail-closed: if readback shows the tree actually changed (4th get_window_state returns
    //    value="mutated"), MUST remain category: "partial" with Effect::Started!
    let reply_changed = engine
        .call(
            bound_ctx(),
            AppMethod::TypeText,
            json!({"text": "changed draft", "elementRef": text_area_ref}),
        )
        .await
        .expect("partial reply when tree mutated");
    assert_eq!(reply_changed.effect, Effect::Started);
    assert_eq!(reply_changed.value["category"], "partial");
}

#[cfg(unix)]
#[tokio::test]
async fn issue_4443_thread_mentioned_app_admitted_on_scheduled_full_access_turn_and_approval_errors_clarify_prompt()
{
    let dir = tempfile::Builder::new()
        .prefix("cua-issue-4443-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "launch_app":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"launched":True,"pid":42,"window_id":7})})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "issue-4443-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    desk.full_access
        .store(true, std::sync::atomic::Ordering::SeqCst);
    // Simulate a scheduled wake (not person-started) on the same full-access thread.
    desk.not_person
        .store(true, std::sync::atomic::Ordering::SeqCst);
    desk.thread_mentioned_apps
        .lock()
        .unwrap()
        .insert(("t1".into(), app_key("com.anysphere.sand")));
    let engine = CuaAppEngine::new(Some(launch), None, desk.clone());

    let mut sched_ctx = startup_ctx();
    sched_ctx.thread = ThreadId::new("t1");
    sched_ctx.run_id = RunId::new("run-sched-1");

    // 1. Thread-mentioned app on same full-access thread succeeds on scheduled wake!
    engine
        .call(
            sched_ctx.clone(),
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.anysphere.sand"}),
        )
        .await
        .expect("mentioned app on full-access thread must be admitted on scheduled wake");

    // 2. Unmentioned app on same scheduled wake still requires approval AND clarifies prompt.
    let unmentioned_err = engine
        .call(
            sched_ctx.clone(),
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.apple.iCal"}),
        )
        .await
        .expect_err("unmentioned app on scheduled wake must require approval");
    assert_eq!(unmentioned_err.code(), "app_needs_approval");
    assert!(
        unmentioned_err
            .next_step()
            .unwrap_or("")
            .contains("interactive approval prompt was surfaced")
            && unmentioned_err
                .next_step()
                .unwrap_or("")
                .contains("computer_use.request"),
        "expected clarified surfaced-prompt next_step, got: {:?}",
        unmentioned_err.next_step()
    );

    // 3. When approval prompt cannot be opened, error clearly states none was surfaced.
    desk.ask_fails
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let no_prompt_err = engine
        .call(
            sched_ctx.clone(),
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.apple.Notes"}),
        )
        .await
        .expect_err("ask failure must return app_needs_approval");
    assert_eq!(no_prompt_err.code(), "app_needs_approval");
    assert!(
        no_prompt_err
            .next_step()
            .unwrap_or("")
            .contains("No approval prompt was surfaced")
            && no_prompt_err
                .next_step()
                .unwrap_or("")
                .contains("computer_use.request"),
        "expected clarified unsurfaced-prompt next_step, got: {:?}",
        no_prompt_err.next_step()
    );
    desk.ask_fails
        .store(false, std::sync::atomic::Ordering::SeqCst);

    // 4. Different thread does NOT inherit t1's mention admission.
    let mut other_thread = sched_ctx.clone();
    other_thread.thread = ThreadId::new("t2");
    other_thread.run_id = RunId::new("run-other");
    let other_err = engine
        .call(
            other_thread,
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.anysphere.sand"}),
        )
        .await
        .expect_err("different thread must not inherit mention admission");
    assert_eq!(other_err.code(), "app_needs_approval");

    // 5. Non-full-access (supervised) thread does NOT bypass approval via mention.
    desk.full_access
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let supervised_err = engine
        .call(
            sched_ctx.clone(),
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.anysphere.sand"}),
        )
        .await
        .expect_err("non-full-access thread must still ask even if mentioned");
    assert_eq!(supervised_err.code(), "app_needs_approval");
    desk.full_access
        .store(true, std::sync::atomic::Ordering::SeqCst);

    // 6. Explicit same-run Deny overrides mention admission.
    *desk.answer.lock().unwrap() = Some(AppAnswer::Deny);
    let denied_err = engine
        .call(
            sched_ctx.clone(),
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.anysphere.sand"}),
        )
        .await
        .expect_err("explicit deny must override mention admission");
    assert_eq!(denied_err.code(), "app_denied");
    *desk.answer.lock().unwrap() = None;

    // 7. Excluded app is NEVER admitted even if mentioned.
    desk.thread_mentioned_apps
        .lock()
        .unwrap()
        .insert(("t1".into(), app_key("com.apple.keychainaccess")));
    let excl_err = engine
        .call(
            sched_ctx,
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.apple.keychainaccess"}),
        )
        .await
        .expect_err("excluded app must stay blocked even if mentioned");
    assert_eq!(excl_err.code(), "app_excluded");
}

#[cfg(unix)]
#[tokio::test]
async fn issue_4436_readback_stays_fail_closed_on_missing_baseline_incomplete_tree_wrong_window_and_stop()
{
    let dir = tempfile::Builder::new()
        .prefix("cua-issue-4436-failclosed-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "get_window_state":
            count = sum(1 for line in open(LOG_PATH) if '"get_window_state"' in line)
            if count == 1:
                # 1st call (depth-limited observe) -> no full_rows_baseline
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                    "pid":42,"window_id":7,"window_title":"Grok Bot",
                    "window_bounds":{"x":0,"y":0,"width":800,"height":600},
                    "tree_markdown":"- [0] AXWindow \"Grok Bot\"\n  - [1] AXTextArea = \"\" (Prompt)",
                    "elements_complete":True,"snapshot_id":"snap-depth",
                    "elements":[
                        {"element_index":0,"element_token":"t0","role":"AXWindow","label":"Grok Bot","frame":{"x":0,"y":0,"w":800,"h":600}},
                        {"element_index":1,"element_token":"t1","parent_index":0,"role":"AXTextArea","label":"Prompt","value":"","actions":["AXPress"],"frame":{"x":20,"y":500,"w":700,"h":60}}
                    ]
                })})
            elif count == 2:
                # 2nd call (full observe) -> populates full_rows_baseline
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                    "pid":42,"window_id":7,"window_title":"Grok Bot",
                    "window_bounds":{"x":0,"y":0,"width":800,"height":600},
                    "tree_markdown":"- [0] AXWindow \"Grok Bot\"\n  - [1] AXTextArea = \"\" (Prompt)",
                    "elements_complete":True,"snapshot_id":"snap-full",
                    "elements":[
                        {"element_index":0,"element_token":"t0","role":"AXWindow","label":"Grok Bot","frame":{"x":0,"y":0,"w":800,"h":600}},
                        {"element_index":1,"element_token":"t1","parent_index":0,"role":"AXTextArea","label":"Prompt","value":"","actions":["AXPress"],"frame":{"x":20,"y":500,"w":700,"h":60}}
                    ]
                })})
            elif count == 3:
                # 3rd call (readback #1): elements_complete=False -> must stay fail-closed!
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                    "pid":42,"window_id":7,"window_title":"Grok Bot",
                    "window_bounds":{"x":0,"y":0,"width":800,"height":600},
                    "tree_markdown":"- [0] AXWindow \"Grok Bot\"\n  - [1] AXTextArea = \"\" (Prompt)",
                    "elements_complete":False,"snapshot_id":"snap-incomp",
                    "elements":[
                        {"element_index":0,"element_token":"t0","role":"AXWindow","label":"Grok Bot","frame":{"x":0,"y":0,"w":800,"h":600}},
                        {"element_index":1,"element_token":"t1","parent_index":0,"role":"AXTextArea","label":"Prompt","value":"","actions":["AXPress"],"frame":{"x":20,"y":500,"w":700,"h":60}}
                    ]
                })})
            elif count == 4:
                # 4th call (readback #2): wrong window_id=99 -> must stay fail-closed!
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                    "pid":42,"window_id":99,"window_title":"Other",
                    "window_bounds":{"x":0,"y":0,"width":800,"height":600},
                    "tree_markdown":"- [0] AXWindow \"Grok Bot\"\n  - [1] AXTextArea = \"\" (Prompt)",
                    "elements_complete":True,"snapshot_id":"snap-wrong-wid",
                    "elements":[
                        {"element_index":0,"element_token":"t0","role":"AXWindow","label":"Grok Bot","frame":{"x":0,"y":0,"w":800,"h":600}},
                        {"element_index":1,"element_token":"t1","parent_index":0,"role":"AXTextArea","label":"Prompt","value":"","actions":["AXPress"],"frame":{"x":20,"y":500,"w":700,"h":60}}
                    ]
                })})
            else:
                # 5th call (readback #3): stopped_by_person -> must propagate Err(Effect::Unknown)!
                send({"jsonrpc":"2.0","id":req_id,"result":err_result({
                    "code":"stopped_by_person",
                    "effect":"refused"
                },"Esc")})
            handled = True
        elif name == "type_text":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "code":"not_editable",
                "effect":"partial",
                "keys_sent":False,
                "message":"focus unconfirmed; no keys sent"
            })})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "issue-4436-fc-driver", &script);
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

    // 1. Depth-limited observe (no full_rows_baseline) -> MUST stay partial (Effect::Started).
    let obs_depth = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({"depth": 2}))
        .await
        .expect("depth observe");
    let ref_depth = obs_depth.value["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["index"] == 1)
        .unwrap()["ref"]
        .clone();
    let r_no_baseline = engine
        .call(
            bound_ctx(),
            AppMethod::TypeText,
            json!({"text": "no-baseline", "elementRef": ref_depth}),
        )
        .await
        .expect("partial without full baseline");
    assert_eq!(r_no_baseline.effect, Effect::Started);
    assert_eq!(r_no_baseline.value["category"], "partial");

    // 2. Full observe establishes baseline.
    let obs_full = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("full observe");
    let ref_full = obs_full.value["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["index"] == 1)
        .unwrap()["ref"]
        .clone();

    // 3. Incomplete readback (`elements_complete: false`) -> MUST stay partial.
    let r_incomp = engine
        .call(
            bound_ctx(),
            AppMethod::TypeText,
            json!({"text": "incomplete", "elementRef": ref_full}),
        )
        .await
        .expect("partial on incomplete readback");
    assert_eq!(r_incomp.effect, Effect::Started);
    assert_eq!(r_incomp.value["category"], "partial");

    // 4. Mismatched `window_id` on readback -> MUST stay partial.
    let r_wrong_wid = engine
        .call(
            bound_ctx(),
            AppMethod::TypeText,
            json!({"text": "wrong-wid", "elementRef": ref_full}),
        )
        .await
        .expect("partial on wrong window_id readback");
    assert_eq!(r_wrong_wid.effect, Effect::Started);
    assert_eq!(r_wrong_wid.value["category"], "partial");

    // 5. `stopped_by_person` during readback -> MUST propagate Err(stopped_by_person, Effect::Unknown).
    let stop_err = engine
        .call(
            bound_ctx(),
            AppMethod::TypeText,
            json!({"text": "stopped", "elementRef": ref_full}),
        )
        .await
        .expect_err("stopped_by_person during readback must propagate");
    assert_eq!(stop_err.code(), "stopped_by_person");
    assert_eq!(stop_err.effect(), Effect::Unknown);
}

/// A background `type_text` that reports `window_not_key` with `keys_sent: false` makes the host
/// read the window back once to decide between a clean refusal and an effect. When that readback
/// already shows a change, the later `SuspectedNoop` tree confirmation must reuse it: a second
/// whole-tree `get_window_state` only adds the wait of one more full read per refused action.
/// The tree confirms the typed text only when the changed field holds it; any other change leaves
/// the write unverifiable (it may have gone into another control), and never refused.
#[cfg(unix)]
#[tokio::test]
async fn window_not_key_type_text_readback_is_reused_by_tree_confirmation() {
    let (value, reads) = window_not_key_type_text_after_a_change("draft").await;
    assert_eq!(value["category"], "confirmed", "{value}");
    assert_eq!(reads, 1, "one post-action window read, reused for tree confirmation");

    let (value, reads) = window_not_key_type_text_after_a_change("mutated").await;
    assert_eq!(value["category"], "unverifiable", "{value}");
    assert!(value.get("refusal").is_none(), "{value}");
    assert_eq!(reads, 1);
}

/// Types "draft" into a field the fake driver reports as not taken (`window_not_key`), while the
/// window read after the action shows `landed` in that field. Returns the reply and the number of
/// window reads after the action.
#[cfg(unix)]
async fn window_not_key_type_text_after_a_change(landed: &str) -> (Value, usize) {
    let dir = tempfile::Builder::new()
        .prefix("cua-wnk-readback-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "get_window_state":
            count = sum(1 for line in open(LOG_PATH) if '"get_window_state"' in line)
            text_val = "LANDED" if count >= 2 else ""
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "pid":42,"window_id":7,"window_title":"Notes",
                "window_bounds":{"x":0,"y":0,"width":800,"height":600},
                "tree_markdown":f"- [0] AXWindow \"Notes\"\n  - [1] AXTextArea = \"{text_val}\" (Body)",
                "elements_complete":True,"snapshot_id":f"snap-{count}",
                "elements":[
                    {"element_index":0,"element_token":"t0","role":"AXWindow","label":"Notes","frame":{"x":0,"y":0,"w":800,"h":600}},
                    {"element_index":1,"element_token":"t1","parent_index":0,"role":"AXTextArea","label":"Body","value":text_val,"actions":["AXPress"],"frame":{"x":20,"y":500,"w":700,"h":60}}
                ]
            })})
            handled = True
        elif name == "type_text":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "code":"window_not_key",
                "effect":"suspected_noop",
                "keys_sent":False
            })})
            handled = True
"#
    .replace("LANDED", landed);
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "wnk-readback-driver", &script);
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
    let body_ref = obs.value["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["index"] == 1)
        .unwrap()["ref"]
        .clone();
    let reads = |log: &std::path::Path| {
        std::fs::read_to_string(log)
            .unwrap_or_default()
            .lines()
            .filter(|line| line.contains("\"get_window_state\""))
            .count()
    };
    let reads_before = reads(&log);
    // Long enough for both the readback (>= 1.5 s left) and tree confirmation (>= 5.5 s left).
    let mut call_ctx = bound_ctx();
    call_ctx.deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let reply = engine
        .call(
            call_ctx,
            AppMethod::TypeText,
            json!({"text": "draft", "elementRef": body_ref}),
        )
        .await
        .expect("type_text reply");
    (reply.value, reads(&log) - reads_before)
}

/// A background `app.menu` on a window that is not key refuses with `window_not_key`, and the live
/// driver attaches a read-first `next_call` (`get_window_state`). Re-reading the window does not
/// make it key and another `app.menu` needs the key window too, so the refusal must point at
/// `app.bringToFront()` (or another window) and never send the caller back to `app.menu`.
#[cfg(unix)]
#[tokio::test]
async fn background_menu_window_not_key_guidance_is_not_circular() {
    let dir = tempfile::Builder::new()
        .prefix("cua-wnk-menu-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "invoke_menu":
            send({"jsonrpc":"2.0","id":req_id,"result":err_result({"effect":"refused","code":"window_not_key","next_call":{"tool":"get_window_state","arguments":{"pid":42,"window_id":7}}},"window 7 is not key")})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "wnk-menu-driver", &script);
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
    let reply = engine
        .call(
            bound_ctx(),
            AppMethod::InvokeMenu,
            json!({"path": ["Window", "Untitled"]}),
        )
        .await
        .expect("Tier 2 window_not_key pass-through refusal");
    assert_eq!(reply.effect, Effect::NotSent);
    let refusal = &reply.value["refusal"];
    assert_eq!(refusal["refusalCode"], json!("window_not_key"), "{refusal}");
    assert_eq!(
        refusal["nextCall"],
        json!("await app.bringToFront()"),
        "{refusal}"
    );
    let next_step = refusal["nextStep"].as_str().unwrap_or_default();
    assert!(next_step.contains("app.bringToFront()"), "{next_step}");
    assert!(next_step.contains("app.endForeground()"), "{next_step}");
    assert!(next_step.contains("candidateWindows"), "{next_step}");
    assert!(
        !next_step.contains("app.menu(["),
        "window_not_key must not advise another app.menu call: {next_step}"
    );
    assert_eq!(refusal["recoveryAction"], json!("use_different_tool"));
}

/// Off macOS a pixel click needs a screenshot whose window position the driver proved
/// (`target_points::click_at_basis` refuses `stale_reference` without one), so the d017 fake
/// drivers answer a capture with a 64x64 picture of window 7 and its `window_basis`.
#[cfg(unix)]
const D017_PROVEN_SCREENSHOT: &str = r#"
        if name == "get_window_state" and args.get("include_screenshot"):
            import base64, struct, zlib
            def d017_chunk(kind, data):
                return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xffffffff)
            d017_rows = b"".join(b"\x00" * 65 for _ in range(64))
            d017_png = b"\x89PNG\r\n\x1a\n" + d017_chunk(b"IHDR", struct.pack(">IIBBBBB", 64, 64, 8, 0, 0, 0, 0)) + d017_chunk(b"IDAT", zlib.compress(d017_rows)) + d017_chunk(b"IEND", b"")
            send({"jsonrpc": "2.0", "id": req_id, "result": {
                "isError": False,
                "content": [
                    {"type": "text", "text": "window"},
                    {"type": "image", "mimeType": "image/png", "data": base64.b64encode(d017_png).decode("ascii")}
                ],
                "structuredContent": {
                    "pid": 42,
                    "window_id": 7,
                    "window_title": "Doc",
                    "snapshot_id": "snap-d017",
                    "window_bounds": {"x": 0, "y": 0, "width": 64, "height": 64},
                    "screenshot_width": 64,
                    "screenshot_height": 64,
                    "screenshot_scale": 1.0,
                    "capture_id": "cap-d017",
                    "window_basis": {"snapshot_id": "basis-d017", "capture_width": 64, "capture_height": 64, "pid": 42, "window_id": 7}
                }
            }})
            handled = True
"#;

/// Takes the screenshot whose pixels the clicks count in.
#[cfg(unix)]
async fn d017_place_pixels(engine: &CuaAppEngine) {
    let mut ctx = bound_ctx();
    ctx.call_id = 100;
    let shot = engine
        .call(ctx, AppMethod::Screenshot, json!({}))
        .await
        .expect("screenshot with a proven window basis");
    assert!(shot.image.is_some(), "the capture delivered its picture");
}

#[cfg(unix)]
#[tokio::test]
async fn d017_bring_to_front_foreground_lease_promotes_modifier_click_and_clears_on_end_foreground()
{
    let dir = tempfile::Builder::new()
        .prefix("cua-d017-fg-lease-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = format!("{D017_PROVEN_SCREENSHOT}{}", r#"
        if name == "bring_to_front":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"confirmed","activated":True})})
            handled = True
        elif name in ("click", "right_click"):
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"confirmed","delivery_mode":args.get("delivery_mode")})})
            handled = True
"#);
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "d017-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    desk.full_access
        .store(true, std::sync::atomic::Ordering::SeqCst);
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
    d017_place_pixels(&engine).await;

    let mut ctx = bound_ctx();
    // 1. Before bring_to_front, modifier click stays background.
    ctx.call_id = 1;
    engine
        .call(
            ctx.clone(),
            AppMethod::Click,
            json!({"x": 20, "y": 20, "modifiers": ["cmd"]}),
        )
        .await
        .expect("pre-lease modifier click");

    // 2. bring_to_front acquires the foreground lease on (thread, run_id, window 7).
    ctx.call_id = 2;
    engine
        .call(ctx.clone(), AppMethod::BringToFront, json!({"settle": false}))
        .await
        .expect("bringToFront");

    // 3. Under active foreground lease, click and right_click with non-empty modifiers promote to
    //    `delivery_mode: "foreground"`, while plain click without modifiers stays `"background"`.
    ctx.call_id = 3;
    engine
        .call(
            ctx.clone(),
            AppMethod::Click,
            json!({"x": 20, "y": 20, "modifiers": ["cmd"]}),
        )
        .await
        .expect("leased modifier click");
    ctx.call_id = 4;
    engine
        .call(
            ctx.clone(),
            AppMethod::RightClick,
            json!({"x": 20, "y": 20, "modifiers": ["shift"]}),
        )
        .await
        .expect("leased modifier right_click");
    ctx.call_id = 5;
    engine
        .call(ctx.clone(), AppMethod::Click, json!({"x": 20, "y": 20}))
        .await
        .expect("plain click without modifiers");

    // 4. end_foreground clears the lease; subsequent modifier click returns to `"background"`.
    ctx.call_id = 6;
    engine
        .call(ctx.clone(), AppMethod::EndForeground, json!({}))
        .await
        .expect("endForeground");
    ctx.call_id = 7;
    engine
        .call(
            ctx.clone(),
            AppMethod::Click,
            json!({"x": 20, "y": 20, "modifiers": ["cmd"]}),
        )
        .await
        .expect("post-endForeground modifier click");

    // 5. Re-entering bring_to_front in the same FullAccess turn re-acquires the lease.
    ctx.call_id = 8;
    engine
        .call(ctx.clone(), AppMethod::BringToFront, json!({"settle": false}))
        .await
        .expect("re-enter bringToFront");
    ctx.call_id = 9;
    engine
        .call(
            ctx.clone(),
            AppMethod::Click,
            json!({"x": 20, "y": 20, "modifiers": ["alt"]}),
        )
        .await
        .expect("re-leased modifier click");

    let logged: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|entry| {
            matches!(
                entry.get("tool").and_then(Value::as_str),
                Some("click" | "right_click")
            )
        })
        .collect();
    assert_eq!(logged.len(), 6, "expected 6 click/right_click calls: {logged:?}");
    let modes: Vec<(&str, &str)> = logged
        .iter()
        .map(|entry| {
            (
                entry["tool"].as_str().unwrap(),
                entry["args"]["delivery_mode"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        modes,
        vec![
            ("click", "background"),
            ("click", "foreground"),
            ("right_click", "foreground"),
            ("click", "background"),
            ("click", "background"),
            ("click", "foreground"),
        ],
        "modifier clicks must promote to foreground strictly while the window foreground lease is held"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn d017_unconfirmed_bring_to_front_never_acquires_or_retains_foreground_lease() {
    let dir = tempfile::Builder::new()
        .prefix("cua-d017-unconfirmed-btf-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = format!("{D017_PROVEN_SCREENSHOT}{}", r#"
        if not hasattr(log_event, "_btf_seq"):
            log_event._btf_seq = 0
        if name == "bring_to_front":
            log_event._btf_seq += 1
            seq = log_event._btf_seq
            if seq == 1:
                # isError: false, but effect is unverifiable -> must NOT acquire lease.
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"unverifiable","activated":True})})
            elif seq == 2:
                # effect confirmed, but activated field missing -> must NOT acquire lease.
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"confirmed"})})
            elif seq == 3:
                # effect confirmed, but activated is false -> must NOT acquire lease.
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"confirmed","activated":False})})
            elif seq == 4:
                # Affirmatively confirmed + activated: true -> acquires lease.
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"confirmed","activated":True})})
            elif seq == 5:
                # Subsequent unconfirmed bring_to_front clears any previously held lease.
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"unverifiable","activated":True})})
            elif seq == 6:
                # Re-acquire lease.
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"confirmed","activated":True})})
            elif seq == 7:
                # Pass-through Tier 2 refusal early-return clears prior lease.
                send({"jsonrpc":"2.0","id":req_id,"result":err_result({"effect":"refused","code":"window_not_key","activated":False,"request_accepted":False},"window not key")})
            elif seq == 8:
                # Re-acquire lease again.
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"confirmed","activated":True})})
            else:
                # Error / possible-commit unknown outcome (`Err` early-return) clears prior lease.
                send({"jsonrpc":"2.0","id":req_id,"result":err_result({"code":"delivery_failed"},"bring_to_front failed")})
            handled = True
        elif name == "click":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"confirmed","delivery_mode":args.get("delivery_mode")})})
            handled = True
"#);
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "d017-unconfirmed-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    desk.full_access
        .store(true, std::sync::atomic::Ordering::SeqCst);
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
    d017_place_pixels(&engine).await;

    let mut ctx = bound_ctx();
    for step in 1..=9 {
        ctx.call_id = step * 2 - 1;
        let btf = engine
            .call(ctx.clone(), AppMethod::BringToFront, json!({"settle": false}))
            .await;
        if step == 9 {
            assert!(btf.is_err(), "step 9 bring_to_front should return Err");
        } else {
            btf.expect("bring_to_front reply");
        }
        ctx.call_id = step * 2;
        engine
            .call(
                ctx.clone(),
                AppMethod::Click,
                json!({"x": 20, "y": 20, "modifiers": ["cmd"]}),
            )
            .await
            .expect("modifier click");
    }

    let modes: Vec<String> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|entry| entry.get("tool").and_then(Value::as_str) == Some("click"))
        .map(|entry| entry["args"]["delivery_mode"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        modes,
        vec![
            "background",
            "background",
            "background",
            "foreground",
            "background",
            "foreground",
            "background",
            "foreground",
            "background",
        ],
        "only affirmatively confirmed + activated:true bring_to_front may hold the foreground lease, and pass-through/error outcomes must clear any prior lease"
    );
}

#[test]
fn foreground_lease_escalation_predicate_enforces_safety_invariants() {
    use crate::cua::engine::reliability::should_escalate_background_unavailable_to_foreground;

    let bg_refused = AppReply {
        value: json!({
            "category": "refused",
            "refusal": {
                "recoverable": true,
                "effectStarted": false,
                "nothingSent": true,
                "code": "unsupported",
                "refusalCode": "background_unavailable"
            }
        }),
        effect: Effect::NotSent,
        image: None,
    };
    let bg_forwarded: serde_json::Map<String, Value> =
        serde_json::from_value(json!({"delivery_mode": "background"})).unwrap();
    let empty_args = serde_json::Map::new();

    // Eligible under active lease + foreground grant.
    for tool in ["click", "right_click", "drag", "scroll", "type_text", "press_key"] {
        assert!(
            should_escalate_background_unavailable_to_foreground(
                tool,
                &bg_forwarded,
                &empty_args,
                true,
                true,
                true,                &bg_refused,
            ),
            "{tool} should escalate on pre-dispatch background_unavailable under active lease"
        );
    }

    // Never escalates without lease or without foreground grant.
    assert!(!should_escalate_background_unavailable_to_foreground(
        "click",
        &bg_forwarded,
        &empty_args,
        true,
        false,
        true,        &bg_refused,
    ));
    assert!(!should_escalate_background_unavailable_to_foreground(
        "click",
        &bg_forwarded,
        &empty_args,
        false,
        true,
        true,        &bg_refused,
    ));

    // Never escalates when `send: true` is set.
    let send_args: serde_json::Map<String, Value> =
        serde_json::from_value(json!({"send": true})).unwrap();
    assert!(!should_escalate_background_unavailable_to_foreground(
        "click",
        &bg_forwarded,
        &send_args,
        true,
        true,
        true,        &bg_refused,
    ));

    // Never escalates when already foreground.
    let fg_forwarded: serde_json::Map<String, Value> =
        serde_json::from_value(json!({"delivery_mode": "foreground"})).unwrap();
    assert!(!should_escalate_background_unavailable_to_foreground(
        "click",
        &fg_forwarded,
        &empty_args,
        true,
        true,
        true,        &bg_refused,
    ));

    // Never escalates on methods without delivery_mode (`move_cursor`, and `set_value` where the driver lists none).
    assert!(!should_escalate_background_unavailable_to_foreground(
        "move_cursor",
        &bg_forwarded,
        &empty_args,
        true,
        true,
        true,        &bg_refused,
    ));
    for listed in [true, false] {
        assert_eq!(
            should_escalate_background_unavailable_to_foreground(
                "set_value",
                &serde_json::Map::new(),
                &empty_args,
                true,
                true,
                listed,
                &bg_refused,
            ),
            listed
        );
    }

    // Never escalates when effect_started == true or nothingSent != true or Effect != NotSent.
    let started_reply = AppReply {
        value: json!({
            "category": "refused",
            "refusal": {
                "recoverable": true,
                "effectStarted": true,
                "nothingSent": false,
                "code": "unsupported",
                "refusalCode": "background_unavailable"
            }
        }),
        effect: Effect::NotSent,
        image: None,
    };
    assert!(!should_escalate_background_unavailable_to_foreground(
        "click",
        &bg_forwarded,
        &empty_args,
        true,
        true,
        true,        &started_reply,
    ));
    let effect_started_reply = AppReply {
        effect: Effect::Started,
        ..bg_refused.clone()
    };
    assert!(!should_escalate_background_unavailable_to_foreground(
        "click",
        &bg_forwarded,
        &empty_args,
        true,
        true,
        true,        &effect_started_reply,
    ));

    // Never escalates for other refusal codes (e.g. `window_not_key`, `not_editable`).
    let other_code = AppReply {
        value: json!({
            "category": "refused",
            "refusal": {
                "recoverable": true,
                "effectStarted": false,
                "nothingSent": true,
                "code": "driver_refused",
                "refusalCode": "window_not_key"
            }
        }),
        effect: Effect::NotSent,
        image: None,
    };
    assert!(!should_escalate_background_unavailable_to_foreground(
        "click",
        &bg_forwarded,
        &empty_args,
        true,
        true,
        true,        &other_code,
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn bring_to_front_lease_escalates_background_unavailable_once_and_respects_all_guards() {
    let dir = tempfile::Builder::new()
        .prefix("cua-bg-escalate-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = format!(
        "{D017_PROVEN_SCREENSHOT}{}",
        r#"
        if name == "get_window_state" and not args.get("include_screenshot"):
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "pid":42,"window_id":7,"window_title":"Doc",
                "window_bounds":{"x":0,"y":0,"width":64,"height":64},
                "tree_markdown":"- [0] AXWindow \"Doc\"\n  - [1] AXButton \"Go\"\n  - [2] AXTextArea \"Editor\"",
                "elements_complete":True,"snapshot_id":"snap-bg-escalate",
                "elements":[
                    {"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{"x":0,"y":0,"w":64,"h":64}},
                    {"element_index":1,"element_token":"t1","parent_index":0,"role":"AXButton","label":"Go","actions":["AXPress"],"frame":{"x":10,"y":10,"w":20,"h":20}},
                    {"element_index":2,"element_token":"t2","parent_index":0,"role":"AXTextArea","label":"Editor","value":"","editable":True,"actions":["AXPress"],"frame":{"x":10,"y":35,"w":40,"h":20}}
                ]
            })})
            handled = True
        elif name == "bring_to_front":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"confirmed","activated":True})})
            handled = True
        elif name in ("click", "right_click", "drag", "scroll", "type_text", "press_key"):
            if name == "type_text" and args.get("text") == "partial-effect":
                # Simulated post-dispatch / effect-started refusal: must NEVER retry in foreground.
                send({"jsonrpc":"2.0","id":req_id,"result":err_result({
                    "effect":"partial",
                    "code":"background_unavailable",
                    "request_accepted":True,
                    "possible_commit":True
                },"input started before background failure")})
            elif args.get("delivery_mode") == "background":
                send({"jsonrpc":"2.0","id":req_id,"result":err_result({
                    "effect":"refused",
                    "code":"background_unavailable",
                    "request_accepted":False
                },"window refuses background input")})
            elif name == "press_key" and args.get("key") == "Escape":
                # Even if foreground also refuses, engine must NOT retry a second time.
                send({"jsonrpc":"2.0","id":req_id,"result":err_result({
                    "effect":"refused",
                    "code":"background_unavailable",
                    "request_accepted":False
                },"still unavailable")})
            else:
                res_obj = {"effect":"confirmed","delivery_mode":args.get("delivery_mode")}
                if name == "type_text":
                    res_obj["verified"] = True
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result(res_obj)})
            handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "bg-escalate-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    desk.full_access
        .store(true, std::sync::atomic::Ordering::SeqCst);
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
    d017_place_pixels(&engine).await;

    let obs = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    let btn_ref = obs.value["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["index"] == 1)
        .unwrap()["ref"]
        .clone();
    let editor_ref = obs.value["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["index"] == 2)
        .unwrap()["ref"]
        .clone();

    let mut ctx = bound_ctx();

    // 1. Without bringToFront() lease, background_unavailable returns Tier 2 RefusedResult
    //    without retrying in foreground.
    ctx.call_id = 1;
    let pre_lease = engine
        .call(
            ctx.clone(),
            AppMethod::Click,
            json!({"elementRef": btn_ref}),
        )
        .await
        .expect("Tier 2 RefusedResult without lease");
    assert_eq!(pre_lease.effect, Effect::NotSent);
    assert_eq!(pre_lease.value["category"], "refused");
    assert_eq!(
        pre_lease.value["refusal"]["refusalCode"],
        "background_unavailable"
    );

    // 2. Acquire foreground lease via bringToFront().
    ctx.call_id = 2;
    engine
        .call(ctx.clone(), AppMethod::BringToFront, json!({"settle": false}))
        .await
        .expect("bringToFront");

    // 3. Under active lease + foreground_granted, click, double-click (count: 2), right_click,
    //    drag, scroll, and type_text all retry ONCE with delivery_mode: "foreground" and succeed.
    ctx.call_id = 3;
    let click_ok = engine
        .call(
            ctx.clone(),
            AppMethod::Click,
            json!({"elementRef": btn_ref}),
        )
        .await
        .expect("click escalated to foreground");
    assert_eq!(click_ok.value["category"], "confirmed");

    ctx.call_id = 4;
    let dbl_ok = engine
        .call(
            ctx.clone(),
            AppMethod::Click,
            json!({"elementRef": btn_ref, "count": 2}),
        )
        .await
        .expect("double-click escalated to foreground");
    assert_eq!(dbl_ok.value["category"], "confirmed");

    ctx.call_id = 5;
    let rc_ok = engine
        .call(
            ctx.clone(),
            AppMethod::RightClick,
            json!({"elementRef": btn_ref}),
        )
        .await
        .expect("right_click escalated to foreground");
    assert_eq!(rc_ok.value["category"], "confirmed");

    ctx.call_id = 6;
    let drag_ok = engine
        .call(
            ctx.clone(),
            AppMethod::Drag,
            json!({"fromElementRef": btn_ref, "toElementRef": editor_ref}),
        )
        .await
        .expect("drag escalated to foreground");
    assert_eq!(drag_ok.value["category"], "confirmed");

    ctx.call_id = 7;
    let scroll_ok = engine
        .call(
            ctx.clone(),
            AppMethod::Scroll,
            json!({"elementRef": editor_ref, "direction": "down", "amount": 3}),
        )
        .await
        .expect("scroll escalated to foreground");
    assert_eq!(scroll_ok.value["category"], "confirmed");

    ctx.call_id = 8;
    let type_ok = engine
        .call(
            ctx.clone(),
            AppMethod::TypeText,
            json!({"text": "hello", "elementRef": editor_ref}),
        )
        .await
        .expect("type_text escalated to foreground");
    assert_eq!(type_ok.value["category"], "confirmed");

    // 3b. Bounded single retry: if foreground retry also refuses, returns RefusedResult with at
    //     most 2 driver calls (1 background + 1 foreground), never looping.
    ctx.call_id = 9;
    let bounded = engine
        .call(
            ctx.clone(),
            AppMethod::PressKey,
            json!({"key": "Escape"}),
        )
        .await
        .expect("bounded single retry returns refusal");
    assert_eq!(bounded.effect, Effect::NotSent);
    assert_eq!(bounded.value["category"], "refused");

    // 4. With `send: true`, NEVER auto-escalates to foreground even under active lease.
    ctx.call_id = 10;
    let send_refused = engine
        .call(
            ctx.clone(),
            AppMethod::Click,
            json!({"elementRef": btn_ref, "send": true}),
        )
        .await
        .expect("send: true stays Tier 2 refusal without foreground retry");
    assert_eq!(send_refused.effect, Effect::NotSent);
    assert_eq!(send_refused.value["category"], "refused");

    // 5. With `effect_started == true` (`!nothing_sent`), NEVER auto-retries in foreground.
    ctx.call_id = 11;
    let partial_err = engine
        .call(
            ctx.clone(),
            AppMethod::TypeText,
            json!({"text": "partial-effect", "elementRef": editor_ref}),
        )
        .await
        .expect_err("effect_started/possible_commit refusal must fail closed without retry");
    assert_eq!(partial_err.effect(), Effect::Unknown);

    // 6. After endForeground(), the lease is gone and background_unavailable does not escalate.
    ctx.call_id = 12;
    engine
        .call(ctx.clone(), AppMethod::EndForeground, json!({}))
        .await
        .expect("endForeground");
    ctx.call_id = 13;
    let post_end = engine
        .call(
            ctx.clone(),
            AppMethod::Click,
            json!({"elementRef": btn_ref}),
        )
        .await
        .expect("post-endForeground stays Tier 2 refusal");
    assert_eq!(post_end.effect, Effect::NotSent);
    assert_eq!(post_end.value["category"], "refused");

    let logged: Vec<(String, String)> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|entry| {
            matches!(
                entry.get("tool").and_then(Value::as_str),
                Some("click" | "right_click" | "drag" | "scroll" | "type_text" | "press_key")
            )
        })
        .map(|entry| {
            (
                entry["tool"].as_str().unwrap().to_owned(),
                entry["args"]["delivery_mode"]
                    .as_str()
                    .unwrap_or("")
                    .to_owned(),
            )
        })
        .collect();
    assert_eq!(
        logged,
        vec![
            // 1. Pre-lease click: background only (no retry).
            ("click".into(), "background".into()),
            // 3. Under active lease: each method retries ONCE with foreground.
            ("click".into(), "background".into()),
            ("click".into(), "foreground".into()),
            ("click".into(), "background".into()),
            ("click".into(), "foreground".into()),
            ("right_click".into(), "background".into()),
            ("right_click".into(), "foreground".into()),
            ("drag".into(), "background".into()),
            ("drag".into(), "foreground".into()),
            ("scroll".into(), "background".into()),
            ("scroll".into(), "foreground".into()),
            ("type_text".into(), "background".into()),
            ("type_text".into(), "foreground".into()),
            // 3b. Bounded single retry on persistent refusal (1 bg + 1 fg, never more).
            ("press_key".into(), "background".into()),
            ("press_key".into(), "foreground".into()),
            // 4. send: true: background only (no foreground escalation).
            ("click".into(), "background".into()),
            // 5. effect_started / possible_commit: background only (no foreground retry).
            ("type_text".into(), "background".into()),
            // 6. Post-endForeground: background only (lease cleared).
            ("click".into(), "background".into()),
        ],
        "unexpected driver call sequence: {logged:?}"
    );
}
