use super::*;

#[tokio::test]
async fn site_note_delivery_rolls_back_when_send_frame_fails() {
    use crate::screen::relay::{
        TabPort as _, TabRelay,
        fake::{FakeDesktop, tab},
    };
    use crate::screen::site_notes::SiteNotesStore;
    use goat2_contracts::screen_relay::{ScreenRelayValue, ScreenTabOutcome, ScreenTabRequest};
    use std::os::unix::fs::PermissionsExt as _;

    static HINTS: super::super::ScreenBindingHints = super::super::ScreenBindingHints::EMPTY;
    let request = CellRequest {
        brain_deadline: None,
        run_id: "run",
        turn_id: "turn",
        cell_id: "cell",
        code: "",
        reset: false,
        limits: json!({}),
        wall_ms: 30_000,
        mode: super::super::goat_port::CellMode::Screen,
        code_ctx: None,
        binding_hints: &HINTS,
        upload_roots: &[],
    };

    let relay = Arc::new(TabRelay::with_credential(
        crate::screen::relay::new_credential(),
    ));
    relay.set_environment("env".into());
    let thread = "thread";
    let thread_key = relay
        .thread_key(&goat2_contracts::ThreadId::new(thread))
        .unwrap();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Open { url } => Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab(thread_key.as_str(), "tab-rollback", 1)),
            value: ScreenRelayValue::new(json!({ "url": url.as_str() })),
            truncated: false,
            receipt: None,
        }),
        _ => None,
    });

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("protocol-child");
    let source = dir.path().join("protocol-child.src");
    // Close child stdin before emitting the call frame so send_frame fails deterministically.
    let script = "#!/bin/sh\necho '{\"t\":\"hello\",\"version\":1}'\nread boot\necho '{\"t\":\"ready\",\"version\":1}'\nread cell\nexec <&-\necho '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"open_tab\",\"args\":[{\"url\":\"https://github.com/org/repo\"}]}'\n";
    std::fs::write(&source, script).unwrap();
    assert!(
        std::process::Command::new("cp")
            .arg(&source)
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();

    let store = Arc::new(SiteNotesStore::new());
    let mut child = ScreenChild::spawn(&path).await.unwrap();
    child.set_site_notes(Some(store.clone()));
    child.set_browser_policy(Arc::new(
        crate::screen::browser_policy::AllowAllBrowserPolicy,
    ));

    let err = child
        .run_with_engine(
            request,
            thread,
            None,
            Some(relay.clone()),
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await;
    assert!(err.is_err(), "closed stdin must fail send_frame: {err:?}");
    assert!(
        store
            .reserve_delivery(thread, "https://github.com/org/repo")
            .is_some(),
        "failed reply write must release the site note delivery reservation"
    );
}

#[tokio::test]
async fn site_note_write_preserves_landed_when_send_frame_fails() {
    use crate::screen::relay::fake::tab;
    use crate::screen::site_notes::SiteNotesStore;
    use std::collections::BTreeSet;
    use std::os::unix::fs::PermissionsExt as _;

    static HINTS: super::super::ScreenBindingHints = super::super::ScreenBindingHints::EMPTY;
    let request = CellRequest {
        brain_deadline: None,
        run_id: "run",
        turn_id: "turn",
        cell_id: "cell",
        code: "",
        reset: false,
        limits: json!({}),
        wall_ms: 30_000,
        mode: super::super::goat_port::CellMode::Screen,
        code_ctx: None,
        binding_hints: &HINTS,
        upload_roots: &[],
    };

    let thread = "thread";
    let store = Arc::new(SiteNotesStore::new());
    store.record_visit(thread, "https://github.com/org/repo");
    let bindings = Arc::new(std::sync::Mutex::new(Bindings::default()));
    let target_ref = super::super::tabs::seed_tab_for_child_test(
        &bindings,
        thread,
        "run",
        "turn",
        "target-write",
        tab("env:thread", "tab-write", 1),
        Some("https://github.com/org/repo"),
    );

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("protocol-child");
    let source = dir.path().join("protocol-child.src");
    let call_frame = json!({
        "t": "call",
        "runId": "run",
        "turnId": "turn",
        "cellId": "cell",
        "callId": 1,
        "method": "write_site_note",
        "targetRef": target_ref,
        "args": [{"targetRef": target_ref, "text": "committed before pipe break"}]
    });
    let script = format!(
        "#!/bin/sh\necho '{{\"t\":\"hello\",\"version\":1}}'\nread boot\necho '{{\"t\":\"ready\",\"version\":1}}'\nread cell\nexec <&-\nprintf '%s\\n' '{}'\n",
        serde_json::to_string(&call_frame).unwrap()
    );
    std::fs::write(&source, script).unwrap();
    assert!(
        std::process::Command::new("cp")
            .arg(&source)
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();

    let landed = Arc::new(std::sync::Mutex::new(BTreeSet::new()));
    let mut child = ScreenChild::spawn(&path).await.unwrap();
    child.set_site_notes(Some(store.clone()));
    child.set_browser_policy(Arc::new(
        crate::screen::browser_policy::AllowAllBrowserPolicy,
    ));

    let err = child
        .run_with_engine(
            request,
            thread,
            None,
            None,
            None,
            bindings,
            landed.clone(),
            Default::default(),
            Default::default(),
        )
        .await;
    assert!(err.is_err(), "closed stdin must fail send_frame: {err:?}");
    assert!(
        landed.lock().unwrap().contains(&1),
        "committed write_site_note must remain in landed set after reply write failure"
    );
    assert_eq!(
        store.read_note("https://github.com").unwrap().unwrap().text,
        "committed before pipe break"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn cancelled_wait_for_read_never_reports_possible_commit() {
    use std::collections::BTreeSet;
    use std::os::unix::fs::PermissionsExt as _;

    struct BlockingWaitForEngine {
        started: Arc<tokio::sync::Notify>,
    }

    #[async_trait::async_trait]
    impl super::super::app_port::AppEngine for BlockingWaitForEngine {
        async fn readiness(
            &self,
            _thread: &goat2_contracts::ThreadId,
        ) -> super::super::app_port::AppReadiness {
            super::super::app_port::AppReadiness::Ready
        }

        async fn call(
            &self,
            _ctx: super::super::app_port::AppCallCtx,
            method: super::super::app_port::AppMethod,
            _args: Value,
        ) -> Result<super::super::app_port::AppReply, super::super::app_port::AppError> {
            assert_eq!(method, super::super::app_port::AppMethod::WaitFor);
            self.started.notify_one();
            std::future::pending().await
        }
    }

    static HINTS: super::super::ScreenBindingHints = super::super::ScreenBindingHints::EMPTY;
    let request = CellRequest {
        brain_deadline: None,
        run_id: "run",
        turn_id: "turn",
        cell_id: "cell",
        code: "",
        reset: false,
        limits: json!({}),
        wall_ms: 30_000,
        mode: super::super::goat_port::CellMode::Screen,
        code_ctx: None,
        binding_hints: &HINTS,
        upload_roots: &[],
    };

    let bindings = Arc::new(std::sync::Mutex::new(Bindings::default()));
    let target_ref = json!({
        "kind": "app",
        "environmentId": "thread",
        "runId": "run",
        "turnId": "turn",
        "id": "win:7",
        "generation": 1,
    });
    {
        let mut table = bindings.lock().unwrap();
        table.turn = "turn".to_owned();
        table.refs.insert(
            "win:7".to_owned(),
            StoredRef {
                minted: target_ref.clone(),
                min_generation: 1,
                highest_generation: 1,
                binding: super::super::app_port::AppBinding {
                    pid: 42,
                    window_id: 7,
                },
            },
        );
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("waitfor-cancel-child");
    let source = dir.path().join("waitfor-cancel-child.src");
    let call_frame = json!({
        "t": "call",
        "runId": "run",
        "turnId": "turn",
        "cellId": "cell",
        "callId": 1,
        "method": "wait_for",
        "targetRef": target_ref,
        "args": [{"targetRef": target_ref, "timeoutMs": 10000}]
    });
    let script = format!(
        "#!/bin/sh\necho '{{\"t\":\"hello\",\"version\":1}}'\nread boot\necho '{{\"t\":\"ready\",\"version\":1}}'\nread cell\nprintf '%s\\n' '{}'\nsleep 30\n",
        serde_json::to_string(&call_frame).unwrap()
    );
    std::fs::write(&source, script).unwrap();
    assert!(
        std::process::Command::new("cp")
            .arg(&source)
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();

    let started = Arc::new(tokio::sync::Notify::new());
    let engine: Arc<dyn super::super::app_port::AppEngine> = Arc::new(BlockingWaitForEngine {
        started: started.clone(),
    });
    let landed = Arc::new(std::sync::Mutex::new(BTreeSet::new()));
    let mut child = ScreenChild::spawn(&path).await.unwrap();

    let landed_ref = landed.clone();
    let started_wait = started.notified();
    let mut run_fut = Box::pin(child.run_with_engine(
        request,
        "thread",
        Some(engine),
        None,
        None,
        bindings,
        landed_ref,
        Default::default(),
        Default::default(),
    ));
    tokio::select! {
        res = &mut run_fut => panic!("blocking wait_for finished unexpectedly: {res:?}"),
        _ = started_wait => {}
    }
    // Cancel the cell mid-WaitFor read.
    drop(run_fut);

    assert!(
        landed.lock().unwrap().is_empty(),
        "cancelled read-only WaitFor must never be recorded in landed / possibleCommit"
    );
}

#[test]
fn format_app_reply_hoists_verdicts_promotes_partial_and_passes_through_tier2_refusals() {
    use super::super::app_port::{AppMethod, AppReply, Effect};

    // 1. Confirmed input hoists c/w/e and unwraps pure v.
    let mut confirmed = AppReply {
        value: json!({
            "category": "confirmed",
            "result": {"typed": 19},
            "warnings": ["focus restored to the prior app (pid 10)"],
            "evidence": ["driver:effect=confirmed"],
        }),
        effect: Effect::Started,
        image: None,
    };
    let out = super::format_app_reply_response(AppMethod::TypeText, &mut confirmed);
    assert!(!out.halts_batch && !out.halts_cell);
    assert_eq!(out.response["result"]["c"], "confirmed");
    assert_eq!(out.response["result"]["v"], json!({"typed": 19}));
    assert_eq!(
        out.response["result"]["w"],
        json!(["focus restored to the prior app (pid 10)"])
    );
    assert_eq!(
        out.response["result"]["e"],
        json!(["driver:effect=confirmed"])
    );

    // 2. Partial (not_editable SentAx) promotes to unknown_outcome + halts cell/batch.
    let mut partial = AppReply {
        value: json!({
            "category": "partial",
            "result": {"code": "not_editable", "keys_sent": false},
            "warnings": ["target focus was not confirmed; no text or keys were sent"],
            "evidence": ["driver:effect=partial", "driver:code=not_editable", "driver:keys_sent=false"],
        }),
        effect: Effect::Started,
        image: None,
    };
    let out_partial = super::format_app_reply_response(AppMethod::TypeText, &mut partial);
    assert!(out_partial.halts_batch && out_partial.halts_cell);
    assert_eq!(out_partial.response["error"]["code"], "unknown_outcome");
    assert_eq!(out_partial.response["error"]["effectStarted"], true);

    // 3. Tier 2 Pass-Through refusal stays non-fatal `result` with c="refused", r.recoverable=true,
    //    halts remaining calls in the same batch (`halts_batch=true`) while keeping the cell alive (`halts_cell=false`).
    let mut refused = AppReply {
        value: json!({
            "category": "refused",
            "result": null,
            "warnings": [],
            "evidence": ["driver:effect=refused", "driver:code=future_unknown_code_xyz"],
            "refusal": {
                "recoverable": true,
                "effectStarted": false,
                "nothingSent": true,
                "code": "driver_refused",
                "refusalCode": "future_unknown_code_xyz",
                "recoveryAction": "use_different_tool",
                "reason": "The driver refused this step before input was sent.",
                "nextStep": "Re-observe and continue with an alternative route.",
            }
        }),
        effect: Effect::NotSent,
        image: None,
    };
    let out_refused = super::format_app_reply_response(AppMethod::Click, &mut refused);
    assert!(out_refused.halts_batch && !out_refused.halts_cell);
    assert!(out_refused.response.get("error").is_none());
    assert_eq!(out_refused.response["result"]["c"], "refused");
    assert_eq!(out_refused.response["result"]["r"]["recoverable"], true);
    assert_eq!(
        out_refused.response["result"]["r"]["refusalCode"],
        "future_unknown_code_xyz"
    );

    // 4. WaitFor strips category/evidence from v and hoists them to c/e (`DF-607`).
    let mut waited = AppReply {
        value: json!({
            "met": true,
            "status": "satisfied",
            "category": "confirmed",
            "evidence": ["verify_state:satisfied"],
        }),
        effect: Effect::NotSent,
        image: None,
    };
    let out_wait = super::format_app_reply_response(AppMethod::WaitFor, &mut waited);
    assert_eq!(out_wait.response["result"]["c"], "confirmed");
    assert_eq!(
        out_wait.response["result"]["e"],
        json!(["verify_state:satisfied"])
    );
    assert!(out_wait.response["result"]["v"].get("category").is_none());
    assert!(out_wait.response["result"]["v"].get("evidence").is_none());
    assert_eq!(out_wait.response["result"]["v"]["met"], true);
}

#[test]
fn format_app_reply_preserves_goat7_sheet_and_window_identity_metadata() {
    use super::super::app_port::{AppMethod, AppReply, Effect};

    let mut reply = AppReply {
        value: json!({
            "category": "confirmed",
            "result": {
                "effect": "confirmed",
                "active_sheet": {"pid": 50, "window_id": 99, "parent_window_id": 7},
                "acts_on_window_id": 7,
                "attached_sheet": {"pid": 50, "window_id": 99, "parent_window_id": 7}
            },
            "warnings": ["sheet focus is reported"],
            "evidence": ["driver:effect=confirmed"]
        }),
        effect: Effect::Started,
        image: None,
    };
    let out = super::format_app_reply_response(AppMethod::Click, &mut reply);
    assert_eq!(out.response["result"]["c"], "confirmed");
    assert_eq!(out.response["result"]["v"]["acts_on_window_id"], 7);
    assert_eq!(out.response["result"]["v"]["active_sheet"]["window_id"], 99);
    assert_eq!(
        out.response["result"]["v"]["attached_sheet"]["parent_window_id"],
        7
    );
    assert_eq!(out.response["result"]["w"][0], "sheet focus is reported");
}

#[test]
fn classify_script_error_tags_js_exceptions_without_touching_host_or_unawaited_errors() {
    let mut js_err = json!({
        "t": "result",
        "status": "failed",
        "error": {"name": "Error", "message": "TypeError: disc.apps.map is not a function"},
        "unawaitedCallIds": []
    });
    super::classify_script_error_frame(&mut js_err);
    assert_eq!(js_err["error"]["code"], "script_error");

    let mut host_err = json!({
        "t": "result",
        "status": "failed",
        "error": {"code": "permission_denied", "message": "denied"},
        "unawaitedCallIds": []
    });
    super::classify_script_error_frame(&mut host_err);
    assert_eq!(host_err["error"]["code"], "permission_denied");

    let mut unawaited = json!({
        "t": "result",
        "status": "failed",
        "error": {"name": "Error", "message": "Host calls remain unawaited."},
        "unawaitedCallIds": [1]
    });
    super::classify_script_error_frame(&mut unawaited);
    assert!(unawaited["error"].get("code").is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn batch_group_preflight_rejects_atomically_and_tier2_refusal_halts_batch_not_cell() {
    use super::super::app_port::{AppError, AppMethod, AppReply, Effect, fake::FakeApp};
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let target_ref = json!({
        "kind": "app",
        "environmentId": "thread",
        "runId": "run",
        "turnId": "turn",
        "id": "target-batch-1",
        "generation": 1
    });
    let bindings = std::sync::Arc::new(std::sync::Mutex::new(super::Bindings::default()));
    {
        let mut b = bindings.lock().unwrap();
        b.turn = "turn".into();
        b.mint(
            "target-batch-1".into(),
            target_ref.clone(),
            super::super::app_port::AppBinding {
                pid: 42,
                window_id: 7,
            },
        );
    }

    // Case 1: Batch of 2 calls rejected atomically by preflight_batch -> 0 calls dispatched!
    let f1 = json!({
        "t": "call", "runId": "run", "turnId": "turn", "cellId": "cell", "callId": 1,
        "method": "click", "targetRef": target_ref,
        "args": [{"targetRef": target_ref, "x": 10, "y": 10, "batch": {"index": 0, "size": 2}}]
    });
    let f2 = json!({
        "t": "call", "runId": "run", "turnId": "turn", "cellId": "cell", "callId": 2,
        "method": "press_key", "targetRef": target_ref,
        "args": [{"targetRef": target_ref, "key": "ctrl+v", "batch": {"index": 1, "size": 2}}]
    });
    let script1 = format!(
        "#!/bin/sh\necho '{{\"t\":\"hello\",\"version\":1}}'\nread boot\necho '{{\"t\":\"ready\",\"version\":1}}'\nread cell\nprintf '%s\\n' '{}'\nprintf '%s\\n' '{}'\nread r1\nread r2\nprintf '{{\"t\":\"result\",\"cellId\":\"cell\",\"status\":\"completed\",\"value\":[%s,%s],\"console\":[]}}\\n' \"$r1\" \"$r2\"\n",
        serde_json::to_string(&f1).unwrap(),
        serde_json::to_string(&f2).unwrap(),
    );
    let p1 = dir.path().join("batch-preflight.sh");
    std::fs::write(&p1, script1).unwrap();
    std::fs::set_permissions(&p1, std::fs::Permissions::from_mode(0o700)).unwrap();

    static HINTS: super::super::ScreenBindingHints = super::super::ScreenBindingHints::EMPTY;
    let make_req = || CellRequest {
        brain_deadline: None,
        run_id: "run",
        turn_id: "turn",
        cell_id: "cell",
        code: "",
        reset: false,
        limits: json!({}),
        wall_ms: 30_000,
        mode: super::super::goat_port::CellMode::Screen,
        code_ctx: None,
        binding_hints: &HINTS,
        upload_roots: &[],
    };

    let app1 = std::sync::Arc::new(FakeApp::new());
    app1.push_preflight_batch(Some(vec![
        (
            1,
            AppError::new("not_run", "sibling not run", Effect::NotSent),
        ),
        (
            2,
            AppError::new("permission_denied", "paste blocked", Effect::NotSent),
        ),
    ]));
    let mut child1 = ScreenChild::spawn(&p1).await.unwrap();
    let out1 = child1
        .run_with_engine(
            make_req(),
            "thread",
            Some(app1.clone()),
            None,
            None,
            bindings.clone(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .expect("batch preflight cell completes");
    assert!(
        app1.calls().is_empty(),
        "preflight_batch refusal must prevent ANY member from reaching engine.call"
    );
    assert_eq!(out1.frame["value"][0]["error"]["code"], "not_run");
    assert_eq!(out1.frame["value"][1]["error"]["code"], "permission_denied");

    // Case 2: Tier 2 Pass-Through refusal on batch member 1 halts remaining batch member 2
    // (`not_run`) so follow-up typing doesn't land in the wrong focus, while keeping the cell
    // alive so a subsequent standalone call 3 executes normally!
    let f3 = json!({
        "t": "call", "runId": "run", "turnId": "turn", "cellId": "cell", "callId": 3,
        "method": "press_key", "targetRef": target_ref,
        "args": [{"targetRef": target_ref, "key": "Return"}]
    });
    let script2 = format!(
        "#!/bin/sh\necho '{{\"t\":\"hello\",\"version\":1}}'\nread boot\necho '{{\"t\":\"ready\",\"version\":1}}'\nread cell\nprintf '%s\\n' '{}'\nprintf '%s\\n' '{}'\nread r1\nread r2\nprintf '%s\\n' '{}'\nread r3\nprintf '{{\"t\":\"result\",\"cellId\":\"cell\",\"status\":\"completed\",\"value\":[%s,%s,%s],\"console\":[]}}\\n' \"$r1\" \"$r2\" \"$r3\"\n",
        serde_json::to_string(&f1).unwrap(),
        serde_json::to_string(&f2).unwrap(),
        serde_json::to_string(&f3).unwrap(),
    );
    let p2 = dir.path().join("batch-tier2-halt.sh");
    std::fs::write(&p2, script2).unwrap();
    std::fs::set_permissions(&p2, std::fs::Permissions::from_mode(0o700)).unwrap();

    let app2 = std::sync::Arc::new(FakeApp::new());
    app2.push(
        AppMethod::Click,
        Ok(AppReply {
            value: json!({
                "category": "refused",
                "result": null,
                "warnings": [],
                "evidence": ["driver:code=future_unknown_code_xyz"],
                "refusal": {
                    "recoverable": true,
                    "effectStarted": false,
                    "nothingSent": true,
                    "code": "driver_refused",
                    "refusalCode": "future_unknown_code_xyz",
                    "recoveryAction": "use_different_tool",
                    "reason": "The driver refused this step before input was sent.",
                    "nextStep": "Re-observe and continue."
                }
            }),
            effect: Effect::NotSent,
            image: None,
        }),
    );
    app2.push(
        AppMethod::PressKey,
        Ok(AppReply {
            value: json!({
                "category": "confirmed",
                "result": {"sent": true},
                "warnings": [],
                "evidence": ["driver:effect=confirmed"],
            }),
            effect: Effect::Started,
            image: None,
        }),
    );
    let mut child2 = ScreenChild::spawn(&p2).await.unwrap();
    let out2 = child2
        .run_with_engine(
            make_req(),
            "thread",
            Some(app2.clone()),
            None,
            None,
            bindings,
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .expect("tier2 pass-through batch halts sibling but keeps cell alive");
    assert_eq!(
        app2.calls().len(),
        2,
        "batch member 2 must be halted (not_run) while follow-up call 3 in the same cell executes"
    );
    assert_eq!(out2.frame["value"][0]["result"]["c"], "refused");
    assert_eq!(out2.frame["value"][0]["result"]["r"]["recoverable"], true);
    assert_eq!(out2.frame["value"][1]["error"]["code"], "not_run");
    assert_eq!(out2.frame["value"][2]["result"]["c"], "confirmed");
}

#[cfg(unix)]
#[tokio::test]
async fn c3_promise_all_same_target_press_key_uses_single_batch_fast_path_with_ordered_receipts() {
    let last = three_presses_in_one_group(false).await;
    assert!(last["result"]["v"].get("settle").is_none(), "{last}");
}

#[cfg(unix)]
#[tokio::test]
async fn an_app_batch_that_asked_to_settle_says_so_on_its_last_step() {
    let last = three_presses_in_one_group(true).await;
    assert_eq!(
        last["result"]["v"]["settle"]["outcome"], "settled",
        "{last}"
    );
}

#[test]
fn group_markers_are_bounded_and_only_app_batch_goes_past_sixteen() {
    let meta =
        |batch: Value| super::replies::extract_batch_meta(&json!({"args": [{"batch": batch}]}));
    assert!(meta(json!({"index": 0, "size": 16})).is_some());
    assert!(meta(json!({"index": 0, "size": 17})).is_none());
    assert!(meta(json!({"index": 0, "size": 1})).is_none());
    assert!(meta(json!({"index": 0, "size": 1, "steps": true})).is_some());
    let last = meta(json!({"index": 24, "size": 25, "steps": true, "settle": true})).unwrap();
    assert!(last.settle);
    assert!(meta(json!({"index": 0, "size": 26, "steps": true})).is_none());
    assert!(meta(json!({"index": 25, "size": 25, "steps": true})).is_none());
}

/// Runs three key presses a cell started together and returns the last one's reply.
#[cfg(unix)]
async fn three_presses_in_one_group(app_batch: bool) -> Value {
    use super::super::app_port::{
        AppBinding, AppCallCtx, AppEngine, AppError, AppMethod, AppReadiness, AppReply, Effect,
    };
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Arc, Mutex};

    struct BatchPressKeyEngine {
        batch_dispatches: Mutex<Vec<Vec<String>>>,
        single_calls: Mutex<Vec<AppMethod>>,
    }

    #[async_trait::async_trait]
    impl AppEngine for BatchPressKeyEngine {
        async fn readiness(&self, _thread: &goat2_contracts::ThreadId) -> AppReadiness {
            AppReadiness::Ready
        }
        async fn call(
            &self,
            _ctx: AppCallCtx,
            method: AppMethod,
            _args: Value,
        ) -> Result<AppReply, AppError> {
            self.single_calls.lock().unwrap().push(method);
            Ok(AppReply {
                value: json!({"category": "confirmed"}),
                effect: Effect::Started,
                image: None,
            })
        }
        async fn call_action_batch(
            &self,
            calls: &[(AppCallCtx, AppMethod, Value)],
        ) -> Option<Vec<Result<AppReply, AppError>>> {
            let keys: Vec<String> = calls
                .iter()
                .map(|(_, _, args)| {
                    args.get("key")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned()
                })
                .collect();
            self.batch_dispatches.lock().unwrap().push(keys);
            let mut out = Vec::with_capacity(calls.len());
            for idx in 0..calls.len() {
                out.push(Ok(AppReply {
                    value: json!({
                        "category": "confirmed",
                        "result": { "stepIndex": idx },
                        "warnings": [],
                        "evidence": ["run_steps:batch_press_key"],
                    }),
                    effect: Effect::Started,
                    image: None,
                }));
            }
            Some(out)
        }
        async fn settle_action_batch(&self, ctx: &AppCallCtx) -> Option<Value> {
            assert_eq!(ctx.call_id, 3, "asked once, for the last step");
            Some(json!({"settled": true, "outcome": "settled"}))
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let target_ref = json!({
        "kind": "app",
        "environmentId": "thread",
        "runId": "run",
        "turnId": "turn",
        "id": "t-c3",
        "generation": 1
    });
    let bindings = Arc::new(Mutex::new(Bindings::default()));
    {
        let mut b = bindings.lock().unwrap();
        b.turn = "turn".into();
        b.mint(
            "t-c3".into(),
            target_ref.clone(),
            AppBinding {
                pid: 42,
                window_id: 7,
            },
        );
    }
    let frames: Vec<Value> = ["Enter", "Tab", "Escape"]
        .into_iter()
        .enumerate()
        .map(|(idx, key)| {
            let mut batch = json!({"index": idx, "size": 3});
            if app_batch {
                batch["steps"] = json!(true);
            }
            if app_batch && idx == 2 {
                batch["settle"] = json!(true);
            }
            json!({
                "t": "call",
                "runId": "run",
                "turnId": "turn",
                "cellId": "cell-c3",
                "callId": (idx + 1) as u64,
                "method": "press_key",
                "targetRef": target_ref,
                "args": [{"targetRef": target_ref, "key": key, "batch": batch}]
            })
        })
        .collect();
    let script = format!(
        "#!/bin/sh\necho '{{\"t\":\"hello\",\"version\":1}}'\nread boot\necho '{{\"t\":\"ready\",\"version\":1}}'\nread cell\nprintf '%s\\n' '{}'\nprintf '%s\\n' '{}'\nprintf '%s\\n' '{}'\nread r1\nread r2\nread r3\nprintf '{{\"t\":\"result\",\"cellId\":\"cell-c3\",\"status\":\"completed\",\"value\":[%s,%s,%s],\"console\":[]}}\\n' \"$r1\" \"$r2\" \"$r3\"\n",
        serde_json::to_string(&frames[0]).unwrap(),
        serde_json::to_string(&frames[1]).unwrap(),
        serde_json::to_string(&frames[2]).unwrap(),
    );
    let path = dir.path().join("batch-press-key.sh");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();

    static HINTS: super::super::ScreenBindingHints = super::super::ScreenBindingHints::EMPTY;
    let engine = Arc::new(BatchPressKeyEngine {
        batch_dispatches: Mutex::new(Vec::new()),
        single_calls: Mutex::new(Vec::new()),
    });
    let actions = Arc::new(Mutex::new(super::super::supervisor::CellActions::default()));
    let mut child = ScreenChild::spawn(&path).await.unwrap();
    let out = child
        .run_with_engine(
            CellRequest {
                brain_deadline: None,
                run_id: "run",
                turn_id: "turn",
                cell_id: "cell-c3",
                code: "",
                reset: false,
                limits: json!({}),
                wall_ms: 30_000,
                mode: super::super::goat_port::CellMode::Screen,
                code_ctx: None,
                binding_hints: &HINTS,
                upload_roots: &[],
            },
            "thread",
            Some(engine.clone()),
            None,
            None,
            bindings,
            Default::default(),
            Default::default(),
            actions.clone(),
        )
        .await
        .expect("C3 press_key batch cell completes");

    assert!(
        engine.single_calls.lock().unwrap().is_empty(),
        "same-target press_key batch must use call_action_batch, not sequential call()"
    );
    assert_eq!(
        *engine.batch_dispatches.lock().unwrap(),
        vec![vec![
            "Enter".to_owned(),
            "Tab".to_owned(),
            "Escape".to_owned()
        ]]
    );
    for idx in 0..3 {
        assert_eq!(out.frame["value"][idx]["callId"], (idx + 1) as u64);
        assert_eq!(out.frame["value"][idx]["result"]["c"], "confirmed");
        assert_eq!(out.frame["value"][idx]["result"]["v"]["stepIndex"], idx);
    }
    let recorded = &actions.lock().unwrap().calls;
    assert_eq!(recorded.len(), 3);
    let outcomes: Vec<&str> = recorded.iter().map(|c| c.outcome.as_str()).collect();
    assert_eq!(outcomes, vec!["confirmed", "confirmed", "confirmed"]);
    let shortcuts: Vec<Option<&str>> = recorded.iter().map(|c| c.shortcut.as_deref()).collect();
    assert_eq!(shortcuts, vec![Some("Enter"), Some("Tab"), Some("Escape")]);
    out.frame["value"][2].clone()
}

/// A disabled menu item reaches the cell as a refusal it can adapt to, with every field of the host's
/// guidance, and the state marks of a read reach it as they are.
#[test]
fn a_disabled_menu_item_and_state_marks_reach_the_cell_unchanged() {
    use crate::screen::app_port::{AppMethod, AppReply};
    use crate::screen::phone_port::Effect;

    let refusal = json!({
        "recoverable": true,
        "effectStarted": false,
        "nothingSent": true,
        "code": "driver_refused",
        "refusalCode": "menu_item_disabled",
        "recoveryAction": "use_different_tool",
        "reason": "The menu item is disabled right now; the command did not run.",
        "nextStep": "Do not take the foreground or click the menu open for this.",
        "nextCall": "await app.observe()",
    });
    let mut refused = AppReply {
        value: json!({
            "category": "refused",
            "result": null,
            "warnings": [],
            "evidence": ["driver:code=menu_item_disabled"],
            "refusal": refusal.clone(),
        }),
        effect: Effect::NotSent,
        image: None,
    };
    let out = super::format_app_reply_response(AppMethod::InvokeMenu, &mut refused);
    assert!(out.halts_batch && !out.halts_cell);
    assert!(out.response.get("error").is_none());
    assert_eq!(out.response["result"]["c"], "refused");
    assert_eq!(out.response["result"]["r"], refusal);

    let text = "- [1] AXCheckBox \"Wi-Fi\" [on]\n- [2] AXButton (Bluetooth) [off]\n- [3] AXRow \"b.txt\" [selected]";
    let mut read = AppReply {
        value: json!({"observationId": "o1", "indexedText": text, "elements": []}),
        effect: Effect::NotSent,
        image: None,
    };
    let out = super::format_app_reply_response(AppMethod::GetWindowState, &mut read);
    assert_eq!(out.response["result"]["v"]["indexedText"], text);
}

/// How the wait after an input ended reaches the cell, also when the driver returned no value.
#[test]
fn a_settle_outcome_reaches_the_cell_beside_any_value() {
    use crate::screen::app_port::{AppMethod, AppReply, Effect};
    for (result, expected) in [
        (
            json!({"n": 1}),
            json!({"n": 1, "settle": {"settled": true}}),
        ),
        (Value::Null, json!({"settle": {"settled": true}})),
    ] {
        let mut reply = AppReply {
            value: json!({"category": "confirmed", "result": result, "settle": {"settled": true}}),
            effect: Effect::Started,
            image: None,
        };
        let out = super::format_app_reply_response(AppMethod::Click, &mut reply);
        assert_eq!(out.response["result"]["v"], expected);
    }
}
