//! Host behaviour of app names, asserts, observe options and extended batches.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::screen::collab::HumanInputKind;
use crate::screen::phone_port::{
    AllowAllPhonePolicy, AppLimits, DenyAllPhonePolicy, Effect, Goat2PhoneEngine, PhoneBinding,
    PhoneCallCtx, PhoneEngine, PhoneError, PhoneMethod, PhoneReply, is_unchanged,
};

const DEVICE: &str = "dev-1";
const NOTES: &str = "com.example.notes.app";

type Calls = Arc<Mutex<Vec<(String, Value)>>>;

struct Phone {
    engine: Goat2PhoneEngine,
    calls: Calls,
    _dir: tempfile::TempDir,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Phone {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn png() -> String {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    bytes.extend([0, 0, 0, 1, 0, 0, 0, 1]);
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn element(n: u32, label: &str, extra: Value) -> Value {
    let mut el = json!({ "elementRef": { "snapshotId": "snap_1", "refId": format!("@e{n}") },
        "role": "button", "label": label, "value": null, "enabled": true, "isSecure": false,
        "bounds": { "x": 10.0, "y": 60.0 * f64::from(n), "width": 100.0, "height": 40.0 } });
    merge(&mut el, &extra);
    el
}

fn merge(into: &mut Value, extra: &Value) {
    for (key, value) in extra.as_object().unwrap() {
        into[key] = value.clone();
    }
}

/// A plain unlocked screen of the notes app, as a confirmed observe reply.
fn screen(params: &Value, extra: &Value) -> Value {
    let mut detail = json!({ "deviceId": DEVICE, "platform": "ios_simulator", "snapshotId": "snap_1",
        "foregroundBundle": NOTES, "locked": false, "secureScreenDetected": false,
        "privacyCurtainActive": false, "surfaceAttested": true,
        "elements": [element(1, "Continue", json!({}))] });
    if params["includeImage"] == json!(true) {
        detail["screenshotBase64"] = json!(png());
    }
    merge(&mut detail, extra);
    done(detail)
}

fn done(detail: Value) -> Value {
    json!({ "ok": true, "result": { "verdict": "confirmed", "effect": "done",
        "snapshotId": detail.get("snapshotId").cloned().unwrap_or(Value::Null),
        "errorCode": null, "nothingSent": false, "detail": detail } })
}

fn installed() -> Value {
    json!({ "ok": true, "result": { "apps": [
        { "bundleId": "com.apple.Preferences", "name": "Settings", "isFirstParty": true, "version": "1" },
        { "bundleId": NOTES, "name": "Notes", "isFirstParty": false },
        { "bundleId": "com.example.noted.app", "name": "Noted", "isFirstParty": false },
        { "bundleId": "com.apple.assistivetouchd", "name": "AssistiveTouch", "isFirstParty": true, "isHidden": true },
        { "bundleId": "com.1password.1password", "name": "Vault", "isFirstParty": false }
    ] } })
}

fn usual(method: &str, params: &Value) -> Value {
    match method {
        "status" => {
            json!({ "ok": true, "result": { "capabilities": { "foregroundBinding": true } } })
        }
        "observe" => screen(params, &json!({})),
        "list_apps" => installed(),
        "act" => done(json!({ "method": "phone.act" })),
        _ => json!({ "ok": false, "error": { "code": "method_not_found", "message": method } }),
    }
}

impl Phone {
    fn new(reply: impl Fn(&str, &Value) -> Value + Send + 'static) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sock");
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let calls = Calls::default();
        let seen = Arc::clone(&calls);
        let server = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (read, mut write) = stream.into_split();
                let mut line = String::new();
                if BufReader::new(read).read_line(&mut line).await.unwrap_or(0) == 0 {
                    continue;
                }
                let req: Value = serde_json::from_str(line.trim()).unwrap();
                let method = req["method"].as_str().unwrap_or_default().to_owned();
                let mut resp = reply(&method, &req["params"]);
                resp["id"] = req["id"].clone();
                seen.lock().unwrap().push((method, req["params"].clone()));
                let _ = write.write_all(format!("{resp}\n").as_bytes()).await;
            }
        });
        let adapter = Arc::new(goat2_phone::Goat2PhoneAdapter::with_sidecar_socket(&path));
        let engine = Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AllowAllPhonePolicy));
        Self {
            engine,
            calls,
            _dir: dir,
            server,
        }
    }

    fn sent(&self, method: &str) -> Vec<Value> {
        let calls = self.calls.lock().unwrap();
        let of_method = calls.iter().filter(|(m, _)| m == method);
        of_method.map(|(_, params)| params.clone()).collect()
    }

    /// The observations the caller asked for, without the background reads before an input.
    fn observes(&self) -> Vec<Value> {
        let mut sent = self.sent("observe");
        sent.retain(|p| p.get("background").is_none());
        sent
    }

    async fn call_with(
        &self,
        method: PhoneMethod,
        args: Value,
        tune: impl FnOnce(&mut PhoneCallCtx),
    ) -> Result<PhoneReply, PhoneError> {
        let mut ctx = PhoneCallCtx {
            thread: goat2_contracts::ThreadId::new("t-fast"),
            run_id: goat2_contracts::RunId::new("run-fast"),
            turn_id: "turn".into(),
            cell_id: "cell".into(),
            call_id: 1,
            binding: Some(PhoneBinding {
                device_id: DEVICE.into(),
                control_epoch: Some(1),
                host: None,
            }),
            target_ref: None,
            limits: AppLimits::default(),
            deadline: tokio::time::Instant::now() + Duration::from_secs(30),
            secret_requests: None,
            cursor_batch_hook: None,
            upload_roots: Default::default(),
        };
        tune(&mut ctx);
        self.engine.call(ctx, method, args).await
    }

    async fn call(&self, method: PhoneMethod, args: Value) -> Result<PhoneReply, PhoneError> {
        self.call_with(method, args, |_| {}).await
    }

    async fn observe(&self, args: Value) -> Value {
        self.call(PhoneMethod::PhoneObserve, args)
            .await
            .unwrap()
            .value
    }

    async fn batch(&self, args: Value) -> Result<PhoneReply, PhoneError> {
        self.call(PhoneMethod::PhoneBatch, args).await
    }
}

fn ids(value: &Value) -> Vec<&str> {
    let apps = value["apps"].as_array().unwrap();
    apps.iter()
        .map(|app| app["bundleId"].as_str().unwrap())
        .collect()
}

fn step(method: &str, args: Value) -> Value {
    json!({ "method": method, "args": args })
}

#[tokio::test]
async fn list_apps_filters_searches_and_marks_protected_apps() {
    let phone = Phone::new(usual);
    phone
        .engine
        .adapter()
        .guard_toggles()
        .set_block_sensitive_apps(true);
    let list = |args: Value| phone.call(PhoneMethod::PhoneListApps, args);
    let all = list(json!({})).await.unwrap();
    assert_eq!(all.effect, Effect::NotSent);
    assert_eq!(
        (all.value["total"].clone(), all.value["truncated"].clone()),
        (json!(4), json!(false))
    );
    let vault = all.value["apps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["name"] == "Vault")
        .unwrap();
    assert_eq!(vault["protected"], json!(true));
    assert_eq!(
        ids(&list(json!({ "query": "설정" })).await.unwrap().value),
        ["com.apple.Preferences"]
    );
    assert_eq!(
        ids(&list(json!({ "filter": "system" })).await.unwrap().value),
        ["com.apple.Preferences"]
    );
    assert_eq!(
        list(json!({ "filter": "user" })).await.unwrap().value["total"],
        json!(3)
    );
    assert_eq!(
        list(json!({ "filter": "all" })).await.unwrap().value["total"],
        json!(5)
    );
    for bad in [
        json!({ "filter": "mine" }),
        json!({ "query": "" }),
        json!({ "query": 1 }),
    ] {
        assert_eq!(list(bad).await.unwrap_err().code(), "invalid_argument");
    }

    let small = phone
        .call_with(PhoneMethod::PhoneListApps, json!({}), |ctx| {
            ctx.limits.return_bytes = 256
        })
        .await
        .unwrap()
        .value;
    assert_eq!(
        (small["total"].clone(), small["truncated"].clone()),
        (json!(4), json!(true))
    );
    assert!(!ids(&small).is_empty() && ids(&small).len() < 4);
    assert!(json!({ "result": { "v": small } }).to_string().len() <= 256);
}

#[tokio::test]
async fn open_app_takes_a_name_and_never_guesses() {
    let phone = Phone::new(usual);
    let open = |target: &str| phone.call(PhoneMethod::PhoneOpenApp, json!({ "bundleId": target }));
    let reply = open("설정").await.unwrap();
    assert_eq!(reply.effect, Effect::Started);
    assert_eq!(reply.value["bundleId"], "com.apple.Preferences");
    assert_eq!(
        reply.value["resolvedFrom"],
        json!({ "query": "설정", "name": "Settings", "matchedBy": "alias" })
    );
    assert!(
        phone.sent("act")[0]
            .to_string()
            .contains("com.apple.Preferences")
    );

    for (target, code, first) in [
        ("Not", "ambiguous_app", Some("com.example.noted.app")),
        ("Setings", "app_not_found", Some("com.apple.Preferences")),
        ("zzz", "app_not_found", None),
    ] {
        let err = open(target).await.unwrap_err();
        assert_eq!(
            (err.code(), err.effect()),
            (code, Effect::NotSent),
            "{target}"
        );
        let found = err.app_candidates();
        assert_eq!(first.is_some(), !found.is_empty(), "{target}");
        assert!(
            first.is_none_or(|id| found.iter().any(|a| a.bundle_id == id)),
            "{target}"
        );
    }
    assert_eq!(
        phone.sent("act").len(),
        1,
        "a refused name launches nothing"
    );

    let lists = phone.sent("list_apps").len();
    open("com.example.notes.app").await.unwrap();
    assert_eq!(
        phone.sent("list_apps").len(),
        lists,
        "a full ID needs no lookup"
    );
    // Two parts may be a name, so the list is asked; an unlisted one is still tried as an ID.
    open("example.app").await.unwrap();
    assert_eq!(phone.sent("list_apps").len(), lists + 1);
}

#[tokio::test]
async fn a_phone_that_cannot_list_apps_still_opens_ids() {
    let phone = Phone::new(|method, params| match method {
        "list_apps" => {
            json!({ "ok": false, "error": { "code": "unimplemented", "message": "no" } })
        }
        _ => usual(method, params),
    });
    let err = phone
        .call(PhoneMethod::PhoneListApps, json!({}))
        .await
        .unwrap_err();
    assert_eq!(
        (err.code(), err.effect()),
        ("app_list_unavailable", Effect::NotSent)
    );
    let by_name = phone
        .call(PhoneMethod::PhoneOpenApp, json!({ "bundleId": "Notes" }))
        .await;
    assert_eq!(by_name.unwrap_err().code(), "app_list_unavailable");
    assert!(
        phone
            .call(
                PhoneMethod::PhoneOpenApp,
                json!({ "bundleId": "example.app" })
            )
            .await
            .is_ok()
    );
}

/// A phone that may not be driven now is asked nothing about its apps.
#[tokio::test]
async fn names_are_not_looked_up_while_input_is_refused() {
    let one = || json!({ "steps": [step("open_app", json!({ "bundleId": "Settings" }))] });
    for state in ["stopped", "curtained", "denied", "tainted"] {
        let phone = Phone::new(|method, params| match method {
            "act" => json!({ "ok": false, "error": { "code": "io", "message": "dropped" } }),
            _ => usual(method, params),
        });
        let mut hold = None;
        match state {
            "stopped" => {
                phone.engine.emergency_stop_all().await;
            }
            "curtained" => {
                let gate = phone.engine.adapter().privacy_curtain();
                hold = Some(gate.acquire_device_hold(DEVICE));
            }
            "denied" => phone
                .engine
                .attach_access_policy(Arc::new(DenyAllPhonePolicy)),
            _ => {
                let press = phone.call(PhoneMethod::PhonePress, json!({ "button": "volume_up" }));
                assert_eq!(press.await.unwrap_err().effect(), Effect::Unknown);
            }
        }
        let open = phone.call(PhoneMethod::PhoneOpenApp, json!({ "bundleId": "Settings" }));
        assert_eq!(open.await.unwrap_err().effect(), Effect::NotSent, "{state}");
        assert!(phone.batch(one()).await.is_err(), "{state}");
        if matches!(state, "stopped" | "curtained") {
            let list = phone.call(PhoneMethod::PhoneListApps, json!({}));
            assert_eq!(list.await.unwrap_err().effect(), Effect::NotSent, "{state}");
        }
        assert_eq!(phone.sent("list_apps").len(), 0, "{state}");
        drop(hold);
    }
}

#[tokio::test]
async fn one_screenshot_costs_one_request() {
    let phone = Phone::new(usual);
    let seen = phone.observe(json!({ "screenshot": true })).await;
    assert_eq!(seen["imageIncluded"], json!(true), "{seen}");
    let calls: Vec<String> = phone
        .calls
        .lock()
        .unwrap()
        .iter()
        .map(|(m, _)| m.clone())
        .collect();
    // The taint sync after a clean screen was there before; nothing is read before the capture.
    assert_eq!(calls, ["observe", "clear_taint"]);
    // Nothing new is sent or reported unless it was asked for.
    assert_eq!(
        phone.sent("observe")[0],
        json!({ "deviceId": DEVICE, "controlEpoch": 1, "includeImage": true, "includeScreenshot": true })
    );
    assert!(seen.get("annotated").is_none() && seen.get("unchanged").is_none());
}

#[tokio::test]
async fn marks_and_the_screen_hash_are_reported_honestly() {
    let old = Phone::new(usual);
    let seen = old.observe(json!({ "annotate": true })).await;
    assert_eq!(
        (&seen["imageIncluded"], &seen["annotated"]),
        (&json!(true), &json!(false))
    );

    let marked = |extra: Value| {
        Phone::new(move |method, params| match method {
            "observe" => {
                let mut all = json!({ "annotated": true, "dhash64": 255u64, "screenHealth": "ok" });
                merge(&mut all, &extra);
                screen(params, &all)
            }
            _ => usual(method, params),
        })
    };
    let seen = marked(json!({})).observe(json!({ "annotate": true })).await;
    assert_eq!(seen["annotated"], json!(true));
    assert_eq!(seen["dhash64"], json!("00000000000000ff"));
    assert_eq!(seen["screenHealth"], json!("ok"));

    let secure = element(2, "Password", json!({ "isSecure": true }));
    for (name, extra) in [
        ("locked", json!({ "locked": true })),
        ("password flag", json!({ "hasPasswordField": true })),
        (
            "masked",
            json!({ "maskedRegions": [{ "x": 0, "y": 0, "width": 1, "height": 1 }] }),
        ),
        ("secure element", json!({ "elements": [secure] })),
        ("odd hash", json!({ "dhash64": { "raw": 1 } })),
    ] {
        let seen = marked(extra).observe(json!({ "annotate": true })).await;
        assert!(seen.get("dhash64").is_none(), "{name}: {seen}");
        assert!(
            name == "odd hash" || seen["annotated"] == json!(false),
            "{name}: {seen}"
        );
    }
}

/// Answers `unchanged` whenever it is asked to compare.
fn comparing(method: &str, params: &Value) -> Value {
    match method {
        "observe" if params.get("ifChangedSince").is_some() => {
            let mut reply = screen(params, &json!({ "unchanged": true }));
            let detail = &mut reply["result"]["detail"];
            detail.as_object_mut().unwrap().remove("elements");
            reply
        }
        _ => usual(method, params),
    }
}

#[tokio::test]
async fn an_unchanged_screen_keeps_the_callers_observation() {
    let phone = Phone::new(comparing);
    phone.observe(json!({})).await;
    let same = phone.observe(json!({ "ifChangedSince": "snap_1" })).await;
    assert_eq!(
        (&same["unchanged"], &same["snapshotId"]),
        (&json!(true), &json!("snap_1"))
    );
    assert!(same.get("elements").is_none());
    let other = phone.observe(json!({ "ifChangedSince": "snap_0" })).await;
    assert_eq!(other["unchanged"], json!(false));
    assert!(other["elements"].is_array());
    let bad = phone
        .call(PhoneMethod::PhoneObserve, json!({ "ifChangedSince": 7 }))
        .await;
    assert_eq!(bad.unwrap_err().code(), "invalid_argument");
}

/// Only a real observation lets the agent act again after a person used the phone.
#[tokio::test]
async fn after_a_person_the_screen_is_read_in_full() {
    let phone = Phone::new(comparing);
    phone.observe(json!({})).await;
    phone.engine.note_human_input(DEVICE, HumanInputKind::Tap);
    let seen = phone.observe(json!({ "ifChangedSince": "snap_1" })).await;
    assert_eq!(seen["unchanged"], json!(false));
    assert!(
        phone
            .observes()
            .iter()
            .all(|p| p.get("ifChangedSince").is_none())
    );
}

#[tokio::test]
async fn assert_names_the_failed_condition_and_stays_silent_on_password_screens() {
    let phone = Phone::new(usual);
    let passed = phone
        .call(PhoneMethod::PhoneAssert, json!({ "text": "continue" }))
        .await
        .unwrap();
    assert_eq!(
        passed.value,
        json!({ "method": "phone.assert", "passed": true })
    );
    assert_eq!(passed.effect, Effect::NotSent);
    let err = phone
        .call(PhoneMethod::PhoneAssert, json!({ "gone": "Continue" }))
        .await
        .unwrap_err();
    assert_eq!(
        (err.code(), err.effect()),
        ("assertion_failed", Effect::NotSent)
    );
    assert_eq!(err.detail().map(|d| d.as_str()), Some("gone"));
    let err = phone
        .call(PhoneMethod::PhoneAssert, json!({}))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "invalid_argument");

    let login = Phone::new(|method, params| match method {
        "observe" => {
            let field = element(
                1,
                "Password",
                json!({ "isSecure": true, "value": "hunter2" }),
            );
            screen(params, &json!({ "elements": [field] }))
        }
        _ => usual(method, params),
    });
    for spec in [
        json!({ "text": "hunter2" }),
        json!({ "label": "Password", "value": "hunter2" }),
    ] {
        let err = login
            .call(PhoneMethod::PhoneAssert, spec)
            .await
            .unwrap_err();
        assert_eq!(err.code(), "secure_element_blocked");
        assert!(!format!("{err:?}").contains("hunter2"));
    }
}

#[tokio::test]
async fn a_batch_is_checked_whole_before_its_first_step() {
    let phone = Phone::new(usual);
    phone
        .engine
        .adapter()
        .guard_toggles()
        .set_block_sensitive_apps(true);
    let press = || step("press", json!({ "button": "volume_up" }));
    for (name, last, code) in [
        (
            "ambiguous app",
            step("open_app", json!({ "bundleId": "Not" })),
            "ambiguous_app",
        ),
        (
            "long wait",
            step("wait_for", json!({ "text": "x", "timeoutMs": 60_001 })),
            "invalid_argument",
        ),
        (
            "quiet over wait",
            step("wait_stable", json!({ "stableMs": 900, "timeoutMs": 100 })),
            "invalid_argument",
        ),
        (
            "long sleep",
            step("sleep", json!({ "ms": 5001 })),
            "invalid_argument",
        ),
        (
            "no condition",
            step("assert", json!({})),
            "invalid_argument",
        ),
        (
            "bad observe",
            step("observe", json!({ "ifChangedSince": "" })),
            "invalid_argument",
        ),
    ] {
        let err = phone
            .batch(json!({ "steps": [press(), last] }))
            .await
            .unwrap_err();
        assert_eq!(
            (err.code(), err.effect()),
            (code, Effect::NotSent),
            "{name}"
        );
    }
    for last in [
        json!({ "handle": "secret:a" }),
        json!("yes"),
        json!({ "annotate": 1 }),
    ] {
        let err = phone
            .batch(json!({ "steps": [press()], "finalObserve": last }))
            .await
            .unwrap_err();
        assert_eq!(err.code(), "invalid_argument");
    }
    let vault = step("open_app", json!({ "bundleId": "Vault" }));
    let denied = phone
        .batch(json!({ "steps": [press(), press(), vault] }))
        .await
        .unwrap();
    assert_eq!(denied.effect, Effect::NotSent);
    assert_eq!(denied.value["haltedAtStep"], json!(2));
    assert_eq!(denied.value["completedSteps"], json!(0));
    assert_eq!(denied.value["refusal"]["code"], "hard_denied_app");
    assert!(!denied.value.to_string().contains("1password"));
    assert_eq!(
        phone.sent("act").len(),
        0,
        "nothing may run before the whole batch is known good"
    );
}

#[tokio::test]
async fn a_batch_opens_by_name_asserts_sleeps_and_observes_last() {
    let phone = Phone::new(usual);
    let run = phone
        .batch(json!({
            "steps": [
                step("open_app", json!({ "bundleId": "Notes" })),
                step("wait_for", json!({ "text": "Continue" })),
                step("sleep", json!({ "ms": 20 })),
                step("assert", json!({ "text": "Continue", "foregroundBundle": NOTES })),
            ],
            "finalObserve": { "screenshot": true }
        }))
        .await
        .unwrap();
    assert_eq!(run.value["halted"], json!(false), "{}", run.value);
    assert_eq!(run.value["completedSteps"], json!(4));
    assert_eq!(
        run.value["steps"][0]["value"]["resolvedFrom"]["matchedBy"],
        "name"
    );
    let last = &run.value["finalObservation"];
    assert_eq!(last["snapshotId"], "snap_1");
    assert_eq!(run.value["imageRef"], last["imageRef"]);
    assert!(run.image.is_some());
    assert_eq!(run.effect, Effect::Started);

    let failed = json!({ "steps": [
        step("assert", json!({ "text": "Missing" })), step("press", json!({ "button": "volume_up" }))
    ], "finalObserve": true });
    let before = phone.sent("act").len();
    let halted = phone.batch(failed).await.unwrap();
    assert_eq!(halted.value["haltReason"], "assertion_failed");
    assert_eq!(halted.effect, Effect::NotSent);
    assert!(halted.value.get("finalObservation").is_none());
    assert_eq!(phone.sent("act").len(), before);
}

#[tokio::test]
async fn a_sleep_ends_with_the_cell_or_an_emergency_stop() {
    let phone = Phone::new(usual);
    let nap = json!({ "steps": [step("sleep", json!({ "ms": 5000 }))] });
    let short = phone
        .call_with(PhoneMethod::PhoneBatch, nap.clone(), |ctx| {
            ctx.deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        })
        .await
        .unwrap();
    assert_eq!(short.value["haltReason"], "deadline_exceeded");

    let stop = async {
        // discipline-allow: test-fixed-sleep the stop only has to land while the 5 s sleep step runs
        tokio::time::sleep(Duration::from_millis(50)).await;
        phone.engine.emergency_stop_all().await;
    };
    let started = std::time::Instant::now();
    let (run, ()) = tokio::join!(phone.batch(nap), stop);
    assert_eq!(run.unwrap().value["halted"], json!(true));
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "the stop must cut the sleep short"
    );
}

#[tokio::test]
async fn a_failed_closing_observation_never_hides_landed_input() {
    let pressed = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&pressed);
    let phone = Phone::new(move |method, params| match method {
        "act" => {
            flag.store(true, Ordering::SeqCst);
            usual(method, params)
        }
        "observe" if flag.load(Ordering::SeqCst) => {
            json!({ "ok": false, "error": { "code": "secure_screen_detected", "message": "no" } })
        }
        _ => usual(method, params),
    });
    let steps = json!([step("press", json!({ "button": "volume_up" }))]);
    let run = phone
        .batch(json!({ "steps": steps, "finalObserve": true }))
        .await
        .unwrap();
    assert_eq!(
        (run.effect, &run.value["halted"]),
        (Effect::Started, &json!(false))
    );
    assert_eq!(run.value["completedSteps"], json!(1));
    assert_eq!(run.value["finalObserve"]["code"], "secure_screen_detected");

    let tight = Phone::new(usual);
    let run = tight
        .call_with(
            PhoneMethod::PhoneBatch,
            json!({ "steps": steps, "finalObserve": true }),
            |ctx| ctx.limits.return_bytes = 4096,
        )
        .await
        .unwrap();
    assert_eq!(
        run.value["finalObserve"],
        json!({ "skipped": "return_budget" })
    );
    assert_eq!(tight.observes().len(), 0);
}

#[tokio::test]
async fn an_unknown_outcome_ends_the_batch_without_a_closing_observation() {
    let phone = Phone::new(|method, params| match method {
        "act" => json!({ "ok": false, "error": { "code": "io", "message": "dropped" } }),
        _ => usual(method, params),
    });
    let press = step("press", json!({ "button": "volume_up" }));
    let run = phone
        .batch(json!({ "steps": [press], "finalObserve": true }))
        .await
        .unwrap();
    assert_eq!(
        (run.effect, &run.value["haltReason"]),
        (Effect::Unknown, &json!("taint_abort"))
    );
    assert_eq!(
        phone.observes().len(),
        0,
        "an observation would clear the taint"
    );
    assert_eq!(
        phone.engine.adapter().is_tainted(DEVICE).await.ok(),
        Some(true)
    );
}

/// Refs retired by an input stay retired when the phone says nothing changed.
#[tokio::test]
async fn an_unchanged_observe_step_does_not_renew_refs() {
    let phone = Phone::new(comparing);
    phone.observe(json!({})).await;
    let run = phone
        .batch(json!({ "steps": [
            step("press", json!({ "button": "volume_up" })),
            step("observe", json!({ "ifChangedSince": "snap_1" })),
            step("tap", json!({ "ref": "@e1", "snapshotId": "snap_1" })),
        ] }))
        .await
        .unwrap();
    assert_eq!(
        run.value["steps"][1]["value"]["unchanged"],
        json!(true),
        "{}",
        run.value
    );
    assert_eq!(run.value["haltReason"], "stale_snapshot");
    assert_eq!(phone.sent("act").len(), 1);
}
/// A phone whose launch outcome is lost and whose sidecar never accepts an observation as clean.
/// "background" is what the reads of the host itself add to the screen.
fn lost_launch(background: Value, sidecar_tainted: bool) -> Phone {
    lost_launch_on(json!({}), background, sidecar_tainted)
}

fn lost_launch_on(shown: Value, background: Value, sidecar_tainted: bool) -> Phone {
    let snaps = std::sync::atomic::AtomicU64::new(0);
    Phone::new(move |method, params| match method {
        "observe" if params.get("background").is_some() => {
            let mut extra = shown.clone();
            merge(&mut extra, &background);
            screen(params, &extra)
        }
        "observe" => {
            let n = snaps.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut reply = screen(params, &shown);
            reply["result"]["snapshotId"] = json!(format!("snap-{n}"));
            reply["result"]["detail"]["snapshotId"] = json!(format!("snap-{n}"));
            reply
        }
        "act" if params["command"].to_string().contains("com.example.lost") => {
            json!({ "ok": false, "error": { "code": "launch_timeout", "message": "no answer" } })
        }
        "act" if sidecar_tainted => {
            json!({ "ok": false, "error": { "code": "tainted_session", "message": "tainted" } })
        }
        "clear_taint" => json!({ "ok": false, "error": {
            "code": "taint_clear_requires_clean_observation",
            "message": "cannot clear session taint from a locked, unknown-lock, or secure-screen observation"
        } }),
        _ => usual(method, params),
    })
}

async fn press_home(phone: &Phone) -> Result<PhoneReply, PhoneError> {
    phone
        .call(PhoneMethod::PhonePress, json!({ "button": "home" }))
        .await
}

#[tokio::test]
async fn a_fresh_observation_ends_the_taint_of_a_lost_launch() {
    let lose = json!({ "bundleId": "com.example.lost" });
    let phone = lost_launch(json!({}), false);
    phone.observe(json!({})).await;
    let lost = phone.call(PhoneMethod::PhoneOpenApp, lose.clone()).await;
    assert!(
        !matches!(&lost, Ok(reply) if reply.effect != Effect::Unknown),
        "the launch outcome is unknown: {lost:?}"
    );
    let refused = press_home(&phone).await.unwrap_err();
    assert_eq!(refused.code(), "tainted_session");
    let seen = phone.observe(json!({})).await;
    assert!(seen.get("sessionTainted").is_none(), "{seen}");
    press_home(&phone).await.expect("the taint is gone");

    // Its own second read must prove the screen clear, and the observation says when it did not.
    for unclear in [
        json!({ "locked": null }),
        json!({ "locked": true }),
        json!({ "secureScreenDetected": true }),
        json!({ "privacyCurtainActive": true }),
        json!({ "surfaceAttested": null }),
        json!({ "secureOverlayDetected": true }),
        // A newer sidecar says itself that it still holds a taint.
        json!({ "tainted": true }),
    ] {
        let phone = lost_launch(unclear.clone(), false);
        phone.observe(json!({})).await;
        let _ = phone.call(PhoneMethod::PhoneOpenApp, lose.clone()).await;
        let seen = phone.observe(json!({})).await;
        assert_eq!(seen["sessionTainted"], json!(true), "{unclear}: {seen}");
        assert_eq!(
            seen["taintReason"], "taint_clear_requires_clean_observation",
            "{unclear}"
        );
        let refused = press_home(&phone).await.unwrap_err();
        assert_eq!(refused.code(), "tainted_session", "{unclear}");
    }

    // A sidecar that holds a taint of its own still refuses the input, and from then on the
    // observation says so instead of looking clean.
    let phone = lost_launch(json!({}), true);
    phone.observe(json!({})).await;
    let _ = phone.call(PhoneMethod::PhoneOpenApp, lose).await;
    phone.observe(json!({})).await;
    for _ in 0..2 {
        let refused = press_home(&phone).await.unwrap_err();
        assert_eq!(refused.code(), "tainted_session");
        assert!(refused.nothing_sent());
        let seen = phone.observe(json!({})).await;
        assert_eq!(seen["sessionTainted"], json!(true), "{seen}");
    }
    assert_eq!(
        phone.sent("act").len(),
        2,
        "one launch and one refused press"
    );
}

/// A masked password field is neither a lock nor a secure screen: the rest of the screen stays
/// usable after a lost launch. Typing into the field is the driver's refusal, tainted or not.
#[tokio::test]
async fn a_password_field_does_not_keep_the_session_tainted() {
    let form = json!({ "hasPasswordField": true, "maskedRegions": [{ "x": 1, "y": 200, "width": 90, "height": 30 }],
        "elements": [
            element(1, "Continue", json!({})),
            element(2, "Password", json!({ "role": "textfield", "isSecure": true })),
        ] });
    let lose = json!({ "bundleId": "com.example.lost" });
    let phone = lost_launch_on(form.clone(), json!({}), false);
    phone.observe(json!({})).await;
    let _ = phone.call(PhoneMethod::PhoneOpenApp, lose.clone()).await;
    let seen = phone.observe(json!({})).await;
    assert!(seen.get("sessionTainted").is_none(), "{seen}");
    let tap = json!({ "ref": "@e1", "snapshotId": seen["snapshotId"] });
    phone
        .call(PhoneMethod::PhoneTap, tap)
        .await
        .expect("an ordinary button works beside a password field");

    // When the driver keeps its own taint there, the reply names the field as the cause.
    let phone = lost_launch_on(form, json!({}), true);
    phone.observe(json!({})).await;
    let _ = phone.call(PhoneMethod::PhoneOpenApp, lose).await;
    phone.observe(json!({})).await;
    let _ = press_home(&phone).await;
    let seen = phone.observe(json!({})).await;
    assert_eq!(seen["taintReason"], "password_field_visible", "{seen}");
}

/// Only the sidecar's verdict on the observation is overruled, no other failure to clear.
#[tokio::test]
async fn another_failure_to_clear_keeps_the_taint() {
    let phone = Phone::new(|method, params| match method {
        "observe" => {
            let mut reply = screen(params, &json!({}));
            let snapshot = format!("snap-{:?}", std::time::Instant::now());
            reply["result"]["snapshotId"] = json!(snapshot);
            reply["result"]["detail"]["snapshotId"] = json!(snapshot);
            reply
        }
        "act" => json!({ "ok": false, "error": { "code": "io", "message": "dropped" } }),
        "clear_taint" => json!({ "ok": false, "error": { "code": "internal", "message": "no" } }),
        _ => usual(method, params),
    });
    phone.observe(json!({})).await;
    assert_eq!(
        press_home(&phone).await.unwrap_err().effect(),
        Effect::Unknown
    );
    let seen = phone.observe(json!({})).await;
    assert_eq!(seen["taintReason"], "taint_clear_failed", "{seen}");
}

#[tokio::test]
async fn a_bad_swipe_stops_the_batch_before_its_first_step() {
    let swipe = |extra: Value| {
        let mut args = json!({ "startX": 10, "startY": 10, "endX": 10, "endY": 90 });
        merge(&mut args, &extra);
        step("swipe", args)
    };
    let press = || step("press", json!({ "button": "volume_up" }));
    let phone = Phone::new(usual);
    for bad in [
        json!({ "motion": "zig" }),
        json!({ "motion": 1 }),
        json!({ "edge": "corner" }),
        json!({ "durationMs": "fast" }),
        json!({ "durationMs": 0 }),
    ] {
        let run = phone
            .batch(json!({ "steps": [press(), swipe(bad.clone())] }))
            .await;
        assert_eq!(run.unwrap_err().code(), "invalid_argument", "{bad}");
    }
    assert!(phone.sent("act").is_empty(), "nothing may be sent");
}

/// A closing read that outlasts the cell is given up in time to report the steps that ran.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn a_slow_closing_observation_is_given_up_before_the_cell_ends() {
    let (release, held) = std::sync::mpsc::channel::<()>();
    let held = Mutex::new(held);
    let phone = Phone::new(move |method, params| {
        if method == "observe" {
            let wait = || held.lock().unwrap().recv_timeout(Duration::from_secs(20));
            let _ = tokio::task::block_in_place(wait);
        }
        usual(method, params)
    });
    let nap = json!({ "steps": [step("sleep", json!({ "ms": 1 }))], "finalObserve": true });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let run = phone
        .call_with(PhoneMethod::PhoneBatch, nap, |ctx| ctx.deadline = deadline)
        .await
        .unwrap();
    // discipline-allow: test-wall-clock answering before the cell deadline is the contract under test
    assert!(tokio::time::Instant::now() < deadline, "too late to report");
    drop(release);
    assert_eq!(run.value["halted"], json!(false));
    assert_eq!(run.value["completedSteps"], json!(1));
    assert_eq!(run.value["finalObserve"]["code"], "deadline_exceeded");
    assert!(run.value.get("finalObservation").is_none());
}

/// `skipUnchanged` leaves out only the picture: its reply is an observation in every other way, and
/// must not be taken for the reply that keeps an earlier snapshot.
#[tokio::test]
async fn an_observation_without_its_unchanged_picture_still_counts() {
    let phone = Phone::new(comparing);
    let shot = json!({ "screenshot": true, "skipUnchanged": true });
    phone.observe(shot.clone()).await;
    let seen = phone.observe(shot).await;
    assert_eq!(seen["unchanged"], json!(true), "{seen}");
    assert!(seen["unchangedFromImageRef"].is_string(), "{seen}");
    assert!(!is_unchanged(&seen), "it brings its own elements: {seen}");
    let kept = phone.observe(json!({ "ifChangedSince": "snap_1" })).await;
    assert!(is_unchanged(&kept), "{kept}");
}
