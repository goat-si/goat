//! The `screen.phone()` contract seen from a cell or the engine: calls that used to abort a cell,
//! act on the wrong element or ignore an argument now answer what they did.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{RunId, ThreadId};
use goat2_phone::{Goat2PhoneAdapter, MockPhoneDriver};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use super::*;
use crate::screen::child::CellRequest;
use crate::screen::supervisor::Supervisor;

const DEVICE: &str = "sim-contract";
const HOME_APP: &str = "com.example.home";
const NEXT_APP: &str = "com.example.next";

fn ctx(device: &str, epoch: u64, left: Duration) -> PhoneCallCtx {
    PhoneCallCtx {
        thread: ThreadId::new("t-contract"),
        run_id: RunId::new("run-contract"),
        turn_id: "turn-1".into(),
        cell_id: "cell-1".into(),
        call_id: 1,
        binding: Some(PhoneBinding {
            device_id: device.to_owned(),
            control_epoch: Some(epoch),
            host: None,
        }),
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + left,
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    }
}

/// Answers every phone call from `reply` and records it.
struct ScriptedEngine {
    reply: fn(PhoneMethod) -> PhoneReply,
    calls: Mutex<Vec<(PhoneMethod, Value)>>,
}

impl ScriptedEngine {
    fn new(reply: fn(PhoneMethod) -> PhoneReply) -> Arc<Self> {
        Arc::new(Self {
            reply,
            calls: Mutex::new(Vec::new()),
        })
    }

    fn args_of(&self, method: PhoneMethod) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| *m == method)
            .map(|(_, args)| args.clone())
            .collect()
    }
}

#[async_trait::async_trait]
impl PhoneEngine for ScriptedEngine {
    async fn readiness(&self, _thread: &ThreadId) -> PhoneReadiness {
        PhoneReadiness::Ready
    }

    async fn call(
        &self,
        _ctx: PhoneCallCtx,
        method: PhoneMethod,
        args: Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.calls.lock().unwrap().push((method, args));
        if method == PhoneMethod::PhoneBind {
            return Ok(reply(
                json!({ "deviceId": DEVICE, "binding": { "deviceId": DEVICE, "controlEpoch": null } }),
                Effect::NotSent,
            ));
        }
        Ok((self.reply)(method))
    }

    async fn emergency_stop_all(&self) -> Value {
        json!({})
    }
}

fn reply(value: Value, effect: Effect) -> PhoneReply {
    PhoneReply {
        value,
        effect,
        image: None,
    }
}

async fn run_cell(engine: Arc<dyn PhoneEngine>, code: &str) -> Value {
    let supervisor = Supervisor::new(crate::screen::test_support::ensure_helper())
        .with_phone_engine(Some(engine));
    let request = CellRequest {
        run_id: "run-1",
        turn_id: "turn-1",
        cell_id: "cell-contract",
        code,
        reset: false,
        limits: json!({}),
        wall_ms: 30_000,
        mode: crate::screen::goat_port::CellMode::Screen,
        code_ctx: None,
        binding_hints: crate::screen::ScreenBindingHints::empty(),
        upload_roots: &[],
        brain_deadline: None,
    };
    supervisor
        .run(supervisor.admit("t-contract").unwrap(), request)
        .await
        .unwrap()
        .frame
}

#[tokio::test]
async fn release_control_runs_in_a_halted_cell_and_not_run_asks_for_a_new_cell() {
    let engine = ScriptedEngine::new(|method| match method {
        PhoneMethod::PhoneBatch => reply(
            json!({ "halted": true, "haltReason": "app_switched" }),
            Effect::Started,
        ),
        _ => reply(json!({ "released": true }), Effect::Started),
    });
    let frame = run_cell(
        engine.clone(),
        r#"
            const phone = await screen.phone();
            await phone.batch([{ method: 'press', args: { button: 'home' } }]);
            let tap;
            try { await phone.tap({ x: 1, y: 2 }); }
            catch (e) { tap = { code: e.code, nothingSent: e.nothingSent, nextStep: e.nextStep }; }
            const released = await phone.releaseControl();
            return { tap, released };
        "#,
    )
    .await;
    assert_eq!(frame["status"], "completed", "{frame}");
    assert_eq!(frame["value"]["tap"]["code"], "not_run", "{frame}");
    assert_eq!(frame["value"]["tap"]["nothingSent"], json!(true));
    let next_step = frame["value"]["tap"]["nextStep"].as_str().unwrap();
    assert!(next_step.contains("new cell"), "{next_step}");
    assert!(next_step.contains("phone.observe()"), "{next_step}");
    assert!(!next_step.contains("window"), "{next_step}");
    assert_eq!(frame["value"]["released"]["released"], json!(true));
    assert!(engine.args_of(PhoneMethod::PhoneTap).is_empty());
    assert_eq!(engine.args_of(PhoneMethod::PhoneReleaseControl).len(), 1);
}

#[tokio::test]
async fn fill_secret_leaves_an_omitted_mode_to_the_host() {
    let engine = ScriptedEngine::new(|_| reply(json!({}), Effect::Started));
    let frame = run_cell(
        engine.clone(),
        r#"
            const phone = await screen.phone();
            await phone.fillSecret('vault.item');
            await phone.fillSecret('vault.item', undefined, '@e2');
            await phone.fillSecret('vault.item', 'keypad');
            try { await phone.fillSecret('vault.item', null); return 'accepted'; }
            catch (e) { return e.code; }
        "#,
    )
    .await;
    assert_eq!(frame["value"], "invalid_argument", "{frame}");
    assert_eq!(
        engine.args_of(PhoneMethod::PhoneFillSecret),
        [
            json!({ "handle": "vault.item" }),
            json!({ "handle": "vault.item", "refId": "@e2" }),
            json!({ "handle": "vault.item", "mode": "keypad" }),
        ]
    );
}

#[tokio::test]
async fn tap_after_a_scroll_match_pins_the_scrolls_snapshot() {
    let engine = ScriptedEngine::new(|method| match method {
        PhoneMethod::PhoneObserve => reply(
            json!({ "snapshotId": "snap_old", "elements": [] }),
            Effect::NotSent,
        ),
        PhoneMethod::PhoneScrollUntilVisible => reply(
            json!({ "found": true, "matchedRef": "@e7", "snapshotId": "snap_scroll" }),
            Effect::Started,
        ),
        _ => reply(json!({}), Effect::Started),
    });
    let frame = run_cell(
        engine.clone(),
        r#"
            const phone = await screen.phone();
            await phone.observe();
            const hit = await phone.scrollUntilVisible({ targetText: 'Row' });
            await phone.tap(hit.matchedRef);
        "#,
    )
    .await;
    assert_eq!(frame["status"], "completed", "{frame}");
    assert_eq!(
        engine.args_of(PhoneMethod::PhoneTap),
        [json!({ "ref": "@e7", "snapshotId": "snap_scroll" })]
    );
}

/// What the fake sidecar shows and what was sent to it.
struct Daemon {
    /// The app in front, as the live screen reports it.
    front: String,
    /// The app `openApp` really brings to the front.
    opens: String,
    native_scroll: Value,
    acts: Vec<String>,
}

struct SidecarEngine {
    engine: Goat2PhoneEngine,
    daemon: Arc<Mutex<Daemon>>,
    _dir: tempfile::TempDir,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for SidecarEngine {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl SidecarEngine {
    async fn call(&self, method: PhoneMethod, args: Value) -> Result<PhoneReply, PhoneError> {
        self.engine
            .call(ctx(DEVICE, 1, Duration::from_secs(30)), method, args)
            .await
    }

    /// Observes the home screen, then runs `steps` as one batch.
    async fn batch_after_observe(&self, steps: Value) -> Value {
        self.call(PhoneMethod::PhoneObserve, json!({}))
            .await
            .unwrap();
        self.call(PhoneMethod::PhoneBatch, json!({ "steps": steps }))
            .await
            .unwrap()
            .value
    }

    fn acts(&self) -> Vec<String> {
        self.daemon.lock().unwrap().acts.clone()
    }
}

fn daemon_answer(daemon: &mut Daemon, method: &str, params: &Value) -> Value {
    let done = |snapshot: Value, detail: Value| {
        json!({ "ok": true, "result": {
            "verdict": "confirmed", "effect": "done", "snapshotId": snapshot,
            "errorCode": null, "nothingSent": false, "detail": detail,
        }})
    };
    match method {
        "status" => json!({ "ok": true, "result": { "capabilities": {
            "foregroundBinding": true, "tapPoint": true,
        }}}),
        "observe" => done(
            json!("snap_live"),
            json!({
                "deviceId": DEVICE, "platform": "ios_simulator", "snapshotId": "snap_live",
                "foregroundBundle": daemon.front, "locked": false,
                "secureScreenDetected": false, "privacyCurtainActive": false,
                "surfaceAttested": true, "viewportWidth": 400.0, "viewportHeight": 800.0,
                "elements": [{
                    "elementRef": { "snapshotId": "snap_live", "refId": "@e1" },
                    "role": "button", "label": "Ready", "enabled": true, "isSecure": false,
                    "bounds": { "x": 10.0, "y": 100.0, "width": 200.0, "height": 40.0 },
                }],
            }),
        ),
        "scroll_until_visible" => daemon.native_scroll.clone(),
        "act" => {
            let kind = params["command"]["type"].as_str().unwrap_or("?").to_owned();
            if kind == "open_app" {
                daemon.front = daemon.opens.clone();
            }
            daemon.acts.push(kind);
            done(Value::Null, json!({}))
        }
        "tap_point" => {
            daemon.acts.push("tap_point".to_owned());
            done(Value::Null, json!({ "method": "phone.tapPoint" }))
        }
        _ => json!({ "ok": false, "error": { "code": "method_not_found", "message": "unknown" } }),
    }
}

fn sidecar_engine(opens: &str, native_scroll: Value) -> SidecarEngine {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("contract.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let daemon = Arc::new(Mutex::new(Daemon {
        front: HOME_APP.to_owned(),
        opens: opens.to_owned(),
        native_scroll,
        acts: Vec::new(),
    }));
    let state = Arc::clone(&daemon);
    let task = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .unwrap_or(0)
                == 0
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let mut out = daemon_answer(
                &mut state.lock().unwrap(),
                req["method"].as_str().unwrap_or(""),
                &req["params"],
            );
            out["id"] = req["id"].clone();
            let mut out = out.to_string();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });
    SidecarEngine {
        engine: Goat2PhoneEngine::with_access_policy(
            Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock)),
            Arc::new(AllowAllPhonePolicy),
        ),
        daemon,
        _dir: dir,
        task,
    }
}

#[tokio::test]
async fn scroll_until_visible_replies_carry_the_match_snapshot_and_a_miss_reason() {
    let hit = sidecar_engine(
        NEXT_APP,
        json!({ "ok": true, "result": {
            "verdict": "confirmed", "effect": "done", "snapshotId": "snap_scroll",
            "errorCode": null, "nothingSent": false,
            "detail": { "found": true, "matchedRef": "@e7", "swipesPerformed": 1 },
        }}),
    );
    let args = json!({ "targetText": "Row" });
    let got = hit
        .call(PhoneMethod::PhoneScrollUntilVisible, args.clone())
        .await
        .unwrap();
    assert_eq!(got.value["snapshotId"], "snap_scroll", "{}", got.value);

    let miss = sidecar_engine(
        NEXT_APP,
        json!({ "ok": true, "result": {
            "verdict": "refused", "effect": "done", "snapshotId": "snap_scroll",
            "errorCode": "scroll_at_edge", "nothingSent": false,
            "detail": { "swipesPerformed": 3 },
        }}),
    );
    let got = miss
        .call(PhoneMethod::PhoneScrollUntilVisible, args)
        .await
        .expect("a miss is a result, so the cell goes on");
    assert_eq!(got.effect, Effect::Started);
    assert_eq!(got.value["found"], json!(false));
    assert_eq!(got.value["reason"], "scroll_at_edge");
    assert!(
        got.value.get("snapshotId").is_none(),
        "a miss never re-pins older @eN refs: {}",
        got.value
    );
}

#[tokio::test]
async fn batch_of_open_app_then_wait_for_completes() {
    let side = sidecar_engine(NEXT_APP, Value::Null);
    let got = side
        .batch_after_observe(json!([
            { "method": "open_app", "args": { "bundleId": NEXT_APP } },
            { "method": "wait_for", "args": { "text": "Ready", "timeoutMs": 2000 } },
            { "method": "tap", "args": { "x": 20, "y": 110 } },
        ]))
        .await;
    assert_eq!(got["halted"], json!(false), "{got}");
    assert_eq!(got["completedSteps"], json!(3));
    assert_eq!(side.acts(), ["open_app", "tap_point"]);
}

#[tokio::test]
async fn batch_input_after_open_app_is_still_guarded_by_the_foreground() {
    // Another app came to the front: the wait reads it, so the input after it is refused.
    let side = sidecar_engine("com.example.other", Value::Null);
    let got = side
        .batch_after_observe(json!([
            { "method": "open_app", "args": { "bundleId": NEXT_APP } },
            { "method": "wait_for", "args": { "text": "Ready", "timeoutMs": 2000 } },
            { "method": "tap", "args": { "x": 20, "y": 110 } },
        ]))
        .await;
    assert_eq!(got["haltReason"], "app_switched", "{got}");
    assert_eq!(got["haltedAtStep"], json!(2));
    assert_eq!(side.acts(), ["open_app"]);

    // No step observed the new app: the adapter's live check refuses the input.
    let side = sidecar_engine(NEXT_APP, Value::Null);
    let got = side
        .batch_after_observe(json!([
            { "method": "open_app", "args": { "bundleId": NEXT_APP } },
            { "method": "tap", "args": { "x": 20, "y": 110 } },
        ]))
        .await;
    assert_eq!(got["haltReason"], "foreground_changed", "{got}");
    assert_eq!(side.acts(), ["open_app"]);
}

async fn mock_engine() -> (Goat2PhoneEngine, Arc<MockPhoneDriver>, u64) {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let adapter = Arc::new(adapter);
    let lease = adapter
        .claim_control("mock-ios-01", "contract-test")
        .await
        .unwrap();
    let engine = Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AllowAllPhonePolicy));
    engine
        .call(
            ctx("mock-ios-01", lease.control_epoch, Duration::from_secs(30)),
            PhoneMethod::PhoneObserve,
            json!({}),
        )
        .await
        .unwrap();
    (engine, driver, lease.control_epoch)
}

#[tokio::test]
async fn tap_hold_is_refused_on_a_ref_and_honoured_on_a_point() {
    let (engine, driver, epoch) = mock_engine().await;
    let tap = |args: Value, left_secs: u64| {
        engine.call(
            ctx("mock-ios-01", epoch, Duration::from_secs(left_secs)),
            PhoneMethod::PhoneTap,
            args,
        )
    };
    let mut bad = vec![json!({ "ref": "@e2", "holdMs": 600 })];
    for hold in [
        json!(0),
        json!(10_001),
        json!("600"),
        json!(1.5),
        Value::Null,
    ] {
        bad.push(json!({ "x": 20, "y": 30, "holdMs": hold }));
    }
    for args in bad {
        let err = tap(args.clone(), 30).await.expect_err(&args.to_string());
        assert_eq!(err.code(), "invalid_argument", "{args}");
        assert_eq!(err.effect(), Effect::NotSent, "{args}");
    }
    // A hold that cannot end inside the cell is not started.
    let err = tap(json!({ "x": 20, "y": 30, "holdMs": 5_000 }), 5)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "deadline_exceeded");
    assert_eq!(err.effect(), Effect::NotSent);
    assert!(driver.tapped_refs().is_empty());
    assert!(driver.live_input_events().is_empty());

    tap(json!({ "x": 20, "y": 30, "holdMs": 600 }), 30)
        .await
        .unwrap();
    let at = driver.live_input_instants();
    assert_eq!(at.len(), 2, "touch begin and touch end");
    let held = at[1].duration_since(at[0]);
    assert!(held >= Duration::from_millis(600), "held only {held:?}");
}

#[tokio::test]
async fn gesture_arguments_of_the_wrong_kind_or_range_are_refused_unsent() {
    let (engine, _driver, epoch) = mock_engine().await;
    let with = |method: PhoneMethod, key: &str, value: Value| {
        let mut args = match method {
            PhoneMethod::PhoneScrollUntilVisible => json!({ "targetText": "Row" }),
            PhoneMethod::PhonePinch => json!({ "centerX": 10, "centerY": 20, "scale": 2 }),
            _ => json!({ "centerX": 10, "centerY": 20, "angleRadians": 1 }),
        };
        args[key] = value;
        (method, args)
    };
    let scroll = |key, value| with(PhoneMethod::PhoneScrollUntilVisible, key, value);
    let pinch = |key, value| with(PhoneMethod::PhonePinch, key, value);
    let rotate = |key, value| with(PhoneMethod::PhoneRotate, key, value);
    for (method, args) in [
        scroll("maxSwipes", json!(2.5)),
        scroll("maxSwipes", json!("4")),
        scroll("maxSwipes", json!(-1)),
        scroll("maxSwipes", Value::Null),
        scroll("stepRatio", json!("0.5")),
        scroll("stepRatio", Value::Null),
        scroll("minVisibleRatio", json!(true)),
        scroll("spinnerGraceMs", json!(-5)),
        scroll("spinnerGraceMs", json!(60_001)),
        scroll("centerTarget", json!(1)),
        scroll("direction", json!(3)),
        scroll("movement", json!([])),
        scroll("targetRole", json!(9)),
        scroll("expectedForegroundBundle", json!(9)),
        pinch("durationMs", json!("fast")),
        pinch("durationMs", json!(0)),
        pinch("durationMs", Value::Null),
        pinch("spanPt", Value::Null),
        pinch("spanPt", json!(-3)),
        rotate("durationMs", json!(1.5)),
        rotate("durationMs", json!(30_001)),
        rotate("radiusPt", json!("wide")),
    ] {
        let label = format!("{method:?} {args}");
        let err = engine
            .call(
                ctx("mock-ios-01", epoch, Duration::from_secs(30)),
                method,
                args,
            )
            .await
            .expect_err(&label);
        assert_eq!(err.code(), "invalid_argument", "{label}");
        assert_eq!(err.effect(), Effect::NotSent, "{label}");
    }
}
