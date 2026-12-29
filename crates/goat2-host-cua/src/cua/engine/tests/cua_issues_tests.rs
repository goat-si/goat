// Regression tests for macOS CUA issues #4435, #4436, and #4443.

#[cfg(unix)]
#[tokio::test]
async fn issue_4435_end_foreground_preserves_full_access_reentry_while_gating_non_full_access_and_explicit_deny()
 {
    use std::sync::atomic::Ordering::SeqCst;
    let extra = r#"
        if name == "bring_to_front":
            reply_ok(req_id, {"effect": "confirmed", "activated": True}); handled = True
"#;
    let rig = DriverRig::bound_full_access(extra).await;
    let (engine, desk) = (&rig.engine, &rig.desk);

    // 1. Cell 1 in full-access person-started turn: bringToFront -> endForeground.
    let mut cell1 = bound_ctx();
    cell1.cell_id = "cell-1".into();
    engine
        .call(
            cell1.clone(),
            AppMethod::BringToFront,
            json!({"settle": false}),
        )
        .await
        .expect("first bringToFront");
    let ended = engine
        .call(cell1, AppMethod::EndForeground, json!({}))
        .await
        .expect("endForeground");
    assert_eq!(ended.value["ended"], true);

    // 2. Cell 2 of the SAME full-access turn: bringToFront MUST succeed again!
    let mut cell2 = ctx_at(2);
    cell2.cell_id = "cell-2".into();
    engine
        .call(
            cell2.clone(),
            AppMethod::BringToFront,
            json!({"settle": false}),
        )
        .await
        .expect("second bringToFront");

    // 3. Explicit foreground decline in the same full-access turn MUST still refuse.
    desk.foreground_denied.store(true, SeqCst);
    let denied_err = engine
        .call(cell2, AppMethod::BringToFront, json!({"settle": false}))
        .await
        .expect_err("explicit decline");
    assert_eq!(denied_err.code(), "foreground_not_approved");
    desk.foreground_denied.store(false, SeqCst);

    // 4. Non-full-access turn with explicit foreground approval: endForeground revokes it.
    desk.full_access.store(false, SeqCst);
    desk.foreground_allowed.store(true, SeqCst);
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let mut non_fa = bound_ctx();
    non_fa.run_id = RunId::new("run-non-fa");
    non_fa.cell_id = "cell-non-fa-1".into();
    engine
        .call(
            non_fa.clone(),
            AppMethod::BringToFront,
            json!({"settle": false}),
        )
        .await
        .expect("approved non-fa");
    engine
        .call(non_fa.clone(), AppMethod::EndForeground, json!({}))
        .await
        .expect("endForeground");
    non_fa.cell_id = "cell-non-fa-2".into();
    non_fa.call_id = 3;
    let non_fa_err = engine
        .call(non_fa, AppMethod::BringToFront, json!({"settle": false}))
        .await
        .expect_err("revoked");
    assert_eq!(non_fa_err.code(), "foreground_not_approved");

    // 5. Unattended run gets no implicit foreground.
    desk.full_access.store(true, SeqCst);
    desk.foreground_allowed.store(false, SeqCst);
    desk.not_person.store(true, SeqCst);
    let mut unattended = bound_ctx();
    unattended.run_id = RunId::new("run-unattended");
    let err = engine
        .call(
            unattended,
            AppMethod::BringToFront,
            json!({"settle": false}),
        )
        .await
        .expect_err("unattended");
    assert_eq!(err.code(), "foreground_not_approved");
}

#[cfg(unix)]
#[tokio::test]
async fn issue_4436_background_type_not_editable_keys_sent_false_with_unchanged_readback_returns_tier2_refusal()
 {
    let extra = r#"
        if name == "get_window_state":
            count = sum(1 for line in open(LOG_PATH) if '"get_window_state"' in line)
            tv = "mutated" if count >= 4 else ""
            reply_win(req_id, title="Grok Bot", bounds={"x":0,"y":0,"width":800,"height":600}, snap=f"snap-{count}",
                md=f'- [0] AXWindow "Grok Bot"\n  - [1] AXWebArea\n    - [2] AXTextArea = "{tv}" (Prompt)',
                elems=[
                    {"element_index":0,"element_token":"t0","role":"AXWindow","label":"Grok Bot","frame":{"x":0,"y":0,"w":800,"h":600}},
                    {"element_index":1,"element_token":"t1","parent_index":0,"role":"AXWebArea","frame":{"x":0,"y":40,"w":800,"h":560}},
                    {"element_index":2,"element_token":"t2","parent_index":1,"role":"AXTextArea","label":"Prompt","value":tv,"actions":["AXPress"],"frame":{"x":20,"y":500,"w":700,"h":60}}
                ])
            handled = True
        elif name == "type_text":
            code = "window_not_key" if args.get("text") == "window-not-key" else "not_editable"
            reply_ok(req_id, {"code": code, "effect": "partial", "keys_sent": False, "message": "no keys sent"})
            handled = True
"#;
    let rig = DriverRig::bound(extra).await;
    let obs = rig
        .engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    let text_area_ref = elem_ref(&obs, 2);

    // 1. Background type_text partial + not_editable + keys_sent:false with unchanged readback -> Tier 2 refusal.
    let reply = rig
        .engine
        .call(
            bound_ctx(),
            AppMethod::TypeText,
            json!({"text": "hello draft", "elementRef": text_area_ref}),
        )
        .await
        .expect("Tier 2 refusal");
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
            .any(|e| e == "observed:readback_unchanged")
    );

    // 2. Same for window_not_key + keys_sent:false with unchanged readback.
    let reply_wnk = rig
        .engine
        .call(
            bound_ctx(),
            AppMethod::TypeText,
            json!({"text": "window-not-key", "elementRef": text_area_ref}),
        )
        .await
        .expect("Tier 2 window_not_key");
    assert_eq!(reply_wnk.effect, Effect::NotSent);
    assert_eq!(reply_wnk.value["category"], "refused");
    assert_eq!(reply_wnk.value["refusal"]["code"], "window_not_key");
    assert_eq!(reply_wnk.value["refusal"]["nothingSent"], true);
    assert_eq!(
        reply_wnk.value["refusal"]["nextCall"],
        "await app.setValue(ref, text)"
    );

    // 3. Fail-closed: if readback shows mutation, MUST remain category: "partial" with Effect::Started.
    let reply_changed = rig
        .engine
        .call(
            bound_ctx(),
            AppMethod::TypeText,
            json!({"text": "changed draft", "elementRef": text_area_ref}),
        )
        .await
        .expect("partial reply");
    assert_eq!(reply_changed.effect, Effect::Started);
    assert_eq!(reply_changed.value["category"], "partial");
}

#[cfg(unix)]
#[tokio::test]
async fn issue_4443_thread_mentioned_app_admitted_on_scheduled_full_access_turn_and_approval_errors_clarify_prompt()
 {
    use std::sync::atomic::Ordering::SeqCst;
    let extra = r#"
        if name == "launch_app":
            reply_ok(req_id, {"launched": True, "pid": 42, "window_id": 7}); handled = True
"#;
    let desk = desk_full_access();
    desk.not_person.store(true, SeqCst);
    desk.thread_mentioned_apps
        .lock()
        .unwrap()
        .insert(("t1".into(), app_key("com.anysphere.sand")));
    let rig = DriverRig::plain(extra, desk);
    let (engine, desk) = (&rig.engine, &rig.desk);

    let mut sched_ctx = startup_ctx();
    sched_ctx.thread = ThreadId::new("t1");
    sched_ctx.run_id = RunId::new("run-sched-1");

    // 1. Thread-mentioned app on same full-access thread succeeds on scheduled wake.
    engine
        .call(
            sched_ctx.clone(),
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.anysphere.sand"}),
        )
        .await
        .expect("mentioned app admitted");

    // 2. Unmentioned app still requires approval and clarifies surfaced prompt.
    let unmentioned_err = engine
        .call(
            sched_ctx.clone(),
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.apple.iCal"}),
        )
        .await
        .expect_err("unmentioned");
    assert_eq!(unmentioned_err.code(), "app_needs_approval");
    let ns = unmentioned_err.next_step().unwrap_or("");
    assert!(
        ns.contains("interactive approval prompt was surfaced")
            && ns.contains("computer_use.request"),
        "{ns}"
    );

    // 3. When approval prompt cannot be opened, error clarifies none was surfaced.
    desk.ask_fails.store(true, SeqCst);
    let no_prompt_err = engine
        .call(
            sched_ctx.clone(),
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.apple.Notes"}),
        )
        .await
        .expect_err("ask fails");
    assert_eq!(no_prompt_err.code(), "app_needs_approval");
    let ns2 = no_prompt_err.next_step().unwrap_or("");
    assert!(
        ns2.contains("No approval prompt was surfaced") && ns2.contains("computer_use.request"),
        "{ns2}"
    );
    desk.ask_fails.store(false, SeqCst);

    // 4. Different thread does NOT inherit t1's mention admission.
    let mut other_thread = sched_ctx.clone();
    other_thread.thread = ThreadId::new("t2");
    other_thread.run_id = RunId::new("run-other");
    assert_eq!(
        engine
            .call(
                other_thread,
                AppMethod::LaunchApp,
                json!({"bundle_id": "com.anysphere.sand"})
            )
            .await
            .unwrap_err()
            .code(),
        "app_needs_approval"
    );

    // 5. Non-full-access (supervised) thread does NOT bypass approval via mention.
    desk.full_access.store(false, SeqCst);
    assert_eq!(
        engine
            .call(
                sched_ctx.clone(),
                AppMethod::LaunchApp,
                json!({"bundle_id": "com.anysphere.sand"})
            )
            .await
            .unwrap_err()
            .code(),
        "app_needs_approval"
    );
    desk.full_access.store(true, SeqCst);

    // 6. Explicit same-run Deny overrides mention admission.
    *desk.answer.lock().unwrap() = Some(AppAnswer::Deny);
    assert_eq!(
        engine
            .call(
                sched_ctx.clone(),
                AppMethod::LaunchApp,
                json!({"bundle_id": "com.anysphere.sand"})
            )
            .await
            .unwrap_err()
            .code(),
        "app_denied"
    );
    *desk.answer.lock().unwrap() = None;

    // 7. Excluded app is NEVER admitted even if mentioned.
    desk.thread_mentioned_apps
        .lock()
        .unwrap()
        .insert(("t1".into(), app_key("com.apple.keychainaccess")));
    assert_eq!(
        engine
            .call(
                sched_ctx,
                AppMethod::LaunchApp,
                json!({"bundle_id": "com.apple.keychainaccess"})
            )
            .await
            .unwrap_err()
            .code(),
        "app_excluded"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn issue_4436_readback_stays_fail_closed_on_missing_baseline_incomplete_tree_wrong_window_and_stop()
 {
    let extra = r#"
        if name == "get_window_state":
            count = sum(1 for line in open(LOG_PATH) if '"get_window_state"' in line)
            if count >= 5:
                reply_err(req_id, {"code": "stopped_by_person", "effect": "refused"}, "Esc")
            else:
                wid = 99 if count == 4 else 7
                title = "Other" if count == 4 else "Grok Bot"
                reply_win(req_id, title=title, wid=wid, bounds={"x":0,"y":0,"width":800,"height":600},
                    snap=f"snap-{count}", complete=(count != 3),
                    md='- [0] AXWindow "Grok Bot"\n  - [1] AXTextArea = "" (Prompt)',
                    elems=[
                        {"element_index":0,"element_token":"t0","role":"AXWindow","label":"Grok Bot","frame":{"x":0,"y":0,"w":800,"h":600}},
                        {"element_index":1,"element_token":"t1","parent_index":0,"role":"AXTextArea","label":"Prompt","value":"","actions":["AXPress"],"frame":{"x":20,"y":500,"w":700,"h":60}}
                    ])
            handled = True
        elif name == "type_text":
            reply_ok(req_id, {"code": "not_editable", "effect": "partial", "keys_sent": False, "message": "focus unconfirmed; no keys sent"})
            handled = True
"#;
    let rig = DriverRig::bound(extra).await;

    // 1. Depth-limited observe (no full_rows_baseline) -> stays partial (Effect::Started).
    let obs_depth = rig
        .engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({"depth": 2}))
        .await
        .expect("depth observe");
    let r = rig
        .engine
        .call(
            bound_ctx(),
            AppMethod::TypeText,
            json!({"text": "no-baseline", "elementRef": elem_ref(&obs_depth, 1)}),
        )
        .await
        .expect("partial");
    assert_eq!(
        (r.effect, &r.value["category"]),
        (Effect::Started, &json!("partial"))
    );

    // 2. Full observe establishes baseline.
    let obs_full = rig
        .engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("full observe");
    let ref_full = elem_ref(&obs_full, 1);

    // 3. Incomplete readback & 4. Mismatched window_id -> stay partial.
    for text in ["incomplete", "wrong-wid"] {
        let r = rig
            .engine
            .call(
                bound_ctx(),
                AppMethod::TypeText,
                json!({"text": text, "elementRef": ref_full}),
            )
            .await
            .expect(text);
        assert_eq!(
            (r.effect, &r.value["category"]),
            (Effect::Started, &json!("partial")),
            "{text}"
        );
    }

    // 5. stopped_by_person during readback -> Err(stopped_by_person, Effect::Unknown).
    let stop_err = rig
        .engine
        .call(
            bound_ctx(),
            AppMethod::TypeText,
            json!({"text": "stopped", "elementRef": ref_full}),
        )
        .await
        .expect_err("stopped");
    assert_eq!(stop_err.code(), "stopped_by_person");
    assert_eq!(stop_err.effect(), Effect::Unknown);
}

#[cfg(unix)]
#[tokio::test]
async fn window_not_key_type_text_readback_is_reused_by_tree_confirmation() {
    let (value, reads) = window_not_key_type_text_after_a_change("draft").await;
    assert_eq!(value["category"], "confirmed", "{value}");
    assert_eq!(
        reads, 1,
        "one post-action window read, reused for tree confirmation"
    );

    let (value, reads) = window_not_key_type_text_after_a_change("mutated").await;
    assert_eq!(value["category"], "unverifiable", "{value}");
    assert!(value.get("refusal").is_none(), "{value}");
    assert_eq!(reads, 1);
}

#[cfg(unix)]
async fn window_not_key_type_text_after_a_change(landed: &str) -> (Value, usize) {
    let extra = r#"
        if name == "get_window_state":
            count = sum(1 for line in open(LOG_PATH) if '"get_window_state"' in line)
            tv = "LANDED" if count >= 2 else ""
            reply_win(req_id, title="Notes", bounds={"x":0,"y":0,"width":800,"height":600}, snap=f"snap-{count}",
                md=f'- [0] AXWindow "Notes"\n  - [1] AXTextArea = "{tv}" (Body)',
                elems=[
                    {"element_index":0,"element_token":"t0","role":"AXWindow","label":"Notes","frame":{"x":0,"y":0,"w":800,"h":600}},
                    {"element_index":1,"element_token":"t1","parent_index":0,"role":"AXTextArea","label":"Body","value":tv,"actions":["AXPress"],"frame":{"x":20,"y":500,"w":700,"h":60}}
                ])
            handled = True
        elif name == "type_text":
            reply_ok(req_id, {"code": "window_not_key", "effect": "suspected_noop", "keys_sent": False}); handled = True
"#
    .replace("LANDED", landed);
    let rig = DriverRig::bound(&extra).await;
    let obs = rig
        .engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    let body_ref = elem_ref(&obs, 1);
    let count_reads = || {
        read_jsonl(&rig.log)
            .iter()
            .filter(|e| e["tool"] == "get_window_state")
            .count()
    };
    let reads_before = count_reads();
    let reply = rig
        .engine
        .call(
            startup_ctx_from(bound_ctx()),
            AppMethod::TypeText,
            json!({"text": "draft", "elementRef": body_ref}),
        )
        .await
        .expect("type_text");
    (reply.value, count_reads() - reads_before)
}

#[cfg(unix)]
#[tokio::test]
async fn background_menu_window_not_key_guidance_is_not_circular() {
    let extra = r#"
        if name == "invoke_menu":
            reply_err(req_id, {"effect":"refused","code":"window_not_key","next_call":{"tool":"get_window_state","arguments":{"pid":42,"window_id":7}}}, "window 7 is not key")
            handled = True
"#;
    let rig = DriverRig::bound(extra).await;
    let reply = rig
        .engine
        .call(
            bound_ctx(),
            AppMethod::InvokeMenu,
            json!({"path": ["Window", "Untitled"]}),
        )
        .await
        .expect("Tier 2 refusal");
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
        "must not advise another app.menu: {next_step}"
    );
    assert_eq!(refusal["recoveryAction"], json!("use_different_tool"));
}

/// Off macOS a pixel click needs a screenshot whose window position the driver proved.
#[cfg(unix)]
const D017_PROVEN_SCREENSHOT: &str = r#"
        if name == "get_window_state" and args.get("include_screenshot"):
            import base64, struct, zlib
            def d017_chunk(kind, data):
                return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xffffffff)
            d017_png = b"\x89PNG\r\n\x1a\n" + d017_chunk(b"IHDR", struct.pack(">IIBBBBB", 64, 64, 8, 0, 0, 0, 0)) + d017_chunk(b"IDAT", zlib.compress(b"\x00" * (65 * 64))) + d017_chunk(b"IEND", b"")
            reply_win(req_id, bounds={"x":0,"y":0,"width":64,"height":64}, snap="snap-d017", shot=True,
                img_b64=base64.b64encode(d017_png).decode("ascii"), sw=64, sh=64,
                extra_sc={"screenshot_scale": 1.0, "capture_id": "cap-d017", "window_basis": {"snapshot_id": "basis-d017", "capture_width": 64, "capture_height": 64, "pid": 42, "window_id": 7}})
            handled = True
"#;

#[cfg(unix)]
async fn d017_place_pixels(engine: &CuaAppEngine) {
    let shot = engine
        .call(ctx_at(100), AppMethod::Screenshot, json!({}))
        .await
        .expect("proven screenshot");
    assert!(shot.image.is_some());
}

#[cfg(unix)]
#[tokio::test]
async fn d017_bring_to_front_foreground_lease_promotes_modifier_click_and_clears_on_end_foreground()
{
    let extra = format!(
        "{D017_PROVEN_SCREENSHOT}{}",
        r#"
        if name == "bring_to_front":
            reply_ok(req_id, {"effect": "confirmed", "activated": True}); handled = True
        elif name in ("click", "right_click"):
            reply_ok(req_id, {"effect": "confirmed", "delivery_mode": args.get("delivery_mode")}); handled = True
"#
    );
    let rig = DriverRig::bound_full_access(&extra).await;
    d017_place_pixels(&rig.engine).await;

    let steps = [
        (
            1,
            AppMethod::Click,
            json!({"x": 20, "y": 20, "modifiers": ["cmd"]}),
        ),
        (2, AppMethod::BringToFront, json!({"settle": false})),
        (
            3,
            AppMethod::Click,
            json!({"x": 20, "y": 20, "modifiers": ["cmd"]}),
        ),
        (
            4,
            AppMethod::RightClick,
            json!({"x": 20, "y": 20, "modifiers": ["shift"]}),
        ),
        (5, AppMethod::Click, json!({"x": 20, "y": 20})),
        (6, AppMethod::EndForeground, json!({})),
        (
            7,
            AppMethod::Click,
            json!({"x": 20, "y": 20, "modifiers": ["cmd"]}),
        ),
        (8, AppMethod::BringToFront, json!({"settle": false})),
        (
            9,
            AppMethod::Click,
            json!({"x": 20, "y": 20, "modifiers": ["alt"]}),
        ),
    ];
    for (id, method, args) in steps {
        rig.engine
            .call(ctx_at(id), method, args)
            .await
            .expect("step");
    }

    let modes: Vec<(String, String)> = read_jsonl(&rig.log)
        .into_iter()
        .filter(|e| matches!(e["tool"].as_str(), Some("click" | "right_click")))
        .map(|e| {
            (
                e["tool"].as_str().unwrap().to_owned(),
                e["args"]["delivery_mode"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        modes,
        vec![
            ("click".into(), "background".into()),
            ("click".into(), "foreground".into()),
            ("right_click".into(), "foreground".into()),
            ("click".into(), "background".into()),
            ("click".into(), "background".into()),
            ("click".into(), "foreground".into()),
        ],
    );
}

#[cfg(unix)]
#[tokio::test]
async fn d017_unconfirmed_bring_to_front_never_acquires_or_retains_foreground_lease() {
    let extra = format!(
        "{D017_PROVEN_SCREENSHOT}{}",
        r#"
        if not hasattr(log_event, "_btf_seq"): log_event._btf_seq = 0
        if name == "bring_to_front":
            log_event._btf_seq += 1
            seq = log_event._btf_seq
            if seq == 1: reply_ok(req_id, {"effect": "unverifiable", "activated": True})
            elif seq == 2: reply_ok(req_id, {"effect": "confirmed"})
            elif seq == 3: reply_ok(req_id, {"effect": "confirmed", "activated": False})
            elif seq in (4, 6, 8): reply_ok(req_id, {"effect": "confirmed", "activated": True})
            elif seq == 5: reply_ok(req_id, {"effect": "unverifiable", "activated": True})
            elif seq == 7: reply_err(req_id, {"effect": "refused", "code": "window_not_key", "activated": False, "request_accepted": False}, "window not key")
            else: reply_err(req_id, {"code": "delivery_failed"}, "bring_to_front failed")
            handled = True
        elif name == "click":
            reply_ok(req_id, {"effect": "confirmed", "delivery_mode": args.get("delivery_mode")}); handled = True
"#
    );
    let rig = DriverRig::bound_full_access(&extra).await;
    d017_place_pixels(&rig.engine).await;

    for step in 1..=9 {
        let btf = rig
            .engine
            .call(
                ctx_at(step * 2 - 1),
                AppMethod::BringToFront,
                json!({"settle": false}),
            )
            .await;
        assert_eq!(btf.is_err(), step == 9, "step {step}");
        rig.engine
            .call(
                ctx_at(step * 2),
                AppMethod::Click,
                json!({"x": 20, "y": 20, "modifiers": ["cmd"]}),
            )
            .await
            .expect("click");
    }

    let modes: Vec<String> = read_jsonl(&rig.log)
        .into_iter()
        .filter(|e| e["tool"] == "click")
        .map(|e| e["args"]["delivery_mode"].as_str().unwrap().to_owned())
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
            "background"
        ],
    );
}

#[test]
fn foreground_lease_escalation_predicate_enforces_safety_invariants() {
    use crate::cua::engine::reliability::should_escalate_background_unavailable_to_foreground as escalate;

    let refusal = |code: &str, refusal_code: &str, started: bool, effect: Effect| AppReply {
        value: json!({
            "category": "refused",
            "refusal": {"recoverable": true, "effectStarted": started, "nothingSent": !started, "code": code, "refusalCode": refusal_code}
        }),
        effect,
        image: None,
    };
    let bg_refused = refusal(
        "unsupported",
        "background_unavailable",
        false,
        Effect::NotSent,
    );
    let bg: serde_json::Map<String, Value> =
        serde_json::from_value(json!({"delivery_mode": "background"})).unwrap();
    let fg: serde_json::Map<String, Value> =
        serde_json::from_value(json!({"delivery_mode": "foreground"})).unwrap();
    let empty = serde_json::Map::new();
    let send_args: serde_json::Map<String, Value> =
        serde_json::from_value(json!({"send": true})).unwrap();

    for tool in [
        "click",
        "right_click",
        "drag",
        "scroll",
        "type_text",
        "press_key",
    ] {
        assert!(
            escalate(tool, &bg, &empty, true, true, true, &bg_refused),
            "{tool}"
        );
    }
    assert!(!escalate(
        "click",
        &bg,
        &empty,
        true,
        false,
        true,
        &bg_refused
    ));
    assert!(!escalate(
        "click",
        &bg,
        &empty,
        false,
        true,
        true,
        &bg_refused
    ));
    assert!(!escalate(
        "click",
        &bg,
        &send_args,
        true,
        true,
        true,
        &bg_refused
    ));
    assert!(!escalate(
        "click",
        &fg,
        &empty,
        true,
        true,
        true,
        &bg_refused
    ));
    assert!(!escalate(
        "move_cursor",
        &bg,
        &empty,
        true,
        true,
        true,
        &bg_refused
    ));
    for listed in [true, false] {
        assert_eq!(
            escalate("set_value", &empty, &empty, true, true, listed, &bg_refused),
            listed
        );
    }
    assert!(!escalate(
        "click",
        &bg,
        &empty,
        true,
        true,
        true,
        &refusal(
            "unsupported",
            "background_unavailable",
            true,
            Effect::NotSent
        )
    ));
    assert!(!escalate(
        "click",
        &bg,
        &empty,
        true,
        true,
        true,
        &refusal(
            "unsupported",
            "background_unavailable",
            false,
            Effect::Started
        )
    ));
    assert!(!escalate(
        "click",
        &bg,
        &empty,
        true,
        true,
        true,
        &refusal("driver_refused", "window_not_key", false, Effect::NotSent)
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn bring_to_front_lease_escalates_background_unavailable_once_and_respects_all_guards() {
    let extra = format!(
        "{D017_PROVEN_SCREENSHOT}{}",
        r#"
        if name == "get_window_state" and not args.get("include_screenshot"):
            reply_win(req_id, bounds={"x":0,"y":0,"width":64,"height":64}, snap="snap-bg-escalate",
                md='- [0] AXWindow "Doc"\n  - [1] AXButton "Go"\n  - [2] AXTextArea "Editor"',
                elems=[
                    {"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{"x":0,"y":0,"w":64,"h":64}},
                    {"element_index":1,"element_token":"t1","parent_index":0,"role":"AXButton","label":"Go","actions":["AXPress"],"frame":{"x":10,"y":10,"w":20,"h":20}},
                    {"element_index":2,"element_token":"t2","parent_index":0,"role":"AXTextArea","label":"Editor","value":"","editable":True,"actions":["AXPress"],"frame":{"x":10,"y":35,"w":40,"h":20}}
                ])
            handled = True
        elif name == "bring_to_front":
            reply_ok(req_id, {"effect": "confirmed", "activated": True}); handled = True
        elif name in ("click", "right_click", "drag", "scroll", "type_text", "press_key"):
            if name == "type_text" and args.get("text") == "partial-effect":
                reply_err(req_id, {"effect":"partial","code":"background_unavailable","request_accepted":True,"possible_commit":True}, "input started")
            elif args.get("delivery_mode") == "background":
                reply_err(req_id, {"effect":"refused","code":"background_unavailable","request_accepted":False}, "window refuses background input")
            elif name == "press_key" and args.get("key") == "Escape":
                reply_err(req_id, {"effect":"refused","code":"background_unavailable","request_accepted":False}, "still unavailable")
            else:
                res_obj = {"effect": "confirmed", "delivery_mode": args.get("delivery_mode")}
                if name == "type_text": res_obj["verified"] = True
                reply_ok(req_id, res_obj)
            handled = True
"#
    );
    let rig = DriverRig::bound_full_access(&extra).await;
    d017_place_pixels(&rig.engine).await;
    let obs = rig
        .engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    let (btn_ref, editor_ref) = (elem_ref(&obs, 1), elem_ref(&obs, 2));

    // 1. Without bringToFront() lease -> Tier 2 refusal without foreground retry.
    let pre = rig
        .engine
        .call(ctx_at(1), AppMethod::Click, json!({"elementRef": btn_ref}))
        .await
        .expect("pre-lease");
    assert_eq!(
        (
            pre.effect,
            &pre.value["category"],
            &pre.value["refusal"]["refusalCode"]
        ),
        (
            Effect::NotSent,
            &json!("refused"),
            &json!("background_unavailable")
        )
    );

    // 2. Acquire foreground lease.
    rig.engine
        .call(ctx_at(2), AppMethod::BringToFront, json!({"settle": false}))
        .await
        .expect("bringToFront");

    // 3. Under active lease, all 6 methods escalate ONCE to foreground and confirm.
    for (id, method, args) in [
        (3, AppMethod::Click, json!({"elementRef": btn_ref})),
        (
            4,
            AppMethod::Click,
            json!({"elementRef": btn_ref, "count": 2}),
        ),
        (5, AppMethod::RightClick, json!({"elementRef": btn_ref})),
        (
            6,
            AppMethod::Drag,
            json!({"fromElementRef": btn_ref, "toElementRef": editor_ref}),
        ),
        (
            7,
            AppMethod::Scroll,
            json!({"elementRef": editor_ref, "direction": "down", "amount": 3}),
        ),
        (
            8,
            AppMethod::TypeText,
            json!({"text": "hello", "elementRef": editor_ref}),
        ),
    ] {
        let ok = rig
            .engine
            .call(ctx_at(id), method, args)
            .await
            .expect("escalated");
        assert_eq!(ok.value["category"], "confirmed", "step {id}");
    }

    // 3b. Persistent refusal stops after 1 foreground retry; 4. send:true never escalates.
    for (id, method, args) in [
        (9, AppMethod::PressKey, json!({"key": "Escape"})),
        (
            10,
            AppMethod::Click,
            json!({"elementRef": btn_ref, "send": true}),
        ),
    ] {
        let r = rig
            .engine
            .call(ctx_at(id), method, args)
            .await
            .expect("refused");
        assert_eq!(
            (r.effect, &r.value["category"]),
            (Effect::NotSent, &json!("refused"))
        );
    }

    // 5. effect_started / possible_commit fails closed without retry.
    let partial_err = rig
        .engine
        .call(
            ctx_at(11),
            AppMethod::TypeText,
            json!({"text": "partial-effect", "elementRef": editor_ref}),
        )
        .await
        .expect_err("partial");
    assert_eq!(partial_err.effect(), Effect::Unknown);

    // 6. After endForeground(), lease is gone and background_unavailable does not escalate.
    rig.engine
        .call(ctx_at(12), AppMethod::EndForeground, json!({}))
        .await
        .expect("endForeground");
    let post = rig
        .engine
        .call(ctx_at(13), AppMethod::Click, json!({"elementRef": btn_ref}))
        .await
        .expect("post-end");
    assert_eq!(
        (post.effect, &post.value["category"]),
        (Effect::NotSent, &json!("refused"))
    );

    let logged: Vec<(String, String)> = read_jsonl(&rig.log)
        .into_iter()
        .filter(|e| {
            matches!(
                e["tool"].as_str(),
                Some("click" | "right_click" | "drag" | "scroll" | "type_text" | "press_key")
            )
        })
        .map(|e| {
            (
                e["tool"].as_str().unwrap().to_owned(),
                e["args"]["delivery_mode"].as_str().unwrap_or("").to_owned(),
            )
        })
        .collect();
    assert_eq!(
        logged,
        vec![
            ("click".into(), "background".into()),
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
            ("press_key".into(), "background".into()),
            ("press_key".into(), "foreground".into()),
            ("click".into(), "background".into()),
            ("type_text".into(), "background".into()),
            ("click".into(), "background".into()),
        ],
    );
}
