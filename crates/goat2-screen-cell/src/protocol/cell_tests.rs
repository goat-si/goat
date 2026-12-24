#[test]
fn partial_results_reset_per_cell_and_emit_journal_with_error_receipts() {
    let mut engine = Engine::new(0).unwrap();
    let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();

    // Cell 1: open tab, observe (recorded in __screenResults), then throw in guest code.
    let tab_ref = json!({
        "kind": "tab",
        "environmentId": "env",
        "runId": "r1",
        "turnId": "t1",
        "id": "target-1",
        "generation": 1
    });
    let replies_c1 = format!(
        "{}\n{}\n",
        json!({"t":"reply","cellId":"c1","callId":1,"result":{"v":{"targetRef":tab_ref}}}),
        json!({"t":"reply","cellId":"c1","callId":2,"result":{"v":{"targetRef":tab_ref,"observationId":"obs1","mode":"full","indexedText":"[1] button \"Go\"","elements":[{"index":1,"role":"button","name":"Go","ref":{"targetId":"target-1","observationId":"obs1","backendNodeId":1}}]}}}),
    );
    let mut input1 = Input::from_bytes(replies_c1.into_bytes());
    let frame1 = json!({
        "runId": "r1",
        "turnId": "t1",
        "cellId": "c1",
        "code": "const t = await screen.openTab({url:'http://localhost:3000'}); await t.observe(); throw new Error('guest boom');",
        "deadlineMs": now_ms() + 5000
    });
    let out1 = evaluate(
        &mut engine,
        &mut input1,
        &frame1,
        limits.clone(),
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(out1["status"], "failed", "{out1}");
    let partial1 = out1["partial"]
        .as_array()
        .expect("partial emitted on failure");
    assert_eq!(partial1.len(), 1, "{out1}");
    assert_eq!(partial1[0]["call"], "observe");
    let journal1 = out1["journal"].as_array().expect("journal emitted");
    assert_eq!(journal1.len(), 2, "{out1}");
    assert_eq!(
        journal1[0],
        json!({"callId": 1, "method": "open_tab", "ok": true})
    );
    assert_eq!(
        journal1[1],
        json!({"callId": 2, "method": "observe", "ok": true})
    );

    // Cell 2: succeeds cleanly — partial is NOT emitted and prior __screenResults are cleared.
    let mut input2 = Input::empty();
    let frame2 = json!({
        "runId": "r1",
        "turnId": "t1",
        "cellId": "c2",
        "code": "return 'ok';",
        "deadlineMs": now_ms() + 5000
    });
    let out2 = evaluate(
        &mut engine,
        &mut input2,
        &frame2,
        limits.clone(),
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(out2["status"], "completed", "{out2}");
    assert!(out2.get("partial").is_none(), "{out2}");
    assert!(out2.get("journal").is_none(), "{out2}");

    // Cell 3: fails with no calls — confirms __screenResults from cell 1 did NOT leak.
    let mut input3 = Input::empty();
    let frame3 = json!({
        "runId": "r1",
        "turnId": "t1",
        "cellId": "c3",
        "code": "throw new Error('fresh failure');",
        "deadlineMs": now_ms() + 5000
    });
    let out3 = evaluate(
        &mut engine,
        &mut input3,
        &frame3,
        limits.clone(),
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(out3["status"], "failed", "{out3}");
    assert!(
        out3.get("partial").is_none(),
        "stale __screenResults leaked: {out3}"
    );

    // Cell 4: host error with effectStarted: true is recorded in journal with errorCode + mayHaveLanded.
    let replies_c4 = format!(
        "{}\n",
        json!({"t":"reply","cellId":"c4","callId":3,"error":{"code":"unknown_outcome","message":"may have landed","effectStarted":true,"safety":{"possibleCommit":true}}}),
    );
    let mut input4 = Input::from_bytes(replies_c4.into_bytes());
    let frame4 = json!({
        "runId": "r1",
        "turnId": "t1",
        "cellId": "c4",
        "code": "await screen.listTabs();",
        "deadlineMs": now_ms() + 5000
    });
    let out4 = evaluate(
        &mut engine,
        &mut input4,
        &frame4,
        limits,
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(out4["status"], "failed", "{out4}");
    assert_eq!(out4["hostErrorsMayHaveLanded"], true, "{out4}");
    assert_eq!(
        out4["journal"],
        json!([{"callId": 3, "method": "list_tabs", "ok": false, "errorCode": "unknown_outcome", "mayHaveLanded": true}]),
        "{out4}"
    );
}

#[test]
fn aborted_cell_preserves_partial_receipts_and_poisoned() {
    let mut engine = Engine::new(0).unwrap();
    let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
    let tab_ref = json!({
        "kind": "tab",
        "environmentId": "env",
        "runId": "r1",
        "turnId": "t1",
        "id": "target-1",
        "generation": 1
    });
    let replies = format!(
        "{}\n{}\n{}\n",
        json!({"t":"reply","cellId":"c-abort","callId":1,"result":{"v":{"targetRef":tab_ref}}}),
        json!({"t":"reply","cellId":"c-abort","callId":2,"result":{"v":{"targetRef":tab_ref,"observationId":"obs1","mode":"full","indexedText":"[1] button \"Go\"","elements":[{"index":1,"role":"button","name":"Go","ref":{"targetId":"target-1","observationId":"obs1","backendNodeId":1}}]}}}),
        json!({"t":"abort","cellId":"c-abort","callId":3,"reason":"needs_human"}),
    );
    let mut input = Input::from_bytes(replies.into_bytes());
    let frame = json!({
        "runId": "r1",
        "turnId": "t1",
        "cellId": "c-abort",
        "code": "const t = await screen.openTab({url:'http://localhost:3000'}); await t.observe(); await t.click('#go'); return 'never';",
        "deadlineMs": now_ms() + 5000
    });
    let out = evaluate(
        &mut engine,
        &mut input,
        &frame,
        limits,
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(out["status"], "aborted", "{out}");
    assert_eq!(out["poisoned"], true, "{out}");
    assert_eq!(out["abortReason"], "needs_human", "{out}");
    assert_eq!(out["abortCallId"], 3, "{out}");
    assert!(engine.aborted.get(), "aborted flag must remain restored");
    let partial = out["partial"]
        .as_array()
        .expect("aborted cell must preserve partial receipts");
    assert_eq!(partial.len(), 1, "{out}");
    assert_eq!(partial[0]["call"], "observe");
    assert_eq!(
        out["journal"],
        json!([
            {"callId": 1, "method": "open_tab", "ok": true},
            {"callId": 2, "method": "observe", "ok": true}
        ]),
        "{out}"
    );
}

#[test]
fn sleep_resolves_within_budget_clamps_to_deadline_and_rejects_invalid_args() {
    let mut engine = Engine::new(0).unwrap();
    let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
    let mut input = Input::empty();

    // discipline-allow: test-fixed-sleep moved unchanged from protocol.rs; guest sleep() under test
    // 1. Bounded sleep resolves cleanly via both global sleep() and screen.sleep().
    let frame = json!({
        "runId": "r1",
        "turnId": "t1",
        "cellId": "c-sleep-ok",
        // discipline-allow: test-fixed-sleep moved unchanged from protocol.rs; guest sleep() under test
        "code": "await sleep(10); await screen.sleep(5); return { slept: true };",
        "deadlineMs": now_ms() + 2000
    });
    let out = evaluate(
        &mut engine,
        &mut input,
        &frame,
        limits.clone(),
        Instant::now() + Duration::from_secs(2),
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], json!({"slept": true}), "{out}");

    // 2. Sleep longer than remaining cell deadline clamps cleanly within the cell budget.
    let started = Instant::now();
    let clamp_frame = json!({
        "runId": "r1",
        "turnId": "t1",
        "cellId": "c-sleep-clamp",
        // discipline-allow: test-fixed-sleep moved unchanged from protocol.rs; guest sleep() under test
        "code": "await sleep(30000); return 'clamped';",
        "deadlineMs": now_ms() + 150
    });
    let out_clamp = evaluate(
        &mut engine,
        &mut input,
        &clamp_frame,
        limits.clone(),
        started + Duration::from_millis(150),
    );
    assert_eq!(out_clamp["status"], "completed", "{out_clamp}");
    assert_eq!(out_clamp["value"], json!("clamped"), "{out_clamp}");
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "clamped sleep must finish well within remaining cell deadline"
    );

    // 3. Invalid arguments (negative, NaN, non-number) fail closed with invalid_argument.
    let bad_frame = json!({
        "runId": "r1",
        "turnId": "t1",
        "cellId": "c-sleep-bad",
        // discipline-allow: test-fixed-sleep moved unchanged from protocol.rs; guest sleep() under test
        "code": "const codes = []; for (const arg of [-1, Number.NaN, '10']) { try { await sleep(arg); } catch (e) { codes.push(e.code); } } return codes;",
        "deadlineMs": now_ms() + 2000
    });
    let out_bad = evaluate(
        &mut engine,
        &mut input,
        &bad_frame,
        limits,
        Instant::now() + Duration::from_secs(2),
    );
    assert_eq!(out_bad["status"], "completed", "{out_bad}");
    assert_eq!(
        out_bad["value"],
        json!(["invalid_argument", "invalid_argument", "invalid_argument"]),
        "{out_bad}"
    );
    assert!(engine.bridge.borrow().timers.is_empty());
}

#[test]
fn host_abort_wakes_active_sleep_immediately_and_clears_timers() {
    let mut engine = Engine::new(0).unwrap();
    let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
    let abort_frame = format!(
        "{}\n",
        json!({"t": "abort", "cellId": "c-sleep-abort", "reason": "user_stopped"})
    );
    let mut input = Input::from_bytes(abort_frame.into_bytes());
    let frame = json!({
        "runId": "r1",
        "turnId": "t1",
        "cellId": "c-sleep-abort",
        // discipline-allow: test-fixed-sleep moved unchanged from protocol.rs; guest sleep() under test
        "code": "await sleep(30000); return 'never';",
        "deadlineMs": now_ms() + 30000
    });
    let started = Instant::now();
    let out = evaluate(
        &mut engine,
        &mut input,
        &frame,
        limits,
        started + Duration::from_secs(30),
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "host abort must wake active sleep immediately, took {:?}",
        started.elapsed()
    );
    assert_eq!(out["status"], "aborted", "{out}");
    assert_eq!(out["poisoned"], true, "{out}");
    assert_eq!(out["abortReason"], "user_stopped", "{out}");
    assert!(engine.bridge.borrow().timers.is_empty());
}

#[test]
fn bd_210_screen_tab_accepts_list_tabs_entry_and_rejects_unknown_keys() {
    let mut engine = Engine::new(0).unwrap();
    let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
    let tab_ref = json!({
        "kind": "tab",
        "environmentId": "env",
        "runId": "r1",
        "turnId": "t1",
        "id": "popup-daum-1",
        "generation": 1
    });
    let replies = format!(
        "{}\n{}\n",
        json!({"t":"reply","cellId":"c-popup","callId":1,"result":{"v":{"tabs":[{
            "tabId":"popup-daum-1",
            "url":"https://postcode.map.daum.net/search",
            "title":"Daum Postcode",
            "loading":false,
            "canGoBack":false,
            "canGoForward":false,
            "controller":"agent",
            "navPhase":"loaded",
            "surfaceGeneration":1,
            "kept":false,
            "isPopup":true,
            "openerTabId":"opener-1",
            "adopted":false,
            "hidden":true
        }]}}}),
        json!({"t":"reply","cellId":"c-popup","callId":2,"result":{"v":{"targetRef":tab_ref,"url":"https://postcode.map.daum.net/search","title":"Daum Postcode"}}}),
    );
    let mut input = Input::from_bytes(replies.into_bytes());
    let frame = json!({
        "runId": "r1",
        "turnId": "t1",
        "cellId": "c-popup",
        "code": "const { tabs } = await screen.listTabs(); const popup = tabs.find(t => t.isPopup); const tab = await screen.tab(popup); let bogusCode = null; try { await screen.tab({ tabId: 'x', bogusKey: 1 }); } catch (e) { bogusCode = e.code; } return { bound: Boolean(tab), bogusCode };",
        "deadlineMs": now_ms() + 5000
    });
    let out = evaluate(
        &mut engine,
        &mut input,
        &frame,
        limits,
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!({"bound": true, "bogusCode": "invalid_argument"}),
        "{out}"
    );
}

#[test]
fn screen_tab_takes_an_entry_of_every_engine_by_its_tab_id() {
    let mut engine = Engine::new(0).unwrap();
    let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
    let entries = json!([
        {"tabId": "desk", "url": "https://a.example/", "title": "A", "owner": "agent", "openedBy": "person",
         "engine": "builtin", "backend": "desktop"},
        {"tabId": "mine", "origin": "https://b.example", "title": "B", "owner": "unclaimed",
         "engine": "builtin", "backend": "desktop"},
        {"tabId": "chrome:p:7", "externalTabId": 7, "origin": "https://c.example", "isActive": true, "pinned": false,
         "windowMinimized": false, "agentOwned": true, "engine": "chrome", "profile": "Work"},
        {"tabId": "aside-1", "engine": "aside"}
    ]);
    let tab_ref = json!({"kind": "tab", "environmentId": "env", "runId": "r1", "turnId": "t1", "id": "x", "generation": 1});
    let mut replies = json!({"t":"reply","cellId":"c-list","callId":1,"result":{"v":{"tabs":entries}}}).to_string();
    for call in 2..=5 {
        replies.push('\n');
        replies.push_str(&json!({"t":"reply","cellId":"c-list","callId":call,"result":{"v":{"targetRef":tab_ref,"url":"https://a.example/","title":"A"}}}).to_string());
    }
    replies.push('\n');
    let mut input = Input::from_bytes(replies.into_bytes());
    let frame = json!({
        "runId": "r1", "turnId": "t1", "cellId": "c-list",
        "code": "const { tabs } = await screen.listTabs(); let bound = 0; for (const entry of tabs) if (await screen.tab(entry)) bound += 1; let withoutId = null; try { await screen.tab({ url: 'https://a.example/', engine: 'chrome' }); } catch (e) { withoutId = e.code; } return { bound, withoutId };",
        "deadlineMs": now_ms() + 5000
    });
    let out = evaluate(
        &mut engine,
        &mut input,
        &frame,
        limits,
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!({"bound": 4, "withoutId": "invalid_argument"}),
        "{out}"
    );
}

#[test]
fn screen_phone_surface_is_frozen_updates_generation_and_rejects_copied_handles() {
    let mut engine = Engine::new(0).unwrap();
    let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
    let phone_ref_g1 = json!({
        "kind": "phone",
        "environmentId": "env",
        "runId": "r1",
        "turnId": "t1",
        "id": "phone-1",
        "generation": 1
    });
    let phone_ref_g2 = json!({
        "kind": "phone",
        "environmentId": "env",
        "runId": "r1",
        "turnId": "t1",
        "id": "phone-1",
        "generation": 2
    });
    let replies = format!(
        "{}\n{}\n{}\n",
        json!({"t":"reply","cellId":"c-phone","callId":1,"result":{"v":{"deviceId":"mock-ios-01","targetRef":phone_ref_g1}}}),
        json!({"t":"reply","cellId":"c-phone","callId":2,"result":{"v":{"deviceId":"mock-ios-01","snapshotId":"snap-1","targetRef":phone_ref_g2,"elements":[{"elementRef":{"snapshotId":"snap-1","refId":"@e1"},"role":"button","label":"Continue"}]}}}),
        json!({"t":"reply","cellId":"c-phone","callId":3,"result":{"v":{"verdict":"confirmed","refId":"@e1"}}}),
    );
    let mut input = Input::from_bytes(replies.into_bytes());
    let frame = json!({
        "runId": "r1",
        "turnId": "t1",
        "cellId": "c-phone",
        "code": r#"
            const phone = await screen.phone('mock-ios-01');
            const frozen = Object.isFrozen(phone);
            const genBefore = phone.generation;
            const obs = await phone.observe();
            const genAfter = phone.generation;
            const realHandle = obs.ref(1);
            const copiedHandle = { ...realHandle };
            let copyErr = null;
            try { await phone.tap(copiedHandle); } catch (e) { copyErr = { code: e.code, nothingSent: e.nothingSent }; }
            let forgedRefErr = null;
            try { await screen.phone_tap({ targetRef: { ...phone.targetRef }, ref: '@e1' }); } catch (e) { forgedRefErr = { code: e.code, nothingSent: e.nothingSent }; }
            const tapRes = await phone.tap(realHandle);
            return { frozen, kind: phone.kind, deviceId: phone.deviceId, genBefore, genAfter, copyErr, forgedRefErr, tapRes };
        "#,
        "deadlineMs": now_ms() + 5000
    });
    let out = evaluate(
        &mut engine,
        &mut input,
        &frame,
        limits,
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!({
            "frozen": true,
            "kind": "phone",
            "deviceId": "mock-ios-01",
            "genBefore": 1,
            "genAfter": 2,
            "copyErr": { "code": "stale_reference", "nothingSent": true },
            "forgedRefErr": { "code": "stale_reference", "nothingSent": true },
            "tapRes": { "verdict": "confirmed", "refId": "@e1" }
        }),
        "{out}"
    );
}

#[test]
fn screen_phone_unknown_effect_triggers_taint_abort_piercing_try_catch() {
    let mut engine = Engine::new(0).unwrap();
    let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
    let phone_ref = json!({
        "kind": "phone",
        "environmentId": "env",
        "runId": "r1",
        "turnId": "t1",
        "id": "phone-1",
        "generation": 1
    });
    let replies = format!(
        "{}\n{}\n",
        json!({"t":"reply","cellId":"c-phone-taint","callId":1,"result":{"v":{"deviceId":"mock-ios-01","targetRef":phone_ref}}}),
        json!({"t":"reply","cellId":"c-phone-taint","callId":2,"error":{"code":"unknown_outcome","message":"wire dropped","effectStarted":true,"safety":{"possibleCommit":true}}}),
    );
    let mut input = Input::from_bytes(replies.into_bytes());
    let frame = json!({
        "runId": "r1",
        "turnId": "t1",
        "cellId": "c-phone-taint",
        "code": r#"
            const phone = await screen.phone();
            let caught = false;
            try {
                await phone.tap('@e1');
            } catch (e) {
                caught = true;
            }
            return { caught };
        "#,
        "deadlineMs": now_ms() + 5000
    });
    let out = evaluate(
        &mut engine,
        &mut input,
        &frame,
        limits,
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(out["status"], "aborted", "{out}");
    assert_eq!(out["abortReason"], "taint_abort", "{out}");
    assert_eq!(out["abortCallId"], 2, "{out}");
    assert_eq!(out["poisoned"], true, "{out}");
    assert_eq!(out["hostErrorsMayHaveLanded"], true, "{out}");
    assert!(
        out.get("value").is_none(),
        "guest catch must not return: {out}"
    );
}

#[test]
fn screen_phone_claim_control_rejects_any_arguments_including_preempt_and_owner() {
    let mut engine = Engine::new(0).unwrap();
    let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
    let phone_ref = json!({
        "kind": "phone",
        "environmentId": "env",
        "runId": "r1",
        "turnId": "t1",
        "id": "phone-1",
        "generation": 1
    });
    let replies = format!(
        "{}\n{}\n",
        json!({"t":"reply","cellId":"c-phone-claim","callId":1,"result":{"v":{"deviceId":"mock-ios-01","targetRef":phone_ref}}}),
        json!({"t":"reply","cellId":"c-phone-claim","callId":2,"result":{"v":{"deviceId":"mock-ios-01","owner":"screen-cell:t1","controlEpoch":2}}}),
    );
    let mut input = Input::from_bytes(replies.into_bytes());
    let frame = json!({
        "runId": "r1",
        "turnId": "t1",
        "cellId": "c-phone-claim",
        "code": r#"
            const phone = await screen.phone();
            let preemptErr = null;
            try { await phone.claimControl({ preempt: true }); }
            catch (e) { preemptErr = { code: e.code, nothingSent: e.nothingSent }; }
            let ownerErr = null;
            try { await phone.claimControl({ owner: 'spoof' }); }
            catch (e) { ownerErr = { code: e.code, nothingSent: e.nothingSent }; }
            let emptyObjErr = null;
            try { await phone.claimControl({}); }
            catch (e) { emptyObjErr = { code: e.code, nothingSent: e.nothingSent }; }
            let extraArgErr = null;
            try { await phone.claimControl(undefined, { preempt: true }); }
            catch (e) { extraArgErr = { code: e.code, nothingSent: e.nothingSent }; }
            const lease = await phone.claimControl();
            return { preemptErr, ownerErr, emptyObjErr, extraArgErr, epoch: lease.controlEpoch };
        "#,
        "deadlineMs": now_ms() + 5000
    });
    let out = evaluate(
        &mut engine,
        &mut input,
        &frame,
        limits,
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!({
            "preemptErr": { "code": "invalid_argument", "nothingSent": true },
            "ownerErr": { "code": "invalid_argument", "nothingSent": true },
            "emptyObjErr": { "code": "invalid_argument", "nothingSent": true },
            "extraArgErr": { "code": "invalid_argument", "nothingSent": true },
            "epoch": 2,
        }),
        "{out}"
    );
}

#[test]
fn screen_phone_tap_and_type_accept_element_ref_and_estop_supports_all_option() {
    let mut engine = Engine::new(0).unwrap();
    let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
    let phone_ref = json!({
        "kind": "phone",
        "environmentId": "env",
        "runId": "r1",
        "turnId": "t1",
        "id": "phone-1",
        "generation": 1
    });
    let replies = format!(
        "{}\n{}\n{}\n{}\n{}\n{}\n",
        json!({"t":"reply","cellId":"c-dx","callId":1,"result":{"v":{"deviceId":"sim-1","targetRef":phone_ref}}}),
        json!({"t":"reply","cellId":"c-dx","callId":2,"result":{"v":{"deviceId":"sim-1","snapshotId":"snap-1","elements":[{"elementRef":{"snapshotId":"snap-1","refId":"@e6"},"role":"button","label":"General"}]}}}),
        json!({"t":"reply","cellId":"c-dx","callId":3,"result":{"v":{"verdict":"confirmed","refId":"@e6"}}}),
        json!({"t":"reply","cellId":"c-dx","callId":4,"result":{"v":{"verdict":"confirmed","refId":"@e6","textLength":5}}}),
        json!({"t":"reply","cellId":"c-dx","callId":5,"result":{"v":{"stoppedDevices":1,"scope":"device","privacyCurtainActive":true}}}),
        json!({"t":"reply","cellId":"c-dx","callId":6,"result":{"v":{"stoppedDevices":2,"privacyCurtainActive":true}}}),
    );
    let mut input = Input::from_bytes(replies.into_bytes());
    let frame = json!({
        "runId": "r1",
        "turnId": "t1",
        "cellId": "c-dx",
        "code": r#"
            const phone = await screen.phone('sim-1');
            const obs = await phone.observe();
            const el = obs.elements[0];
            const tapElRef = await phone.tap(el.elementRef);
            const typeElRef = await phone.type(el.elementRef, 'hello');
            let conflictErr = null;
            try { await phone.tap({ ref: '@e1', refId: '@e6' }); }
            catch (e) { conflictErr = { code: e.code, nothingSent: e.nothingSent }; }
            const estopDev = await phone.emergencyStop();
            const estopAll = await phone.emergencyStop({ all: true });
            return { tapElRef, typeElRef, conflictErr, estopDev, estopAll };
        "#,
        "deadlineMs": now_ms() + 5000
    });
    let out = evaluate(
        &mut engine,
        &mut input,
        &frame,
        limits,
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"]["tapElRef"]["refId"], json!("@e6"));
    assert_eq!(out["value"]["typeElRef"]["refId"], json!("@e6"));
    assert_eq!(
        out["value"]["conflictErr"],
        json!({ "code": "invalid_argument", "nothingSent": true })
    );
    assert_eq!(out["value"]["estopDev"]["stoppedDevices"], json!(1));
    assert_eq!(out["value"]["estopAll"]["stoppedDevices"], json!(2));
}

#[test]
fn screen_phone_wait_press_key_and_release_hid_send_their_wire_methods_and_check_args() {
    let mut engine = Engine::new(0).unwrap();
    let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
    let phone_ref = json!({
        "kind": "phone",
        "environmentId": "env",
        "runId": "r1",
        "turnId": "t1",
        "id": "phone-1",
        "generation": 1
    });
    let mut replies = String::new();
    replies.push_str(&format!("{}\n", json!({"t":"reply","cellId":"c-pw","callId":1,"result":{"v":{"deviceId":"sim-1","targetRef":phone_ref}}})));
    for call_id in 2..=6 {
        replies.push_str(&format!(
            "{}\n",
            json!({"t":"reply","cellId":"c-pw","callId":call_id,"result":{"v":{"ok":true}}})
        ));
    }
    let mut input = Input::from_bytes(replies.into_bytes());
    let frame = json!({
        "runId": "r1",
        "turnId": "t1",
        "cellId": "c-pw",
        "code": r#"
            const phone = await screen.phone('sim-1');
            const bad = [];
            for (const call of [
                () => phone.waitFor(''),
                () => phone.waitFor('ok', { timeoutMs: 0 }),
                () => phone.waitGone('ok', { timeoutMs: 60001 }),
                () => phone.waitGone('ok', { retries: 2 }),
                () => phone.waitStable({ stableMs: 10 }),
                () => phone.pressKey(''),
                () => phone.pressKey('enter', 'extra'),
                () => phone.releaseHid({ all: true }),
            ]) {
                try { await call(); bad.push('accepted'); }
                catch (e) { bad.push(e.code + ':' + e.nothingSent); }
            }
            await phone.waitFor('Continue', { timeoutMs: 2000 });
            await phone.waitGone('Loading');
            await phone.waitStable({ stableMs: 100, timeoutMs: 1000 });
            await phone.pressKey('enter');
            await phone.releaseHid();
            throw new Error(JSON.stringify({ bad, caps: phone.capabilities }));
        "#,
        "deadlineMs": now_ms() + 5000
    });
    let out = evaluate(
        &mut engine,
        &mut input,
        &frame,
        limits,
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(out["status"], "failed", "{out}");
    let methods: Vec<&str> = out["journal"]
        .as_array()
        .expect("journal")
        .iter()
        .filter_map(|entry| entry["method"].as_str())
        .collect();
    assert_eq!(
        methods,
        vec![
            "phone_bind",
            "phone_wait_for",
            "phone_wait_gone",
            "phone_wait_stable",
            "phone_press_key",
            "phone_release_hid"
        ],
        "{out}"
    );
    let text = out.to_string();
    assert_eq!(text.matches("invalid_argument:true").count(), 8, "{out}");
    assert!(!text.contains("accepted"), "{out}");
    for cap in [
        "pressKey",
        "waitFor",
        "waitGone",
        "waitStable",
        "releaseHid",
    ] {
        assert!(text.contains(cap), "capabilities lists {cap}: {out}");
    }
}

#[test]
fn screen_phone_wait_auth_sends_its_wire_method_and_checks_args() {
    let mut engine = Engine::new(0).unwrap();
    let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
    let phone_ref = json!({
        "kind": "phone",
        "environmentId": "env",
        "runId": "r1",
        "turnId": "t1",
        "id": "phone-1",
        "generation": 1
    });
    let replies = [
        json!({"t":"reply","cellId":"c-wa","callId":1,"result":{"v":{"deviceId":"sim-1","targetRef":phone_ref}}}),
        json!({"t":"reply","cellId":"c-wa","callId":2,"result":{"v":{"authenticated":true}}}),
    ]
    .iter()
    .map(|reply| format!("{reply}\n"))
    .collect::<String>();
    let mut input = Input::from_bytes(replies.into_bytes());
    let frame = json!({
        "runId": "r1",
        "turnId": "t1",
        "cellId": "c-wa",
        "code": r#"
            const phone = await screen.phone('sim-1');
            const bad = [];
            for (const call of [
                () => phone.waitAuth(),
                () => phone.waitAuth('   '),
                () => phone.waitAuth('line\nbreak'),
                () => phone.waitAuth('x'.repeat(201)),
                () => phone.waitAuth('Unlock', { timeoutMs: 999 }),
                () => phone.waitAuth('Unlock', { timeoutMs: 120001 }),
                () => phone.waitAuth('Unlock', { resumeToken: 'wrt_x' }),
            ]) {
                try { await call(); bad.push('accepted'); }
                catch (e) { bad.push(e.code + ':' + e.nothingSent); }
            }
            const done = await phone.waitAuth(' Unlock with Face ID ', { timeoutMs: 30000 });
            return { bad, done, caps: phone.capabilities };
        "#,
        "deadlineMs": now_ms() + 5000
    });
    let out = evaluate(
        &mut engine,
        &mut input,
        &frame,
        limits,
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(out["status"], "completed", "{out}");
    let methods: Vec<&str> = out["journal"]
        .as_array()
        .expect("journal")
        .iter()
        .filter_map(|entry| entry["method"].as_str())
        .collect();
    assert_eq!(methods, vec!["phone_bind", "phone_wait_auth"], "{out}");
    assert_eq!(
        out["value"]["bad"],
        json!(vec!["invalid_argument:true"; 7]),
        "{out}"
    );
    assert_eq!(out["value"]["done"]["authenticated"], json!(true));
    assert!(
        out["value"]["caps"]
            .as_array()
            .is_some_and(|caps| caps.contains(&json!("waitAuth"))),
        "{out}"
    );
}

#[test]
fn screen_emit_image_accepts_phone_observe_batch_and_explains_withheld_screenshots() {
    let mut engine = Engine::new(0).unwrap();
    let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
    let phone_ref_g1 = json!({
        "kind": "phone",
        "environmentId": "env",
        "runId": "r1",
        "turnId": "t1",
        "id": "phone-1",
        "generation": 1
    });
    let phone_ref_g2 = json!({
        "kind": "phone",
        "environmentId": "env",
        "runId": "r1",
        "turnId": "t1",
        "id": "phone-1",
        "generation": 2
    });
    let phone_ref_g3 = json!({
        "kind": "phone",
        "environmentId": "env",
        "runId": "r1",
        "turnId": "t1",
        "id": "phone-1",
        "generation": 3
    });
    let replies = [
        json!({"t":"reply","cellId":"c-emit-phone","callId":1,"result":{"v":{"deviceId":"00008130-IOS273","targetRef":phone_ref_g1}}}),
        // Full realistic phone_observe reply with screenshot attached.
        json!({"t":"reply","cellId":"c-emit-phone","callId":2,"result":{"v":{
            "deviceId":"00008130-IOS273",
            "snapshotId":"snap-obs-1",
            "locked":false,
            "secureScreenDetected":false,
            "privacyCurtainActive":false,
            "foregroundBundle":"si.goat.goat2.native",
            "imageRef":"img_phone_obs_1",
            "imageIncluded":true,
            "mimeType":"image/png",
            "targetRef":phone_ref_g2,
            "elements":[
                {"elementRef":{"snapshotId":"snap-obs-1","refId":"@e1"},"role":"button","label":"Continue","bounds":{"x":16,"y":700,"width":398,"height":48},"enabled":true,"isSecure":false}
            ]
        }}}),
        // phone.batch reply containing an observe step whose imageRef lives under step.value.imageRef.
        json!({"t":"reply","cellId":"c-emit-phone","callId":3,"result":{"v":{
            "halted":false,
            "completedSteps":1,
            "totalSteps":1,
            "finalVerdict":"confirmed",
            "steps":[
                {
                    "stepIndex":0,
                    "method":"observe",
                    "verdict":"confirmed",
                    "effect":"not_sent",
                    "value":{
                        "snapshotId":"snap-batch-1",
                        "imageRef":"img_batch_step_1",
                        "imageIncluded":true,
                        "mimeType":"image/png",
                        "elements":[]
                    }
                }
            ]
        }}}),
        // phone_observe reply whose screenshot was withheld (imageIncluded: false).
        json!({"t":"reply","cellId":"c-emit-phone","callId":4,"result":{"v":{
            "deviceId":"00008130-IOS273",
            "snapshotId":"snap-obs-2",
            "locked":false,
            "secureScreenDetected":false,
            "privacyCurtainActive":true,
            "contextMismatch":true,
            "contextMismatchReason":"foreground_app_changed",
            "imageIncluded":false,
            "targetRef":phone_ref_g3,
            "elements":[]
        }}}),
    ]
    .iter()
    .map(|reply| format!("{reply}\n"))
    .collect::<String>();
    let mut input = Input::from_bytes(replies.into_bytes());
    let frame = json!({
        "runId": "r1",
        "turnId": "t1",
        "cellId": "c-emit-phone",
        "code": r#"
            const phone = await screen.phone();
            const obs = await phone.observe({ screenshot: true });
            screen.emitImage(obs);
            const batch = await phone.batch([{ method: 'observe', args: { screenshot: true } }]);
            screen.emitImage(batch.steps[0]);
            screen.emitImage({ screenshot: { imageRef: 'img_nested_screenshot' } });
            screen.emitImage({ media: { imageRef: 'img_nested_media' } });
            screen.emitImage({ image_ref: 'img_snake_ref' });
            const withheld = await phone.observe({ screenshot: true });
            let withheldErr = null;
            try {
                screen.emitImage(withheld);
            } catch (e) {
                withheldErr = { code: e.code, message: e.message, nothingSent: e.nothingSent };
            }
            return { obsRef: obs.imageRef, withheldErr };
        "#,
        "deadlineMs": now_ms() + 5000
    });
    let out = evaluate(
        &mut engine,
        &mut input,
        &frame,
        limits,
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["emittedImageRefs"],
        json!([
            "img_phone_obs_1",
            "img_batch_step_1",
            "img_nested_screenshot",
            "img_nested_media",
            "img_snake_ref"
        ]),
        "{out}"
    );
    let withheld_err = &out["value"]["withheldErr"];
    assert_eq!(withheld_err["code"], json!("invalid_argument"), "{out}");
    assert_eq!(withheld_err["nothingSent"], json!(true), "{out}");
    let msg = withheld_err["message"].as_str().unwrap_or_default();
    assert!(
        msg.contains("withheld") && msg.contains("privacyCurtainActive") && msg.contains("contextMismatch"),
        "expected withheld screenshot diagnostic mentioning privacyCurtainActive/contextMismatch, got: {msg}"
    );
}

#[test]
fn withheld_screenshot_diagnostic_names_flag_secure_windows() {
    let mut engine = Engine::new(0).unwrap();
    let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
    let frame = json!({
        "runId": "r1",
        "turnId": "t1",
        "cellId": "c-withheld",
        "code": r#"
            const explain = (fields) => {
                try {
                    screen.emitImage({ imageIncluded: false, privacyCurtainActive: false,
                        secureScreenDetected: false, locked: false, ...fields });
                } catch (e) {
                    return { code: e.code, message: e.message, nothingSent: e.nothingSent };
                }
                return null;
            };
            return {
                window: explain({ flagSecureWindow: true, flagSecureAllowedByHost: true }),
                windowOnly: explain({ flagSecureWindow: true }),
                allowedOnly: explain({ flagSecureAllowedByHost: true }),
                unreadable: explain({ securityMetadataUnavailable: true }),
                none: explain({ flagSecureWindow: 'true' }),
            };
        "#,
        "deadlineMs": now_ms() + 5000
    });
    let out = evaluate(
        &mut engine,
        &mut Input::from_bytes(Vec::new()),
        &frame,
        limits,
        Instant::now() + Duration::from_secs(5),
    );
    assert_eq!(out["status"], "completed", "{out}");
    let withheld = |reason: &str| {
        json!({
            "code": "invalid_argument",
            "message": format!(
                "Observation withheld its screenshot (imageIncluded: false; {reason}); nothing was attached."
            ),
            "nothingSent": true
        })
    };
    let value = &out["value"];
    for key in ["window", "windowOnly", "allowedOnly"] {
        assert_eq!(value[key], withheld("flagSecureWindow"), "{key}");
    }
    assert_eq!(value["unreadable"], withheld("securityMetadataUnavailable"));
    assert_eq!(
        value["none"],
        withheld("check privacyCurtainActive, flagSecureWindow, locked, or contextMismatch")
    );
}
