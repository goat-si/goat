//! Host-level tests for the phone wait / pressKey / releaseHid handlers, through
//! [`Goat2PhoneEngine::call`] on the in-process mock device.

use std::sync::Arc;
use std::time::Duration;

use goat2_phone::{
    ActionEffect, BoundingBox, CommandReceipt, CommandVerdict, ElementRef, Goat2PhoneAdapter,
    MockPhoneDriver, ObservedElement, SnapshotId,
};
use serde_json::json;

use super::map_wait_receipt;
use crate::screen::phone_port::{
    AllowAllPhonePolicy, AppLimits, Effect, Goat2PhoneEngine, PhoneBinding, PhoneCallCtx,
    PhoneEngine, PhoneMethod,
};

const DEVICE: &str = "mock-ios-01";

fn element(ref_id: &str, label: &str) -> ObservedElement {
    ObservedElement {
        element_ref: ElementRef::new(SnapshotId::new("s").unwrap(), ref_id).unwrap(),
        role: "button".to_owned(),
        label: label.to_owned(),
        value: None,
        bounds: BoundingBox {
            x: 10.0,
            y: 10.0,
            width: 100.0,
            height: 40.0,
        },
        enabled: true,
        is_secure: false,
    }
}

async fn setup(
    unlocked: bool,
) -> (
    Goat2PhoneEngine,
    Arc<Goat2PhoneAdapter>,
    Arc<MockPhoneDriver>,
    u64,
) {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(!unlocked);
    let adapter = Arc::new(adapter);
    let lease = adapter
        .claim_control(DEVICE, "wait-host-test")
        .await
        .unwrap();
    let engine =
        Goat2PhoneEngine::with_access_policy(Arc::clone(&adapter), Arc::new(AllowAllPhonePolicy));
    (engine, adapter, driver, lease.control_epoch)
}

fn ctx(epoch: u64, budget: Duration) -> PhoneCallCtx {
    PhoneCallCtx {
        thread: goat2_contracts::ThreadId::new("t-wait"),
        run_id: goat2_contracts::RunId::new("run-wait"),
        turn_id: "turn-1".into(),
        cell_id: "cell-1".into(),
        call_id: 1,
        binding: Some(PhoneBinding {
            device_id: DEVICE.to_owned(),
            control_epoch: Some(epoch),
            host: None,
        }),
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + budget,
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    }
}

#[tokio::test(start_paused = true)]
async fn wait_for_returns_the_ref_without_an_effect() {
    let (engine, _adapter, driver, epoch) = setup(true).await;
    driver.set_custom_elements(Some(vec![element("@e3", "Continue")]));
    let reply = engine
        .call(
            ctx(epoch, Duration::from_secs(10)),
            PhoneMethod::PhoneWaitFor,
            json!({ "text": "continue", "timeoutMs": 2000 }),
        )
        .await
        .expect("waitFor finds the text");
    assert_eq!(reply.value["refId"], json!("@e3"));
    assert_eq!(reply.effect, Effect::NotSent);
}

#[tokio::test(start_paused = true)]
async fn wait_timeout_is_not_sent_and_clamped_to_the_cell_deadline() {
    let (engine, _adapter, _driver, epoch) = setup(true).await;
    let err = engine
        .call(
            ctx(epoch, Duration::from_secs(10)),
            PhoneMethod::PhoneWaitFor,
            json!({ "text": "never on screen", "timeoutMs": 300 }),
        )
        .await
        .expect_err("times out");
    assert_eq!(
        (err.code(), err.effect()),
        ("wait_timeout", Effect::NotSent)
    );

    // A 60 s request in a cell with 2 s left ends by the deadline less the 500 ms margin.
    let started = tokio::time::Instant::now();
    let err = engine
        .call(
            ctx(epoch, Duration::from_secs(2)),
            PhoneMethod::PhoneWaitFor,
            json!({ "text": "never on screen", "timeoutMs": 60000 }),
        )
        .await
        .expect_err("times out at the clamp");
    assert_eq!(err.code(), "wait_timeout");
    assert!(
        started.elapsed() <= Duration::from_millis(1_500),
        "{:?}",
        started.elapsed()
    );

    let err = engine
        .call(
            ctx(epoch, Duration::from_millis(400)),
            PhoneMethod::PhoneWaitGone,
            json!({ "text": "x" }),
        )
        .await
        .expect_err("no time left");
    assert_eq!(
        (err.code(), err.effect()),
        ("deadline_exceeded", Effect::NotSent)
    );
}

#[tokio::test(start_paused = true)]
async fn wait_gone_on_a_locked_phone_is_inconclusive() {
    let (engine, _adapter, _driver, epoch) = setup(false).await;
    let err = engine
        .call(
            ctx(epoch, Duration::from_secs(10)),
            PhoneMethod::PhoneWaitGone,
            json!({ "text": "this is not shown", "timeoutMs": 1000 }),
        )
        .await
        .expect_err("a locked screen cannot prove absence");
    assert_eq!(
        (err.code(), err.effect()),
        ("wait_inconclusive", Effect::NotSent)
    );
}

#[tokio::test(start_paused = true)]
async fn waits_refuse_under_the_privacy_curtain() {
    let (engine, adapter, driver, epoch) = setup(true).await;
    driver.set_custom_elements(Some(vec![element("@e3", "Continue")]));
    adapter.privacy_curtain().set_global_curtain(true);
    let err = engine
        .call(
            ctx(epoch, Duration::from_secs(10)),
            PhoneMethod::PhoneWaitFor,
            json!({ "text": "continue" }),
        )
        .await
        .expect_err("curtain");
    assert_eq!(
        (err.code(), err.effect()),
        ("privacy_curtain_active", Effect::NotSent)
    );
}

#[tokio::test(start_paused = true)]
async fn wait_arguments_are_checked_before_anything_runs() {
    let (engine, _adapter, _driver, epoch) = setup(true).await;
    for (method, args) in [
        (PhoneMethod::PhoneWaitFor, json!({ "text": "" })),
        (
            PhoneMethod::PhoneWaitFor,
            json!({ "text": "x".repeat(257) }),
        ),
        (
            PhoneMethod::PhoneWaitGone,
            json!({ "text": "ok", "timeoutMs": 0 }),
        ),
        (
            PhoneMethod::PhoneWaitGone,
            json!({ "text": "ok", "timeoutMs": 60001 }),
        ),
        (PhoneMethod::PhoneWaitStable, json!({ "stableMs": 20 })),
        (
            PhoneMethod::PhoneWaitStable,
            json!({ "stableMs": 2000, "timeoutMs": 1000 }),
        ),
        (
            PhoneMethod::PhoneWaitStable,
            json!({ "ignore": { "refs": ["not-a-ref"] } }),
        ),
        (
            PhoneMethod::PhoneWaitStable,
            json!({ "ignore": { "unknown": ["x"] } }),
        ),
        (PhoneMethod::PhonePressKey, json!({ "key": "" })),
        (PhoneMethod::PhonePressKey, json!({ "key": "k".repeat(65) })),
    ] {
        let err = engine
            .call(ctx(epoch, Duration::from_secs(10)), method, args.clone())
            .await
            .expect_err("invalid");
        assert_eq!(err.code(), "invalid_argument", "{method:?} {args}");
        assert_eq!(err.effect(), Effect::NotSent);
    }
}

#[tokio::test(start_paused = true)]
async fn wait_stable_press_key_and_release_hid_reach_the_device() {
    let (engine, _adapter, driver, epoch) = setup(true).await;
    let stable = engine
        .call(
            ctx(epoch, Duration::from_secs(10)),
            PhoneMethod::PhoneWaitStable,
            json!({ "stableMs": 100, "timeoutMs": 1000 }),
        )
        .await
        .expect("waitStable");
    assert_eq!(stable.effect, Effect::NotSent);

    let pressed = engine
        .call(
            ctx(epoch, Duration::from_secs(10)),
            PhoneMethod::PhonePressKey,
            json!({ "key": "enter" }),
        )
        .await
        .expect("pressKey");
    assert_eq!(pressed.effect, Effect::Started);

    let before = driver.release_hid_count();
    let released = engine
        .call(
            ctx(epoch, Duration::from_secs(10)),
            PhoneMethod::PhoneReleaseHid,
            json!({}),
        )
        .await
        .expect("releaseHid");
    assert_eq!(released.effect, Effect::Started);
    assert_eq!(driver.release_hid_count(), before + 1);
}

/// A wait sends no input: an outcome the device could not confirm maps to a not-sent refusal, never
/// to an unknown effect that would abort and taint the cell.
#[test]
fn unverified_wait_outcomes_never_report_an_unknown_effect() {
    for (verdict, effect) in [
        (CommandVerdict::Unverifiable, ActionEffect::Unknown),
        (CommandVerdict::Confirmed, ActionEffect::Unknown),
        (CommandVerdict::Refused, ActionEffect::Done),
    ] {
        let err = map_wait_receipt(CommandReceipt {
            verdict,
            effect,
            snapshot_id: None,
            error_code: Some("unknown_outcome".to_owned()),
            nothing_sent: false,
            detail: json!({}),
        })
        .expect_err("not confirmed");
        assert_eq!(
            (err.code(), err.effect()),
            ("wait_unverified", Effect::NotSent),
            "{verdict:?} {effect:?}"
        );
    }
    let err = map_wait_receipt(CommandReceipt {
        verdict: CommandVerdict::Refused,
        effect: ActionEffect::NotSent,
        snapshot_id: None,
        error_code: Some("wait_inconclusive".to_owned()),
        nothing_sent: true,
        detail: json!({}),
    })
    .expect_err("refused");
    assert_eq!(
        (err.code(), err.effect()),
        ("wait_inconclusive", Effect::NotSent)
    );
}

#[tokio::test(start_paused = true)]
async fn wait_stable_refuses_under_device_curtain() {
    let (engine, adapter, _driver, epoch) = setup(true).await;
    adapter.privacy_curtain().set_device_curtain(DEVICE, true);
    let err = engine
        .call(
            ctx(epoch, Duration::from_secs(10)),
            PhoneMethod::PhoneWaitStable,
            json!({ "stableMs": 100, "timeoutMs": 1000 }),
        )
        .await
        .expect_err("waitStable must refuse under device curtain");
    assert_eq!(
        (err.code(), err.effect()),
        ("privacy_curtain_active", Effect::NotSent)
    );

    // Locked in-process device also fails closed on waitStable (explicit clear evidence required).
    let (locked_engine, _locked_adapter, _locked_driver, locked_epoch) = setup(false).await;
    let locked_err = locked_engine
        .call(
            ctx(locked_epoch, Duration::from_secs(10)),
            PhoneMethod::PhoneWaitStable,
            json!({ "stableMs": 100, "timeoutMs": 1000 }),
        )
        .await
        .expect_err("waitStable must refuse on locked device");
    assert_eq!(
        (locked_err.code(), locked_err.effect()),
        ("privacy_curtain_active", Effect::NotSent)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn issue_6589_legacy_ios_simulator_refuses_cmd_v_without_sending_and_modern_sidecar_forwards()
{
    use crate::screen::phone_port::{PhoneError, PhoneReply};
    use serde_json::Value;
    use std::sync::Mutex;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    async fn run_case(
        key_chords: bool,
        platform: &str,
        key: &str,
    ) -> (Result<PhoneReply, PhoneError>, Vec<Value>) {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("presskey-6589.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let dispatched = Arc::new(Mutex::new(Vec::new()));
        let dispatched_in_task = Arc::clone(&dispatched);
        let platform_str = platform.to_owned();
        let server = tokio::spawn(async move {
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
                let id = req["id"].clone();
                let result = match req["method"].as_str().unwrap_or("") {
                    "status" => json!({
                        "status": "ready",
                        "capabilities": {
                            "foregroundBinding": true,
                            "dispatchSecurityGuard": true,
                            "keyChords": key_chords,
                        }
                    }),
                    "observe" => serde_json::to_value(CommandReceipt {
                        verdict: CommandVerdict::Confirmed,
                        effect: ActionEffect::Done,
                        snapshot_id: Some(goat2_phone::SnapshotId::new("snap_6589").unwrap()),
                        error_code: None,
                        nothing_sent: false,
                        detail: json!({
                            "method": "phone.observe",
                            "deviceId": DEVICE,
                            "snapshotId": "snap_6589",
                            "platform": platform_str,
                            "orientation": "portrait",
                            "foregroundBundle": "com.apple.MobileSMS",
                            "locked": false,
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "elements": [],
                        }),
                    })
                    .unwrap(),
                    "act" => {
                        dispatched_in_task
                            .lock()
                            .unwrap()
                            .push(req["params"]["command"].clone());
                        serde_json::to_value(CommandReceipt {
                            verdict: CommandVerdict::Confirmed,
                            effect: ActionEffect::Done,
                            snapshot_id: None,
                            error_code: None,
                            nothing_sent: false,
                            detail: json!({ "method": "phone.pressKey", "key": req["params"]["command"]["key"] }),
                        })
                        .unwrap()
                    }
                    _ => json!({}),
                };
                let mut out = json!({ "id": id, "ok": true, "result": result }).to_string();
                out.push('\n');
                let _ = write_half.write_all(out.as_bytes()).await;
            }
        });

        let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock));
        let engine = Goat2PhoneEngine::with_access_policy(
            Arc::clone(&adapter),
            Arc::new(AllowAllPhonePolicy),
        );
        engine
            .call(
                ctx(7, Duration::from_secs(30)),
                PhoneMethod::PhoneObserve,
                json!({}),
            )
            .await
            .expect("observe succeeds");
        let res = engine
            .call(
                ctx(7, Duration::from_secs(30)),
                PhoneMethod::PhonePressKey,
                json!({ "key": key }),
            )
            .await;
        let sent = dispatched.lock().unwrap().clone();
        server.abort();
        (res, sent)
    }

    // Legacy alpha.18 iOS Simulator sidecar (keyChords: false): cmd+v must be refused before
    // sending, never pasted as literal "cmd+v", and the guidance must name phone.type (the clipboard is
    // refused by default, so it is never the way out).
    let (legacy_err, legacy_sent) = run_case(false, "ios_simulator", "cmd+v").await;
    let err = legacy_err.expect_err("legacy iOS Simulator must refuse cmd+v");
    assert_eq!(err.code(), "unsupported_key_chord");
    assert_eq!(err.effect(), Effect::NotSent);
    assert!(
        err.next_step()
            .is_some_and(|s| s.contains("phone.type") && !s.contains("phone.clipboard")),
        "next_step should name the supported entry alternative: {:?}",
        err.next_step()
    );
    assert!(
        legacy_sent.is_empty(),
        "must not send cmd+v to legacy sim: {legacy_sent:?}"
    );

    // Legacy sidecar still forwards cmd+a (supported natively) and physical iOS cmd+v.
    let (cmd_a_ok, cmd_a_sent) = run_case(false, "ios_simulator", "cmd+a").await;
    assert!(cmd_a_ok.is_ok(), "{cmd_a_ok:?}");
    assert_eq!(cmd_a_sent.len(), 1);
    let (phys_ok, phys_sent) = run_case(false, "physical_ios", "cmd+v").await;
    assert!(phys_ok.is_ok(), "{phys_ok:?}");
    assert_eq!(phys_sent.len(), 1);

    // Sidecar advertising keyChords: true forwards cmd+v directly as a real HID chord.
    let (modern_ok, modern_sent) = run_case(true, "ios_simulator", "cmd+v").await;
    assert!(modern_ok.is_ok(), "{modern_ok:?}");
    assert_eq!(modern_sent.len(), 1);
    assert_eq!(modern_sent[0]["key"], "cmd+v");
}
