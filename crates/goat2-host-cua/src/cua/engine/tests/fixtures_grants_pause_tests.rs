static SECURE_SAMPLES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Secure input on for exactly one sample, the third: neither the first nor a check at the end.
fn secure_once() -> bool {
    SECURE_SAMPLES.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 2
}

#[test]
fn a_moment_of_secure_input_during_the_capture_drops_the_frame() {
    let watch = SecureWatch::start(secure_once);
    // Bounded wait until the watcher has taken its samples past the secure one.
    let started = std::time::Instant::now();
    while SECURE_SAMPLES.load(std::sync::atomic::Ordering::SeqCst) < 4 {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the watcher never sampled"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(watch.finish(|| false));
    assert!(!SecureWatch::start(|| false).finish(|| false));
}

#[test]
fn focus_lands_on_either_flag() {
    assert!(focus_landed(
        &json!({"focused": false, "focus_confirmed": true})
    ));
    assert!(focus_landed(&json!({"focused": true})));
    assert!(focus_landed(&json!({"focus_confirmed": true})));
    assert!(!focus_landed(
        &json!({"focused": false, "focus_confirmed": false})
    ));
    assert!(!focus_landed(&json!({})));
}

#[test]
fn launch_forwards_only_the_approved_bundle() {
    let args = json!({
        "bundle_id": "com.apple.TextEdit",
        "path": "/Applications/Other.app",
        "prefer_path": "/Applications/Other.app",
        "launch_path": "/Applications/Other.app",
        "name": "Other",
        "bind": true,
    });
    assert_eq!(
        launch_args("com.apple.TextEdit", &args),
        json!({"bundle_id": "com.apple.TextEdit", "bind": true})
    );
    let plan = crate::cua::desktop::launch::launch_plan(
        "darwin",
        &crate::cua::desktop::launch::LaunchQuery {
            bundle_id: Some("com.apple.TextEdit".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(plan.args, json!({"bundle_id": "com.apple.TextEdit"}));
    assert_eq!(plan.fallback, None);
    assert_eq!(
        launch_args("com.apple.TextEdit", &json!({}))["bind"],
        json!(false)
    );
}

#[derive(Default)]
struct Desk {
    asked: std::sync::Mutex<Vec<String>>,
    answer: std::sync::Mutex<Option<AppAnswer>>,
    resume_asked: std::sync::Mutex<Vec<i64>>,
    resumed: std::sync::atomic::AtomicBool,
    /// Threads whose run has ended (Stop).
    stopped: std::sync::Mutex<HashSet<String>>,
    /// The one thread whose Resume request a person approved.
    resumed_on: std::sync::Mutex<Option<String>>,
    /// G36: allow-computer-use requests opened (missing grants each time), declines, closes.
    asked_permissions: std::sync::Mutex<Vec<Vec<&'static str>>>,
    declined: std::sync::atomic::AtomicBool,
    closed_permissions: std::sync::atomic::AtomicUsize,
    /// An earlier run's Always allow, as the log would show it.
    always: std::sync::atomic::AtomicBool,
    /// The run was not started by a person (a bot, schedule or agent started it).
    not_person: std::sync::atomic::AtomicBool,
    /// Whether the thread is configured in `RuntimeMode::FullAccess`.
    full_access: std::sync::atomic::AtomicBool,
    /// Optional live override for `active_run_full_access` (simulating a mid-run untrusted steer).
    active_run_full_access_override: std::sync::Mutex<Option<bool>>,
    /// Whether foreground control was explicitly approved for this run.
    foreground_allowed: std::sync::atomic::AtomicBool,
    /// Whether foreground control was explicitly declined for this run.
    foreground_denied: std::sync::atomic::AtomicBool,
    /// App keys explicitly mentioned by the person on a thread (`(thread_id, app_key)`).
    thread_mentioned_apps: std::sync::Mutex<HashSet<(String, String)>>,
    /// Whether `desk.ask(...)` should fail (simulating unable to surface an approval prompt).
    ask_fails: std::sync::atomic::AtomicBool,
    /// Revokes waiting for the engine.
    revoked: std::sync::Mutex<Vec<(ThreadId, String)>>,
    audit_records: std::sync::Mutex<Vec<serde_json::Value>>,
    audit_calls: std::sync::atomic::AtomicUsize,
    audit_fail_on: std::sync::atomic::AtomicUsize,
}

#[async_trait]
impl ApprovalDesk for Desk {
    fn audit(&self, record: &crate::cua::audit_log::Record) -> std::io::Result<()> {
        let call = self
            .audit_calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        if self.audit_fail_on.load(std::sync::atomic::Ordering::SeqCst) == call {
            return Err(std::io::Error::other("injected audit failure"));
        }
        self.audit_records
            .lock()
            .unwrap()
            .push(serde_json::to_value(record).unwrap());
        Ok(())
    }

    async fn full_access(&self, _: &ThreadId) -> bool {
        self.full_access.load(std::sync::atomic::Ordering::SeqCst)
    }
    async fn active_run_full_access(&self, _: &ThreadId) -> Option<bool> {
        *self.active_run_full_access_override.lock().unwrap()
    }
    async fn ask(&self, _: &ThreadId, _: &RunId, app: &str) -> Result<(), ()> {
        if self.ask_fails.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(());
        }
        self.asked.lock().unwrap().push(app.to_owned());
        Ok(())
    }
    async fn answer(&self, _: &ThreadId, _: &RunId, _: &str) -> Option<AppAnswer> {
        *self.answer.lock().unwrap()
    }
    async fn foreground_allowed(&self, _: &ThreadId, _: &RunId) -> bool {
        self.foreground_allowed
            .load(std::sync::atomic::Ordering::SeqCst)
    }
    async fn foreground_denied(&self, _: &ThreadId, _: &RunId) -> bool {
        self.foreground_denied
            .load(std::sync::atomic::Ordering::SeqCst)
    }
    async fn thread_mentioned_app(&self, thread: &ThreadId, app: &str) -> bool {
        self.thread_mentioned_apps
            .lock()
            .unwrap()
            .contains(&(thread.as_str().to_owned(), app_key(app)))
    }
    async fn ask_resume(&self, _: &ThreadId, _: &RunId, paused_at: i64) -> Result<(), ()> {
        self.resume_asked.lock().unwrap().push(paused_at);
        Ok(())
    }
    async fn resumed(&self, thread: &ThreadId, _: &RunId, _: i64) -> bool {
        self.resumed.load(std::sync::atomic::Ordering::SeqCst)
            || self.resumed_on.lock().unwrap().as_deref() == Some(thread.as_str())
    }
    async fn run_active(&self, thread: &ThreadId) -> bool {
        !self.stopped.lock().unwrap().contains(thread.as_str())
    }
    async fn always_allowed(&self, _: &ThreadId, _: &str) -> bool {
        self.always.load(std::sync::atomic::Ordering::SeqCst)
    }
    async fn person_started(&self, _: &ThreadId, _: &RunId) -> bool {
        !self.not_person.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn take_revocations(&self) -> Vec<(ThreadId, String)> {
        std::mem::take(&mut *self.revoked.lock().unwrap())
    }
    async fn ask_permissions(
        &self,
        _: &ThreadId,
        _: &RunId,
        grantee: &str,
        missing: &[&'static str],
    ) -> Result<(), ()> {
        assert_eq!(grantee, "GOAT 2 Computer Use (Dev)");
        self.asked_permissions
            .lock()
            .unwrap()
            .push(missing.to_vec());
        Ok(())
    }
    async fn permissions_declined(&self, _: &ThreadId, _: &RunId) -> bool {
        self.declined.load(std::sync::atomic::Ordering::SeqCst)
    }
    async fn close_permissions(&self, _: &ThreadId, _: &RunId) {
        self.closed_permissions
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// A fake helper speaking the helper's stdio protocol (hello, then one permissions answer):
/// its grants are on once `flag` exists. Each read is a fresh process, as with the real one.
#[cfg(unix)]
fn fake_helper(dir: &std::path::Path, flag: &std::path::Path) -> super::super::driver::HelperApp {
    const SCRIPT: &str = r#"#!/bin/sh
echo '{"type":"hello","protocol":1,"pid":4242,"bundleId":"si.goat.goat2.dev.computer-use","features":["watch","sessions","overlayAck"]}'
read line
if [ -f "$FLAG" ]; then g=true; else g=false; fi
echo '{"id":"grants","result":{"accessibility":'$g',"screenRecording":'$g'}}'
read line
"#;
    let script = SCRIPT.replace("$FLAG", &flag.display().to_string());
    let exe = write_fake_mcp_executable(dir, "fake-helper", &script);
    super::super::driver::HelperApp {
        app: dir.join("Fake.app"),
        executable: exe,
        bundle_id: "si.goat.goat2.dev.computer-use".into(),
        source: super::super::helper::HelperSource::Bundled,
    }
}

/// #4146: only a person turns computer use on, so no `computer_use_disabled` answer tells its
/// reader (often an agent) to turn it on itself, and each one names Settings > Computer use.
pub(crate) fn assert_person_only_disabled_copy(text: &str) {
    assert!(text.contains("Settings > Computer use"), "{text}");
    assert!(!text.contains("Settings > Permissions"), "{text}");
    assert!(text.contains("Only a person"), "{text}");
    assert!(!text.contains("Turn on Computer Use"), "{text}");
    assert!(!text.contains("Turn it on"), "{text}");
}

#[tokio::test]
async fn disabled_toggle_fails_closed_on_readiness_and_calls() {
    let desk = Arc::new(Desk::default());
    let engine = Arc::new(CuaAppEngine::new(None, None, desk));
    let (tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
    engine.attach_settings(rx);
    assert!(engine.is_enabled());

    // Turn off computerUseEnabled: both readiness and call must fail closed immediately.
    tx.send_modify(|s| s.computer_use_enabled = false);
    assert!(!engine.is_enabled());
    let c = ctx(None, None);
    let AppReadiness::NotReady { code, next_step } = engine.readiness(&c.thread).await else {
        panic!("readiness must refuse while computer use is off");
    };
    assert_eq!(code, "computer_use_disabled");
    assert_person_only_disabled_copy(next_step);
    let diag = engine.availability_diagnostic(&c.thread).await;
    assert_eq!(diag.code, "computer_use_disabled");
    assert!(diag.message.contains("Settings > Computer use"), "{}", diag.message);
    assert_person_only_disabled_copy(diag.next_step.as_deref().unwrap_or_default());
    let err = engine
        .call(c, AppMethod::ListApps, json!({}))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "computer_use_disabled");
    assert_eq!(err.effect(), Effect::NotSent);
    assert!(err.message().contains("Settings > Computer use"), "{}", err.message());
    assert_person_only_disabled_copy(err.next_step().unwrap_or_default());
    assert_eq!(
        super::COMPUTER_USE_DISABLED_TEXT,
        format!(
            "{} {}",
            super::COMPUTER_USE_DISABLED_MESSAGE,
            super::COMPUTER_USE_DISABLED_NEXT_STEP
        )
    );
}

#[cfg(unix)]
async fn audit_engine_with_fake_driver(desk: Arc<Desk>) -> (CuaAppEngine, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("audit-test-driver.jsonl");
    let extra = r#"
        if name == "get_window_state":
            content = [{"type": "text", "text": "window"}]
            if args.get("include_screenshot"):
                content.append({"type": "image", "mimeType": "image/png", "data": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII="})
            send({"jsonrpc": "2.0", "id": req_id, "result": {
                "content": content,
                "structuredContent": {
                    "pid": 42,
                    "window_id": 7,
                    "window_title": "Doc",
                    "window_bounds": {"x": 0, "y": 0, "w": 400, "h": 300},
                    "screenshot_width": 1,
                    "screenshot_height": 1,
                    "tree_markdown": "- [0] AXWindow \"Doc\"",
                    "elements_complete": True,
                    "snapshot_id": "snap-1",
                    "elements": [
                        {"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc", "frame": {"x": 0, "y": 0, "w": 400, "h": 300}}
                    ]
                },
                "isError": False
            }})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "audit-test-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let engine = CuaAppEngine::new(Some(launch), None, desk.clone());
    let _ = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind_app starts the fake driver");
    desk.audit_records.lock().unwrap().clear();
    desk.audit_calls
        .store(0, std::sync::atomic::Ordering::SeqCst);
    (engine, dir)
}

#[cfg(unix)]
#[tokio::test]
async fn audit_success_and_refusal_preserve_privacy_and_current_gates() {
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
    let (engine, _dir) = audit_engine_with_fake_driver(desk.clone()).await;
    engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observation succeeds through the unchanged inner path");
    let _ = engine.emergency_stop_esc().await;
    let error = engine
        .call(
            bound_ctx(),
            AppMethod::TypeText,
            json!({"text":"SECRET-CANARY-TYPED"}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), "computer_use_emergency_stopped");
    let records = desk.audit_records.lock().unwrap();
    assert_eq!(records.len(), 4);
    let text = serde_json::to_string(&*records).unwrap();
    assert!(!text.contains("SECRET-CANARY-TYPED"));
    assert!(records[0]["window"].is_null());
    assert!(records[0]["bundle"].is_null());
    assert_eq!(records[1]["outcome"], "completed");
    assert_eq!(records[1]["window"], 7);
    assert_eq!(records[1]["bundle"], "com.apple.TextEdit");
    assert!(records[2]["window"].is_null());
    assert!(records[2]["bundle"].is_null());
    assert_eq!(records[3]["refusal"], "computer_use_emergency_stopped");
    assert_eq!(records[3]["window"], 7);
    assert_eq!(records[3]["bundle"], "com.apple.TextEdit");
}

#[cfg(unix)]
#[tokio::test]
async fn audit_attributes_recoverable_refusals_confirmed_writes_and_unknown_privacy() {
    let dir = tempfile::Builder::new()
        .prefix("cua-audit-df805-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "get_window_state":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "pid":42,"window_id":7,"window_title":"Doc",
                "window_bounds":{"x":0,"y":0,"width":400,"height":300},
                "tree_markdown":"- [0] AXWindow \"Doc\"\n  - [1] AXButton \"Save\"\n  - [2] AXButton \"Blocked\"\n  - [3] AXButton \"Unknown\"",
                "elements_complete":True,"snapshot_id":"snap-audit",
                "elements":[
                    {"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{"x":0,"y":0,"w":400,"h":300}},
                    {"element_index":1,"element_token":"t1","parent_index":0,"role":"AXButton","label":"Save","actions":["AXPress"],"frame":{"x":10,"y":10,"w":50,"h":20}},
                    {"element_index":2,"element_token":"t2","parent_index":0,"role":"AXButton","label":"Blocked","actions":["AXPress"],"frame":{"x":70,"y":10,"w":50,"h":20}},
                    {"element_index":3,"element_token":"t3","parent_index":0,"role":"AXButton","label":"Unknown","actions":["AXPress"],"frame":{"x":130,"y":10,"w":50,"h":20}}
                ]
            })})
            handled = True
        elif name == "click":
            tok = args.get("element_token")
            if tok == "t1":
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"confirmed"})})
                handled = True
            elif tok == "t2":
                send({"jsonrpc":"2.0","id":req_id,"result":err_result({
                    "effect":"refused",
                    "code":"target_obstructed"
                },"button covered")})
                handled = True
            elif tok == "t3":
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"unverifiable"})})
                handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "audit-df805-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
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
    // Cold bind_app must record separated resolve_ms on its terminal audit record.
    {
        let recs = desk.audit_records.lock().unwrap();
        assert!(
            recs.last().unwrap().get("resolve_ms").is_some(),
            "cold resolve must separate resolve_ms: {:?}",
            recs.last()
        );
        assert_eq!(recs.last().unwrap()["bundle"], "com.apple.TextEdit");
        assert_eq!(recs.last().unwrap()["window"], 7);
    }
    let obs = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    let elements = obs.value["elements"].as_array().unwrap();
    let ref_of = |idx: u64| elements.iter().find(|e| e["index"] == idx).unwrap()["ref"].clone();
    desk.audit_records.lock().unwrap().clear();

    // 1. Confirmed write -> outcome == "completed" with bundle & window.
    let ok = engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": ref_of(1)}),
        )
        .await
        .expect("confirmed click");
    assert_eq!(ok.value["category"], "confirmed");

    // 2. Tier 2 pass-through refusal -> outcome == "refused_recoverable", raw_code, bundle & window.
    let pass = engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": ref_of(2)}),
        )
        .await
        .expect("recoverable refusal");
    assert_eq!(pass.value["category"], "refused");
    assert_eq!(pass.value["refusal"]["recoverable"], true);

    // 3. Ok(Effect::Unknown) -> outcome == "unknown", window: null, bundle: null (privacy).
    let unk = engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": ref_of(3)}),
        )
        .await
        .expect("unverifiable click");
    assert_eq!(unk.effect, Effect::Unknown);

    let recs = desk.audit_records.lock().unwrap();
    assert_eq!(recs.len(), 6);
    assert_eq!(recs[1]["outcome"], "completed");
    assert_eq!(recs[1]["bundle"], "com.apple.TextEdit");
    assert_eq!(recs[1]["window"], 7);

    assert_eq!(recs[3]["outcome"], "refused_recoverable");
    assert_eq!(recs[3]["refusal"], "driver_refused");
    assert_eq!(recs[3]["raw_code"], "target_obstructed");
    assert_eq!(recs[3]["bundle"], "com.apple.TextEdit");
    assert_eq!(recs[3]["window"], 7);

    assert_eq!(recs[5]["outcome"], "unknown");
    assert!(recs[5]["window"].is_null());
    assert!(recs[5]["bundle"].is_null());
}

#[cfg(unix)]
#[tokio::test]
async fn audit_failures_fail_closed_without_hiding_the_original_read_refusal() {
    let desk = Arc::new(Desk::default());
    desk.audit_fail_on
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let engine = CuaAppEngine::new(None, None, desk.clone());
    let error = engine
        .call(bound_ctx(), AppMethod::Click, json!({"x":1,"y":2}))
        .await
        .unwrap_err();
    assert_eq!(error.code(), "computer_audit_unavailable");
    assert!(error.nothing_sent());
    let read = engine
        .call(bound_ctx(), AppMethod::ListApps, json!({}))
        .await
        .unwrap_err();
    assert_eq!(read.code(), "computer_use_driver_missing");

    // EndForeground returns control to the person and must not be held by an audit outage.
    let next = desk.audit_calls.load(std::sync::atomic::Ordering::SeqCst) + 1;
    desk.audit_fail_on
        .store(next, std::sync::atomic::Ordering::SeqCst);
    let ended = engine
        .call(bound_ctx(), AppMethod::EndForeground, json!({}))
        .await
        .expect("EndForeground still releases control when the attempt write failed");
    assert_eq!(ended.value["ended"], true);

    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
    let (engine, _dir) = audit_engine_with_fake_driver(desk.clone()).await;
    let shot = engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("fake screenshot precedes the input on every OS");
    let element_ref = shot.value["elements"][0]["ref"].clone();
    let fail_at = desk.audit_calls.load(std::sync::atomic::Ordering::SeqCst) + 2;
    desk.audit_fail_on
        .store(fail_at, std::sync::atomic::Ordering::SeqCst);
    let error = engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": element_ref}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), "computer_audit_outcome_unknown");
    assert_eq!(desk.audit_records.lock().unwrap().len(), 3);
}

#[cfg(unix)]
#[tokio::test]
async fn disabling_toggle_mid_grant_wait_aborts_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let flag = dir.path().join("never-created");
    let desk = Arc::new(Desk::default());
    let engine = Arc::new(helper_engine(
        desk.clone(),
        fake_helper(dir.path(), &flag),
        dir.path(),
    ));
    let (tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
    engine.attach_settings(rx);
    let mut c = ctx(None, None);
    c.deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let waiting = engine.wait_for_grants(&c);
    let disable = async {
        let started = std::time::Instant::now();
        while desk.asked_permissions.lock().unwrap().is_empty() {
            assert!(started.elapsed() < Duration::from_secs(10));
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tx.send_modify(|s| s.computer_use_enabled = false);
    };
    let (outcome, ()) = tokio::join!(waiting, disable);
    let err = outcome.unwrap_err();
    assert_eq!(err.code(), "computer_use_disabled");
    assert_eq!(err.effect(), Effect::NotSent);
}

#[cfg(unix)]
fn helper_engine(
    desk: Arc<Desk>,
    helper: super::super::driver::HelperApp,
    dir: &std::path::Path,
) -> CuaAppEngine {
    let engine = CuaAppEngine::new(
        Some(DriverLaunch::through(helper, dir.join("cua"))),
        None,
        desk,
    );
    engine
        .grants_missing
        .store(true, std::sync::atomic::Ordering::SeqCst);
    engine
}

/// G36: a call waits for the helper's grants: it opens the request once, and goes on as soon
/// as the grants are there (the request closed, the driver marked for restart).
#[cfg(unix)]
#[tokio::test]
async fn a_call_waits_for_the_helpers_grants_and_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let flag = dir.path().join("granted");
    let desk = Arc::new(Desk::default());
    let engine = helper_engine(desk.clone(), fake_helper(dir.path(), &flag), dir.path());
    let mut c = ctx(None, None);
    c.deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let waiting = engine.wait_for_grants(&c);
    let grant = async {
        // Bounded: the request is opened (proof the wait started) before the grant appears.
        let started = std::time::Instant::now();
        while desk.asked_permissions.lock().unwrap().is_empty() {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "no request opened"
            );
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        std::fs::write(&flag, "").unwrap();
    };
    let (waited, ()) = tokio::join!(waiting, grant);
    waited.expect("goes on once granted");
    assert_eq!(
        *desk.asked_permissions.lock().unwrap(),
        vec![vec!["accessibility", "screen_recording"]]
    );
    assert_eq!(
        desk.closed_permissions
            .load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    assert!(
        !engine
            .grants_missing
            .load(std::sync::atomic::Ordering::SeqCst)
    );
    assert!(
        engine
            .restart_driver
            .load(std::sync::atomic::Ordering::SeqCst)
    );
}

/// G36 (review P2-2): a run whose person declined stays refused even after the grants
/// arrive (through another run), nothing sent; another run goes on.
#[cfg(unix)]
#[tokio::test]
async fn a_declined_run_stays_refused_after_the_grants_arrive() {
    let dir = tempfile::tempdir().unwrap();
    let flag = dir.path().join("granted");
    let desk = Arc::new(Desk::default());
    desk.declined
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let engine = helper_engine(desk.clone(), fake_helper(dir.path(), &flag), dir.path());
    let mut c = ctx(None, None);
    c.deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    let error = engine.wait_for_grants(&c).await.unwrap_err();
    assert_eq!(error.code(), "computer_use_permission_declined");
    // The grants arrive through another run.
    std::fs::write(&flag, "").unwrap();
    desk.declined
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let mut other = ctx(None, None);
    other.run_id = RunId::new("run-2");
    other.deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    engine
        .wait_for_grants(&other)
        .await
        .expect("another run goes on");
    assert!(
        !engine
            .grants_missing
            .load(std::sync::atomic::Ordering::SeqCst)
    );
    c.deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    let error = engine
        .call(c, AppMethod::ListApps, json!({}))
        .await
        .unwrap_err();
    assert_eq!(error.code(), "computer_use_permission_declined");
    assert!(error.nothing_sent());
}

#[cfg(unix)]
#[derive(Default)]
struct Guide {
    shown: std::sync::Mutex<Vec<&'static str>>,
    closed: std::sync::atomic::AtomicUsize,
}

#[cfg(unix)]
#[async_trait]
impl PermissionGuide for Guide {
    async fn show(
        &self,
        _: &ThreadId,
        permission: &'static str,
        app: &std::path::Path,
        name: &'static str,
        _: tokio::time::Instant,
    ) -> Option<String> {
        assert!(app.ends_with("Fake.app"));
        assert_eq!(name, "GOAT 2 Computer Use (Dev)");
        let mut shown = self.shown.lock().unwrap();
        shown.push(permission);
        Some(format!("guide-{}", shown.len()))
    }
    async fn close(&self, id: &str) {
        assert!(id.starts_with("guide-"));
        self.closed
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// G36 H3 part 2: the guide shows the missing permission while the call waits and closes
/// when the grants arrive.
#[cfg(unix)]
#[tokio::test]
async fn the_guide_shows_while_the_call_waits_and_closes_on_the_grant() {
    let dir = tempfile::tempdir().unwrap();
    let flag = dir.path().join("granted");
    let desk = Arc::new(Desk::default());
    let engine = helper_engine(desk.clone(), fake_helper(dir.path(), &flag), dir.path());
    let guide = Arc::new(Guide::default());
    engine.set_guide(guide.clone());
    let mut c = ctx(None, None);
    c.deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let grant = async {
        // Bounded: the guide is shown (proof the wait started) before the grant appears.
        let started = std::time::Instant::now();
        while guide.shown.lock().unwrap().is_empty() {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "no guide shown"
            );
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        std::fs::write(&flag, "").unwrap();
    };
    let (waited, ()) = tokio::join!(engine.wait_for_grants(&c), grant);
    waited.expect("goes on once granted");
    assert_eq!(*guide.shown.lock().unwrap(), vec!["accessibility"]);
    // Closed on its own task: bounded wait for it.
    let started = std::time::Instant::now();
    while guide.closed.load(std::sync::atomic::Ordering::SeqCst) == 0 {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the guide was not closed"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(guide.closed.load(std::sync::atomic::Ordering::SeqCst), 1);
}

/// H3b review P2-2: a call dropped while it waits (Stop, the cell's deadline) still closes
/// the guide it showed.
#[cfg(unix)]
#[tokio::test]
async fn a_dropped_wait_closes_its_guide() {
    let dir = tempfile::tempdir().unwrap();
    let flag = dir.path().join("never");
    let desk = Arc::new(Desk::default());
    let engine = helper_engine(desk.clone(), fake_helper(dir.path(), &flag), dir.path());
    let guide = Arc::new(Guide::default());
    engine.set_guide(guide.clone());
    let mut c = ctx(None, None);
    c.deadline = tokio::time::Instant::now() + Duration::from_secs(40);
    {
        let waiting = engine.wait_for_grants(&c);
        tokio::pin!(waiting);
        // Bounded: run the wait until it has shown the guide, then drop it.
        let started = std::time::Instant::now();
        loop {
            tokio::select! {
                _ = &mut waiting => panic!("the wait ended on its own"),
                // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
                _ = tokio::time::sleep(Duration::from_millis(20)) => {}
            }
            if !guide.shown.lock().unwrap().is_empty() {
                break;
            }
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "no guide shown"
            );
        }
    }
    let started = std::time::Instant::now();
    while guide.closed.load(std::sync::atomic::Ordering::SeqCst) == 0 {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the guide was not closed"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// G36: without the grants by the cell's deadline the call is refused pending, nothing sent;
/// a decline refuses declined.
#[cfg(unix)]
#[tokio::test]
async fn without_the_grants_a_call_is_refused_pending_or_declined() {
    let dir = tempfile::tempdir().unwrap();
    let flag = dir.path().join("never");
    let desk = Arc::new(Desk::default());
    let engine = helper_engine(desk.clone(), fake_helper(dir.path(), &flag), dir.path());
    let mut c = ctx(None, None);
    c.deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    let error = engine.wait_for_grants(&c).await.unwrap_err();
    assert_eq!(error.code(), "computer_use_permission_pending");
    assert!(error.nothing_sent());
    assert_eq!(
        desk.closed_permissions
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    desk.declined
        .store(true, std::sync::atomic::Ordering::SeqCst);
    c.deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    let error = engine.wait_for_grants(&c).await.unwrap_err();
    assert_eq!(error.code(), "computer_use_permission_declined");
    assert!(error.nothing_sent());
}

/// Stop: another thread's lease holds the app (app_busy, nothing sent) while its run is
/// active; once that run has ended the lease is released and the call is admitted.
#[tokio::test]
async fn a_stopped_threads_lease_no_longer_holds_the_app() {
    let desk = Arc::new(Desk::default());
    let engine = CuaAppEngine::new(None, None, desk.clone());
    let need = AppNeed::App {
        pid: 42,
        window_id: 7,
        app: Some("com.apple.TextEdit".into()),
    };
    let now = now_ms();
    let mut inner = engine.inner.lock().await;
    inner
        .leases
        .record_use(&ThreadId::new("thread-b"), &need, now);
    let error = engine
        .gate(&mut inner, &ctx(None, None), &need, now)
        .await
        .unwrap_err();
    assert_eq!(error.code(), "app_busy");
    assert!(error.nothing_sent());
    desk.stopped.lock().unwrap().insert("thread-b".into());
    engine
        .gate(&mut inner, &ctx(None, None), &need, now)
        .await
        .unwrap();
    assert!(
        inner
            .leases
            .holders(&ThreadId::new("thread-a"), now)
            .is_empty()
    );
}

/// An uncovered person event does not hard-pause the host. An explicit hold does: every app
/// input answers screen_paused, nothing sent, and opens one Resume request; Resume lifts it.
#[tokio::test]
async fn a_persons_input_pauses_until_they_resume() {
    let desk = Arc::new(Desk::default());
    let engine = CuaAppEngine::new(None, None, desk.clone());
    let need = AppNeed::App {
        pid: 42,
        window_id: 7,
        app: Some("com.apple.TextEdit".into()),
    };
    let now = now_ms();
    {
        let mut inner = engine.inner.lock().await;
        engine
            .gate(&mut inner, &ctx(None, None), &need, now)
            .await
            .unwrap();
    }
    let judged = engine.pause().human_input(
        now_ms(),
        &[(now_ms(), Some(super::super::input_log::InputKind::Pointer))],
    );
    assert_eq!(judged, super::super::leases::HumanInput::Paused);
    assert!(engine.pause().paused_at().is_none());
    let held_at = now_ms();
    engine.pause().hold_for_person(held_at);
    let paused_at = engine.pause().paused_at().expect("explicit hold");
    for _ in 0..2 {
        let mut inner = engine.inner.lock().await;
        let error = engine
            .gate(&mut inner, &ctx(None, None), &need, now_ms())
            .await
            .unwrap_err();
        assert_eq!(error.code(), "screen_paused");
        assert!(error.nothing_sent());
    }
    assert_eq!(
        *desk.resume_asked.lock().unwrap(),
        vec![paused_at, paused_at]
    );
    desk.resumed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut inner = engine.inner.lock().await;
    engine
        .gate(&mut inner, &ctx(None, None), &need, now_ms())
        .await
        .unwrap();
    assert!(!engine.pause().is_paused());
}

/// A Resume approved on one conversation's request lifts the pause for another's call.
#[tokio::test]
async fn a_resume_on_any_conversation_lifts_the_pause_for_all() {
    let desk = Arc::new(Desk::default());
    let engine = CuaAppEngine::new(None, None, desk.clone());
    let now = now_ms();
    {
        let mut inner = engine.inner.lock().await;
        engine
            .gate(&mut inner, &ctx(None, None), &AppNeed::None, now)
            .await
            .unwrap();
    }
    engine.pause().hold_for_person(now_ms());
    assert!(engine.pause().is_paused());
    let mut other = ctx(None, None);
    other.thread = ThreadId::new("thread-b");
    other.run_id = RunId::new("run-b");
    let mut inner = engine.inner.lock().await;
    let error = engine
        .gate(&mut inner, &ctx(None, None), &AppNeed::None, now_ms())
        .await
        .unwrap_err();
    assert_eq!(error.code(), "screen_paused");
    *desk.resumed_on.lock().unwrap() = Some("thread-a".into());
    engine
        .gate(&mut inner, &other, &AppNeed::None, now_ms())
        .await
        .unwrap();
    assert!(!engine.pause().is_paused());
}
