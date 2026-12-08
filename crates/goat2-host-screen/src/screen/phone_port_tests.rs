use std::sync::Arc;

use goat2_contracts::screen_relay::{ScreenRelayValue, ScreenTabOutcome, ScreenTabRequest};
use goat2_phone::Goat2PhoneAdapter;
use serde_json::{Value, json};

use super::*;
use crate::screen::app_port::{AppMethod, fake::FakeApp};
use crate::screen::child::CellRequest;
use crate::screen::relay::fake::{FakeDesktop, tab};
use crate::screen::relay::{TabPort, TabRelay};
use crate::screen::supervisor::{CellResult, Supervisor};

fn helper() -> std::path::PathBuf {
    crate::screen::test_support::ensure_helper()
}

fn relay_with_fake_desktop() -> (Arc<TabRelay>, FakeDesktop) {
    let relay = Arc::new(TabRelay::with_credential(
        crate::screen::relay::new_credential(),
    ));
    relay.set_environment("env".into());
    let desktop = FakeDesktop::attach(&relay, |request| {
        Some(match request {
            ScreenTabRequest::Open { .. } => ScreenTabOutcome::Ok {
                tab_ref: Some(tab("env:t", "tab-1", 1)),
                value: None,
                truncated: false,
                receipt: None,
            },
            ScreenTabRequest::SelectTab { .. } => ScreenTabOutcome::Ok {
                tab_ref: Some(tab("env:t", "tab-1", 1)),
                value: ScreenRelayValue::new(json!({"tabId": "tab-1", "owner": "agent"})),
                truncated: false,
                receipt: None,
            },
            ScreenTabRequest::Observe { .. } => ScreenTabOutcome::Ok {
                tab_ref: None,
                value: ScreenRelayValue::new(json!({
                    "version": 1,
                    "ref": {"threadId": "env:t", "tabId": "tab-1", "generation": 1},
                    "surfaceGeneration": 1,
                    "url": "http://localhost:3000/",
                    "title": "Checkout",
                    "frames": [],
                    "elements": [
                        {"frameId": "f", "backendNodeId": 1, "parentBackendNodeId": null, "role": "button", "name": "Pay"}
                    ],
                    "truncated": false,
                    "omitted": {"total": 0, "byReason": {}},
                    "limits": {},
                    "delivery": {}
                })),
                truncated: false,
                receipt: None,
            },
            _ => ScreenTabOutcome::Ok {
                tab_ref: None,
                value: ScreenRelayValue::new(json!({"ok": true})),
                truncated: false,
                receipt: None,
            },
        })
    });
    (relay, desktop)
}

async fn run_cell(
    supervisor: &Supervisor,
    thread: &str,
    turn_id: &str,
    cell_id: &str,
    code: &str,
    limits: Value,
) -> CellResult {
    let request = CellRequest {
        run_id: "run-1",
        turn_id,
        cell_id,
        code,
        reset: false,
        limits,
        wall_ms: 30_000,
        mode: crate::screen::goat_port::CellMode::Screen,
        code_ctx: None,
        binding_hints: crate::screen::ScreenBindingHints::empty(),
        upload_roots: &[],
        brain_deadline: None,
    };
    supervisor
        .run(supervisor.admit(thread).unwrap(), request)
        .await
        .unwrap()
}

#[test]
fn phone_method_wire_names_round_trip() {
    assert_eq!(PhoneMethod::ALL.len(), 12);
    for method in PhoneMethod::ALL {
        assert_eq!(PhoneMethod::from_wire(method.wire_name()), Some(method));
        let json = serde_json::to_value(method).unwrap();
        assert_eq!(json, json!(method.wire_name()));
        assert_eq!(serde_json::from_value::<PhoneMethod>(json).unwrap(), method);
    }
    assert!(!PhoneMethod::PhoneBind.is_effecting());
    assert!(!PhoneMethod::PhoneDescribe.is_effecting());
    assert!(!PhoneMethod::PhoneObserve.is_effecting());
    assert!(PhoneMethod::PhoneTap.is_effecting());
    assert!(PhoneMethod::PhoneFillSecret.is_effecting());
    assert!(PhoneMethod::PhoneEmergencyStop.is_effecting());
}

#[tokio::test]
async fn three_surface_single_cell_executes_tab_app_and_phone_together() {
    let (relay, desktop) = relay_with_fake_desktop();
    let app = Arc::new(FakeApp::new());
    app.reply(
        AppMethod::BindApp,
        json!({"pid": 42, "windowId": 7, "appName": "Terminal"}),
        Effect::NotSent,
    );
    app.reply(
        AppMethod::BringToFront,
        json!({"ok": true}),
        Effect::Started,
    );

    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::new(adapter),
        Arc::new(AllowAllPhonePolicy),
    ));

    let supervisor = Supervisor::with_app_engine(helper(), Some(app.clone()))
        .with_tab_port(Some(relay.clone() as Arc<dyn TabPort>))
        .with_phone_engine(Some(phone_engine));

    let result = run_cell(
        &supervisor,
        "t",
        "turn-3s",
        "cell-3s",
        r#"
            const tab = await screen.openTab({ url: 'http://localhost:3000/' });
            const app = await screen.app({ window_id: 7 });
            const phone = await screen.phone();

            const tabObs = await tab.observe();
            await app.bringToFront();
            const lease = await phone.claimControl();
            const phoneObs = await phone.observe();
            const tapRes = await phone.tap(phoneObs.ref(2));

            return {
                kinds: [tab.kind, app.kind, phone.kind],
                tabUrl: tabObs.url,
                phoneDevice: phone.deviceId,
                epoch: lease.controlEpoch,
                phoneGen: phone.generation,
                tappedRef: tapRes.refId,
            };
        "#,
        json!({}),
    )
    .await;

    assert_eq!(result.frame["status"], "completed", "{}", result.frame);
    assert_eq!(
        result.frame["value"],
        json!({
            "kinds": ["tab", "app", "phone"],
            "tabUrl": "http://localhost:3000/",
            "phoneDevice": "mock-ios-01",
            "epoch": 2,
            "phoneGen": 2,
            "tappedRef": "@e2",
        }),
        "{}",
        result.frame
    );
    assert_eq!(desktop.requests().len(), 2, "tab open + observe");
    assert_eq!(app.calls().len(), 2, "app bind + bringToFront");
    assert_eq!(driver.tapped_refs(), vec!["@e2".to_owned()]);
}

#[tokio::test]
async fn screen_phone_full_method_coverage() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    let adapter = Arc::new(adapter);
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    let supervisor = Supervisor::new(helper()).with_phone_engine(Some(phone_engine));

    let result = run_cell(
        &supervisor,
        "t-full",
        "turn-full",
        "cell-full",
        r#"
            const phone = await screen.phone({ deviceId: 'auto' });
            const desc = await phone.describe();
            const lease = await phone.claimControl();
            const lockedObs = await phone.observe();
            const secretRes = await phone.fillSecret('iphone.passcode', 'keypad');
            const unlockedObs = await phone.observe();
            const tapByStr = await phone.tap('@e2');
            const tapByObj = await phone.tap({ ref: '@e2' });
            const tapByPt = await phone.tap({ x: 120, y: 300 });
            const typeRes = await phone.type('@e1', '482910');
            const swipeRes = await phone.swipe(
                { x: 180, y: 600 },
                { x: 180, y: 200 },
                { durationMs: 180, motion: 'place', edge: 'bottom' },
            );
            const pressRes = await phone.press('home');
            const openRes = await phone.openApp('com.apple.Preferences');
            const relRes = await phone.releaseControl();
            let afterReleaseCode = null;
            try {
                await phone.press('home');
            } catch (e) {
                afterReleaseCode = { code: e.code, nothingSent: e.nothingSent };
            }
            const estopRes = await phone.emergencyStop();
            return {
                frozen: Object.isFrozen(phone),
                deviceCount: desc.devices.length,
                epoch: lease.controlEpoch,
                lockedBefore: lockedObs.locked,
                lockedAfter: unlockedObs.locked,
                gen: phone.generation,
                secretMethod: secretRes.method,
                tapStrRef: tapByStr.refId,
                tapObjRef: tapByObj.refId,
                tapPtVerdict: tapByPt.verdict,
                typeLen: typeRes.textLength,
                swipeMethod: swipeRes.method,
                pressMethod: pressRes.method,
                openMethod: openRes.method,
                released: relRes.released,
                afterReleaseCode,
                estopStopped: estopRes.stoppedDevices,
                estopCurtain: estopRes.privacyCurtainActive,
            };
        "#,
        json!({}),
    )
    .await;

    assert_eq!(result.frame["status"], "completed", "{}", result.frame);
    assert_eq!(
        result.frame["value"],
        json!({
            "frozen": true,
            "deviceCount": 1,
            "epoch": 2,
            "lockedBefore": true,
            "lockedAfter": false,
            "gen": 3,
            "secretMethod": "phone.fillSecret",
            "tapStrRef": "@e2",
            "tapObjRef": "@e2",
            "tapPtVerdict": "confirmed",
            "typeLen": 6,
            "swipeMethod": "phone.swipe",
            "pressMethod": "phone.button",
            "openMethod": "phone.openApp",
            "released": true,
            "afterReleaseCode": { "code": "control_locked", "nothingSent": true },
            "estopStopped": 1,
            "estopCurtain": true,
        }),
        "{}",
        result.frame
    );
    assert_eq!(
        driver.filled_secret_sha256s().len(),
        1,
        "secret must be delivered to driver without leaking plaintext"
    );
    assert!(
        !result.frame.to_string().contains("000000"),
        "raw secret plaintext must never appear in cell frame"
    );
    assert_eq!(
        driver.tapped_refs(),
        vec!["@e2".to_owned(), "@e2".to_owned()]
    );
    assert!(
        driver.live_input_events().len() >= 2,
        "touchBegin + touchEnd (plus interpolated swipe live input events)"
    );
    assert!(driver.release_hid_count() >= 1);
    assert!(driver.stop_streams_count() >= 1);
}

#[tokio::test]
async fn privacy_curtain_and_stale_control_epoch_refuse_fail_closed_nothing_sent() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let device_id = adapter.default_device_id().await.unwrap();
    let adapter = Arc::new(adapter);
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    let supervisor = Supervisor::new(helper()).with_phone_engine(Some(phone_engine));

    // Step 1: bind, claim control, and observe in cell 1.
    let setup = run_cell(
        &supervisor,
        "t-guard",
        "turn-guard",
        "cell-setup",
        r#"
            const phone = await screen.phone();
            const lease = await phone.claimControl();
            const obs = await phone.observe();
            return { epoch: lease.controlEpoch, snap: obs.snapshotId };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(setup.frame["status"], "completed", "{}", setup.frame);

    // Step 2: activate Privacy Curtain -> observe and tap are both refused NotSent.
    let hold = adapter.privacy_curtain().acquire_device_hold(&device_id);
    let curtained = run_cell(
        &supervisor,
        "t-guard",
        "turn-guard",
        "cell-curtain",
        r#"
            let obsErr = null;
            try { await phone.observe(); } catch (e) { obsErr = { code: e.code, nothingSent: e.nothingSent, effectStarted: e.effectStarted }; }
            let tapErr = null;
            try { await phone.tap('@e2'); } catch (e) { tapErr = { code: e.code, nothingSent: e.nothingSent, effectStarted: e.effectStarted }; }
            return { obsErr, tapErr };
        "#,
        json!({}),
    )
    .await;
    drop(hold);
    assert_eq!(
        curtained.frame["status"], "completed",
        "{}",
        curtained.frame
    );
    assert_eq!(
        curtained.frame["value"],
        json!({
            "obsErr": { "code": "privacy_curtain_active", "nothingSent": true, "effectStarted": false },
            "tapErr": { "code": "privacy_curtain_active", "nothingSent": true, "effectStarted": false },
        }),
        "{}",
        curtained.frame
    );
    assert!(curtained.possibly_landed_call_ids.is_empty());
    assert!(driver.tapped_refs().is_empty());

    // Step 3: concurrent preempt bumps control_epoch -> cell's old epoch is refused stale_control_epoch.
    adapter
        .grant_control(&device_id, "external-operator")
        .await
        .unwrap();
    let stale = run_cell(
        &supervisor,
        "t-guard",
        "turn-guard",
        "cell-stale",
        r#"
            let tapErr = null;
            try { await phone.tap('@e2'); } catch (e) { tapErr = { code: e.code, nothingSent: e.nothingSent, effectStarted: e.effectStarted }; }
            return tapErr;
        "#,
        json!({}),
    )
    .await;
    assert_eq!(stale.frame["status"], "completed", "{}", stale.frame);
    assert_eq!(
        stale.frame["value"],
        json!({ "code": "stale_control_epoch", "nothingSent": true, "effectStarted": false }),
        "{}",
        stale.frame
    );
    assert!(stale.possibly_landed_call_ids.is_empty());
    assert!(driver.tapped_refs().is_empty());

    // Step 4: pause -> refused fail-closed with nothingSent=true.
    adapter.pause(&device_id).await.unwrap();
    let paused = run_cell(
        &supervisor,
        "t-guard",
        "turn-guard",
        "cell-paused",
        r#"
            let tapErr = null;
            try { await phone.tap('@e2'); } catch (e) { tapErr = { code: e.code, nothingSent: e.nothingSent, effectStarted: e.effectStarted }; }
            return tapErr;
        "#,
        json!({}),
    )
    .await;
    assert_eq!(paused.frame["status"], "completed", "{}", paused.frame);
    assert_eq!(
        paused.frame["value"],
        json!({ "code": "control_paused", "nothingSent": true, "effectStarted": false }),
        "{}",
        paused.frame
    );
    assert!(paused.possibly_landed_call_ids.is_empty());
    assert!(driver.tapped_refs().is_empty());
}

#[tokio::test]
async fn unknown_effect_triggers_uncatchable_taint_abort_piercing_try_catch() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let device_id = adapter.default_device_id().await.unwrap();
    let adapter = Arc::new(adapter);
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    let supervisor = Supervisor::new(helper()).with_phone_engine(Some(phone_engine));

    let setup = run_cell(
        &supervisor,
        "t-taint",
        "turn-taint",
        "cell-1",
        r#"
            const phone = await screen.phone();
            await phone.claimControl();
            await phone.observe();
            return 'ready';
        "#,
        json!({}),
    )
    .await;
    assert_eq!(setup.frame["status"], "completed", "{}", setup.frame);

    // Arm a one-shot ActionEffect::Unknown fault on the next mutating driver call.
    driver.arm_unknown_fault();

    let tainted = run_cell(
        &supervisor,
        "t-taint",
        "turn-taint",
        "cell-2",
        r#"
            let caught = false;
            try {
                await phone.tap('@e2');
            } catch (e) {
                caught = true;
            }
            // Must never execute because taint_abort pierces try/catch immediately.
            await phone.tap('@e1');
            return { caught };
        "#,
        json!({}),
    )
    .await;

    assert_eq!(tainted.frame["status"], "aborted", "{}", tainted.frame);
    assert_eq!(
        tainted.frame["abortReason"], "taint_abort",
        "{}",
        tainted.frame
    );
    assert!(tainted.poisoned, "tainted cell must poison the child");
    assert!(tainted.unknown_outcome.is_some());
    assert_eq!(
        tainted.frame["hostErrorsMayHaveLanded"], true,
        "{}",
        tainted.frame
    );
    assert!(
        tainted.frame.get("value").is_none(),
        "guest try/catch must not swallow taint_abort: {}",
        tainted.frame
    );
    assert!(
        !tainted.possibly_landed_call_ids.is_empty(),
        "unknown phone action must be recorded as possibly landed"
    );
    assert!(
        driver.tapped_refs().is_empty(),
        "subsequent phone.tap('@e1') must never reach the driver"
    );
    assert!(
        adapter.is_tainted(&device_id).await.unwrap(),
        "underlying phone session must be marked tainted"
    );

    // Next cell BEFORE observe must still refuse with tainted_session.
    let blocked = run_cell(
        &supervisor,
        "t-taint",
        "turn-taint-2",
        "cell-3",
        r#"
            const phone = await screen.phone();
            try {
                await phone.tap('@e2');
                return { ok: true };
            } catch (e) {
                return { ok: false, code: e.code };
            }
        "#,
        json!({}),
    )
    .await;
    assert_eq!(blocked.frame["status"], "completed", "{}", blocked.frame);
    assert_eq!(blocked.frame["value"]["code"], "tainted_session");

    // Observing while locked must NOT clear taint.
    driver.set_locked(true);
    let locked_obs = run_cell(
        &supervisor,
        "t-taint",
        "turn-taint-3",
        "cell-4",
        r#"
            const phone = await screen.phone();
            const obs = await phone.observe();
            return { locked: obs.locked };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(
        locked_obs.frame["status"], "completed",
        "{}",
        locked_obs.frame
    );
    assert_eq!(locked_obs.frame["value"]["locked"], true);
    assert!(
        adapter.is_tainted(&device_id).await.unwrap(),
        "locked observe must not clear session taint"
    );

    // Clean unlocked observe clears taint and unblocks subsequent mutations (SIM-03).
    driver.set_locked(false);
    let recovered = run_cell(
        &supervisor,
        "t-taint",
        "turn-taint-4",
        "cell-5",
        r#"
            const phone = await screen.phone();
            const obs = await phone.observe();
            const tap = await phone.tap('@e2');
            return { snapshotId: obs.snapshotId, tappedRef: tap.refId };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(
        recovered.frame["status"], "completed",
        "{}",
        recovered.frame
    );
    assert_eq!(recovered.frame["value"]["tappedRef"], "@e2");
    assert!(
        !adapter.is_tainted(&device_id).await.unwrap(),
        "clean unlocked observe must clear session taint"
    );
    assert_eq!(driver.tapped_refs(), vec!["@e2".to_owned()]);
}

#[tokio::test]
async fn lowering_only_limits_are_enforced_on_screen_phone() {
    let (adapter, _driver) = Goat2PhoneAdapter::with_mock_default();
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::new(adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    let supervisor = Supervisor::new(helper()).with_phone_engine(Some(phone_engine));

    // 1. callsPerCell lowered to 2 -> 3rd call (phone.observe) refused with call_limit.
    let call_capped = run_cell(
        &supervisor,
        "t-cap-1",
        "turn-cap",
        "cell-cap-calls",
        r#"
            const phone = await screen.phone();
            await phone.describe();
            let err = null;
            try {
                await phone.observe();
            } catch (e) {
                err = { code: e.code, nothingSent: e.nothingSent };
            }
            return err;
        "#,
        json!({ "callsPerCell": 2 }),
    )
    .await;
    assert_eq!(
        call_capped.frame["status"], "completed",
        "{}",
        call_capped.frame
    );
    assert_eq!(
        call_capped.frame["value"],
        json!({ "code": "call_limit", "nothingSent": true }),
        "{}",
        call_capped.frame
    );

    // 2. returnBytes lowered to 768 -> phone_bind fits, phone.describe() refused with reply_too_large.
    let byte_capped = run_cell(
        &supervisor,
        "t-cap-2",
        "turn-cap",
        "cell-cap-bytes",
        r#"
            const phone = await screen.phone();
            let err = null;
            try {
                await phone.describe();
            } catch (e) {
                err = { code: e.code, nothingSent: e.nothingSent };
            }
            return err;
        "#,
        json!({ "returnBytes": 768 }),
    )
    .await;
    assert_eq!(
        byte_capped.frame["status"], "completed",
        "{}",
        byte_capped.frame
    );
    assert_eq!(
        byte_capped.frame["value"],
        json!({ "code": "reply_too_large", "nothingSent": true }),
        "{}",
        byte_capped.frame
    );
}

#[tokio::test]
async fn default_phone_engine_fails_closed_when_policy_unconfigured() {
    let engine = Goat2PhoneEngine::new_default();
    let thread = goat2_contracts::ThreadId::new("t-unconfigured");
    assert_eq!(
        engine.readiness(&thread).await,
        PhoneReadiness::NotReady {
            code: "phone_access_policy_unconfigured",
            next_step: "Host phone access policy is not configured; nothing was sent.",
        }
    );
    let err = engine
        .call(
            PhoneCallCtx {
                thread,
                run_id: goat2_contracts::RunId::new("run-1"),
                turn_id: "turn-1".into(),
                cell_id: "cell-1".into(),
                call_id: 1,
                binding: None,
                target_ref: None,
                limits: AppLimits::default(),
                deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
                secret_requests: None,
            },
            PhoneMethod::PhoneBind,
            json!({}),
        )
        .await
        .expect_err("unconfigured default engine must refuse phone_bind fail-closed");
    assert_eq!(err.code(), "phone_access_policy_unconfigured");
    assert!(err.nothing_sent());
}

#[tokio::test]
async fn low_level_claim_refuses_preempt_and_owner_and_blocks_cross_thread_takeover_or_release() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let adapter = Arc::new(adapter);
    let device_id = adapter.default_device_id().await.unwrap();
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    let supervisor = Supervisor::new(helper()).with_phone_engine(Some(phone_engine));

    // Thread 1 binds and claims control legitimately.
    let t1_claim = run_cell(
        &supervisor,
        "thread-owner-1",
        "turn-1",
        "cell-1",
        r#"
            const phone = await screen.phone();
            const lease = await phone.claimControl();
            return { owner: lease.owner, epoch: lease.controlEpoch };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(t1_claim.frame["status"], "completed", "{}", t1_claim.frame);
    assert_eq!(
        t1_claim.frame["value"]["owner"],
        json!("screen-cell:thread-owner-1"),
        "{}",
        t1_claim.frame
    );
    let owner_epoch = t1_claim.frame["value"]["epoch"].as_u64().unwrap();

    // Thread 2 attempts low-level preempt+spoofed owner, normal claimControl, and releaseControl.
    let t2_attack = run_cell(
        &supervisor,
        "thread-attacker-2",
        "turn-2",
        "cell-2",
        r#"
            const phone = await screen.phone();
            let lowPreemptErr = null;
            try {
                await screen.phone_claim_control({
                    targetRef: phone.targetRef,
                    preempt: true,
                    owner: 'spoof',
                });
            } catch (e) {
                lowPreemptErr = { code: e.code, nothingSent: e.nothingSent };
            }
            let claimErr = null;
            try {
                await phone.claimControl();
            } catch (e) {
                claimErr = { code: e.code, nothingSent: e.nothingSent };
            }
            let releaseErr = null;
            try {
                await phone.releaseControl();
            } catch (e) {
                releaseErr = { code: e.code, nothingSent: e.nothingSent };
            }
            return { lowPreemptErr, claimErr, releaseErr };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(
        t2_attack.frame["status"], "completed",
        "{}",
        t2_attack.frame
    );
    assert_eq!(
        t2_attack.frame["value"]["lowPreemptErr"],
        json!({ "code": "invalid_argument", "nothingSent": true }),
        "{}",
        t2_attack.frame
    );
    assert_eq!(
        t2_attack.frame["value"]["claimErr"]["nothingSent"],
        json!(true),
        "thread 2 must not steal thread 1's lock: {}",
        t2_attack.frame
    );
    assert_eq!(
        t2_attack.frame["value"]["releaseErr"]["nothingSent"],
        json!(true),
        "thread 2 must not release thread 1's lock: {}",
        t2_attack.frame
    );

    // Verify Thread 1's control lock and epoch are completely untouched.
    let lock = adapter.lock_state(&device_id).await.unwrap();
    assert_eq!(lock.owner.as_deref(), Some("screen-cell:thread-owner-1"));
    assert_eq!(lock.control_epoch, owner_epoch);
    assert!(driver.tapped_refs().is_empty());
}

struct ConfigurablePolicy {
    readiness: std::sync::RwLock<PhoneReadiness>,
    mutation: std::sync::RwLock<PhoneAccessDecision>,
}

impl ConfigurablePolicy {
    fn new(readiness: PhoneReadiness, mutation: PhoneAccessDecision) -> Self {
        Self {
            readiness: std::sync::RwLock::new(readiness),
            mutation: std::sync::RwLock::new(mutation),
        }
    }

    fn set_readiness(&self, next: PhoneReadiness) {
        *self.readiness.write().unwrap() = next;
    }

    fn set_mutation(&self, next: PhoneAccessDecision) {
        *self.mutation.write().unwrap() = next;
    }
}

#[async_trait]
impl PhoneAccessPolicy for ConfigurablePolicy {
    async fn check_readiness(&self, _thread: &ThreadId) -> PhoneReadiness {
        self.readiness.read().unwrap().clone()
    }

    async fn check_mutation(&self, _thread: &ThreadId, _device_id: &str) -> PhoneAccessDecision {
        self.mutation.read().unwrap().clone()
    }
}

#[tokio::test]
async fn denied_policy_blocks_readiness_and_mutations_with_zero_driver_actions() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let adapter = Arc::new(adapter);
    let policy = Arc::new(ConfigurablePolicy::new(
        PhoneReadiness::NotReady {
            code: "device_support_disabled",
            next_step: "Device support is off.",
        },
        PhoneAccessDecision::Denied {
            code: "device_support_disabled",
            next_step: "Device support is off.",
        },
    ));
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        policy.clone(),
    ));
    let supervisor = Supervisor::new(helper()).with_phone_engine(Some(phone_engine.clone()));

    // 1. Device support disabled blocks screen.phone().
    let disabled = run_cell(
        &supervisor,
        "t-pol-1",
        "turn-1",
        "cell-1",
        r#"
            let err = null;
            try { await screen.phone(); }
            catch (e) { err = { code: e.code, nothingSent: e.nothingSent }; }
            return err;
        "#,
        json!({}),
    )
    .await;
    assert_eq!(disabled.frame["status"], "completed", "{}", disabled.frame);
    assert_eq!(
        disabled.frame["value"],
        json!({ "code": "device_support_disabled", "nothingSent": true }),
        "{}",
        disabled.frame
    );

    // 2. Agent access disabled blocks screen.phone().
    policy.set_readiness(PhoneReadiness::NotReady {
        code: "device_agent_access_disabled",
        next_step: "Agent device access is off.",
    });
    let agent_off = run_cell(
        &supervisor,
        "t-pol-2",
        "turn-1",
        "cell-2",
        r#"
            let err = null;
            try { await screen.phone(); }
            catch (e) { err = { code: e.code, nothingSent: e.nothingSent }; }
            return err;
        "#,
        json!({}),
    )
    .await;
    assert_eq!(
        agent_off.frame["status"], "completed",
        "{}",
        agent_off.frame
    );
    assert_eq!(
        agent_off.frame["value"],
        json!({ "code": "device_agent_access_disabled", "nothingSent": true }),
        "{}",
        agent_off.frame
    );

    // 3. Ready for read-only observe, but control_disabled denies claimControl and mutations.
    policy.set_readiness(PhoneReadiness::Ready);
    policy.set_mutation(PhoneAccessDecision::Denied {
        code: "control_disabled",
        next_step: "Device is read-only.",
    });
    let read_only = run_cell(
        &supervisor,
        "t-pol-3",
        "turn-1",
        "cell-3",
        r#"
            const phone = await screen.phone();
            const obs = await phone.observe();
            const errs = {};
            for (const [name, fn] of [
                ['claim', () => phone.claimControl()],
                ['tap', () => phone.tap('@e2')],
                ['type', () => phone.type('@e1', 'hello')],
                ['swipe', () => phone.swipe({ x: 10, y: 20 }, { x: 10, y: 80 })],
                ['press', () => phone.press('home')],
                ['openApp', () => phone.openApp('com.apple.Preferences')],
                ['fillSecret', () => phone.fillSecret('iphone.passcode', 'keypad')],
            ]) {
                try { await fn(); }
                catch (e) { errs[name] = { code: e.code, nothingSent: e.nothingSent }; }
            }
            return { observed: Boolean(obs.snapshotId), errs };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(
        read_only.frame["status"], "completed",
        "{}",
        read_only.frame
    );
    assert_eq!(read_only.frame["value"]["observed"], json!(true));
    for key in [
        "claim",
        "tap",
        "type",
        "swipe",
        "press",
        "openApp",
        "fillSecret",
    ] {
        assert_eq!(
            read_only.frame["value"]["errs"][key],
            json!({ "code": "control_disabled", "nothingSent": true }),
            "{key}: {}",
            read_only.frame
        );
    }

    // 4. Paused device denies mutation even after control was previously allowed.
    policy.set_mutation(PhoneAccessDecision::Denied {
        code: "device_paused",
        next_step: "Device is paused.",
    });
    let paused = run_cell(
        &supervisor,
        "t-pol-4",
        "turn-1",
        "cell-4",
        r#"
            const phone = await screen.phone();
            let err = null;
            try { await phone.claimControl(); }
            catch (e) { err = { code: e.code, nothingSent: e.nothingSent }; }
            return err;
        "#,
        json!({}),
    )
    .await;
    assert_eq!(paused.frame["status"], "completed", "{}", paused.frame);
    assert_eq!(
        paused.frame["value"],
        json!({ "code": "device_paused", "nothingSent": true }),
        "{}",
        paused.frame
    );
    assert!(driver.tapped_refs().is_empty());
    assert!(driver.filled_secret_sha256s().is_empty());
    assert!(driver.live_input_events().is_empty());
}

#[tokio::test]
async fn phone_bind_surfaces_honest_phone_unavailable_when_sidecar_not_provisioned() {
    let dir = tempfile::tempdir().unwrap();
    let packaged_host = dir
        .path()
        .join("GOAT.app")
        .join("Contents")
        .join("MacOS")
        .join("goat2-host");
    let adapter = Arc::new(Goat2PhoneAdapter::new(goat2_phone::Goat2PhoneConfig {
        sidecar: goat2_phone::SidecarConfig {
            socket_path: None,
            attach_existing_socket: false,
            data_dir: Some(dir.path().to_path_buf()),
            host_exe: Some(packaged_host),
            dex_path: None,
            auto_install: false,
            request_timeout: std::time::Duration::from_secs(5),
            daemon_provider: None,
        },
        ..goat2_phone::Goat2PhoneConfig::default()
    }));
    let engine = Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AllowAllPhonePolicy));
    let ctx = || PhoneCallCtx {
        thread: goat2_contracts::ThreadId::new("t-unprov"),
        run_id: goat2_contracts::RunId::new("run-unprov"),
        turn_id: "turn-1".into(),
        cell_id: "cell-1".into(),
        call_id: 1,
        binding: None,
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        secret_requests: None,
    };

    let auto_err = engine
        .call(ctx(), PhoneMethod::PhoneBind, json!({}))
        .await
        .expect_err("unprovisioned auto bind must fail honestly");
    assert_eq!(
        auto_err.code(),
        "phone_unavailable",
        "auto bind must surface phone_unavailable rather than generic phone_refused"
    );

    let explicit_err = engine
        .call(
            ctx(),
            PhoneMethod::PhoneBind,
            json!({ "deviceId": "7F48C86F-2ED9-4006-9172-0D77F2046F44" }),
        )
        .await
        .expect_err("unprovisioned explicit bind must fail honestly");
    assert_eq!(
        explicit_err.code(),
        "phone_unavailable",
        "explicit bind must surface phone_unavailable rather than misleading device_not_found"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn phone_bind_prefers_booted_simulator_and_matches_explicit_udid_case_insensitively() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("bind-sim.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    let server = tokio::spawn(async move {
        let devices = json!({
            "devices": [
                {
                    "deviceId": "30C23765-8343-4876-AD49-DF62F02084A4",
                    "hostId": "local",
                    "platform": "ios_simulator",
                    "name": "iPad Air 13-inch (M4)",
                    "osVersion": "iOS 27.0",
                    "transport": "simctl",
                    "locked": null,
                    "orientation": "landscape_left",
                    "scaleFactor": 2.0
                },
                {
                    "deviceId": "7F48C86F-2ED9-4006-9172-0D77F2046F44",
                    "hostId": "local",
                    "platform": "ios_simulator",
                    "name": "iPhone 17e",
                    "osVersion": "iOS 27.0",
                    "transport": "simctl",
                    "locked": false,
                    "orientation": "portrait",
                    "scaleFactor": 3.0
                }
            ]
        });
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(&line).unwrap();
            let method = req["method"].as_str().unwrap_or_default();
            let resp = match method {
                "list_devices" | "refresh_devices" => {
                    json!({ "id": req["id"], "ok": true, "result": devices })
                }
                "control" => json!({
                    "id": req["id"],
                    "ok": true,
                    "result": {
                        "deviceId": "7F48C86F-2ED9-4006-9172-0D77F2046F44",
                        "controlEpoch": 1,
                        "holder": null,
                        "paused": false
                    }
                }),
                _ => json!({
                    "id": req["id"],
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock_path));
    let engine =
        Goat2PhoneEngine::with_access_policy(Arc::clone(&adapter), Arc::new(AllowAllPhonePolicy));
    let ctx = || PhoneCallCtx {
        thread: goat2_contracts::ThreadId::new("t-sim-bind"),
        run_id: goat2_contracts::RunId::new("run-sim-bind"),
        turn_id: "turn-1".into(),
        cell_id: "cell-1".into(),
        call_id: 1,
        binding: None,
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        secret_requests: None,
    };

    let auto_reply = engine
        .call(ctx(), PhoneMethod::PhoneBind, json!({}))
        .await
        .expect("auto bind should select booted iPhone 17e");
    assert_eq!(
        auto_reply.value["deviceId"],
        json!("7F48C86F-2ED9-4006-9172-0D77F2046F44")
    );

    let explicit_reply = engine
        .call(
            ctx(),
            PhoneMethod::PhoneBind,
            json!({ "deviceId": "7f48c86f-2ed9-4006-9172-0d77f2046f44" }),
        )
        .await
        .expect("case-insensitive explicit UDID bind should resolve canonical deviceId");
    assert_eq!(
        explicit_reply.value["deviceId"],
        json!("7F48C86F-2ED9-4006-9172-0D77F2046F44")
    );
    server.abort();
}

/// Regression for R1 P1: host `DeviceService` state broadcasts (paused / read-only physical
/// devices) must never trigger unsolicited `agent-iphone` HTTPS auto-install or child spawn
/// when no sidecar is attached or running.
#[tokio::test]
async fn sync_device_paused_and_control_disabled_never_provision_or_spawn_idle_sidecar() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Goat2PhoneEngine::for_host(dir.path());
    assert!(
        !engine.adapter().has_active_sidecar().await,
        "fresh host engine must start with no active sidecar"
    );

    let result = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        engine.sync_device_paused("phys-readonly-01").await;
        engine
            .sync_device_control_disabled("phys-readonly-01")
            .await;
    })
    .await;
    assert!(
        result.is_ok(),
        "sync calls must return immediately without triggering HTTPS auto-install"
    );
    assert!(
        !engine.adapter().has_active_sidecar().await,
        "sync calls must not spawn a sidecar child"
    );
    assert!(
        !dir.path().join("tools").exists(),
        "sync calls must not create or download into <data_dir>/tools"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn phone_observe_with_screenshot_and_include_media_attaches_png_and_enforces_fail_closed_guards()
 {
    use base64::Engine as _;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("observe-img.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    // Minimal valid 1x1 PNG header+payload.
    let fake_png: Vec<u8> = vec![
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
    ];
    let fake_png_b64 = base64::engine::general_purpose::STANDARD.encode(&fake_png);
    let mode = Arc::new(std::sync::atomic::AtomicU8::new(0));
    let mode_srv = Arc::clone(&mode);
    let saw_include_image = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let saw_include_image_srv = Arc::clone(&saw_include_image);
    let png_b64_srv = fake_png_b64.clone();

    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let method = req["method"].as_str().unwrap_or("");
            let resp = match method {
                "observe" => {
                    let wants_img = req["params"]["includeImage"].as_bool().unwrap_or(false);
                    if wants_img {
                        saw_include_image_srv.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                    }
                    let current_mode = mode_srv.load(std::sync::atomic::Ordering::Acquire);
                    let (locked, elements) = match current_mode {
                        1 => (true, json!([])),
                        2 => (
                            false,
                            json!([
                                {
                                    "elementRef": { "snapshotId": "snap-1", "refId": "@e1" },
                                    "role": "button",
                                    "label": "Continue",
                                    "value": null,
                                    "bounds": { "x": 10.0, "y": 10.0, "width": 100.0, "height": 40.0 },
                                    "enabled": true,
                                    "isSecure": false
                                },
                                {
                                    "elementRef": { "snapshotId": "snap-1", "refId": "@e2" },
                                    "role": "text_field",
                                    "label": "Password",
                                    "value": "secret-pass",
                                    "bounds": { "x": 10.0, "y": 60.0, "width": 200.0, "height": 40.0 },
                                    "enabled": true,
                                    "isSecure": true
                                }
                            ]),
                        ),
                        _ => (false, json!([])),
                    };
                    let snap_id = match current_mode {
                        3 => "snap-missing-flags",
                        4 => "snap-post-taint-clean",
                        _ => "snap-1",
                    };
                    let mut detail = json!({
                        "method": "phone.observe",
                        "deviceId": "ios-img-1",
                        "snapshotId": snap_id,
                        "platform": "physical_ios",
                        "orientation": "portrait",
                        "foregroundBundle": "com.apple.Preferences",
                        "locked": locked,
                        "secureScreenDetected": false,
                        "privacyCurtainActive": false,
                        "elements": elements,
                        "imageIncluded": wants_img,
                    });
                    if current_mode == 3
                        && let Some(obj) = detail.as_object_mut()
                    {
                        obj.insert("locked".into(), Value::Null);
                        obj.remove("secureScreenDetected");
                    }
                    if wants_img {
                        detail["screenshotBase64"] = json!(png_b64_srv);
                    }
                    json!({
                        "id": req["id"],
                        "ok": true,
                        "result": {
                            "verdict": "confirmed",
                            "effect": "done",
                            "snapshotId": snap_id,
                            "errorCode": null,
                            "nothingSent": false,
                            "detail": detail,
                        }
                    })
                }
                "act" => json!({
                    "id": req["id"],
                    "ok": true,
                    "result": {
                        "verdict": "unverifiable",
                        "effect": "unknown",
                        "snapshotId": "snap-1",
                        "errorCode": "transport_dropped",
                        "nothingSent": false,
                        "detail": { "method": "phone.tap", "deviceId": "ios-img-1" },
                    }
                }),
                _ => json!({
                    "id": req["id"],
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock_path));
    let engine =
        Goat2PhoneEngine::with_access_policy(Arc::clone(&adapter), Arc::new(AllowAllPhonePolicy));
    let make_ctx = |image_bytes: u32| PhoneCallCtx {
        thread: goat2_contracts::ThreadId::new("t-obs-img"),
        run_id: goat2_contracts::RunId::new("run-obs-img"),
        turn_id: "turn-1".into(),
        cell_id: "cell-1".into(),
        call_id: 1,
        binding: Some(PhoneBinding {
            device_id: "ios-img-1".into(),
            control_epoch: None,
        }),
        target_ref: None,
        limits: AppLimits {
            image_bytes,
            ..AppLimits::default()
        },
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        secret_requests: None,
    };

    // 1. screenshot: true attaches PNG AppImage, sets imageIncluded: true + imageRef, strips base64.
    let reply_shot = engine
        .call(
            make_ctx(1_048_576),
            PhoneMethod::PhoneObserve,
            json!({ "screenshot": true }),
        )
        .await
        .expect("observe({ screenshot: true }) succeeds");
    assert_eq!(reply_shot.value["imageIncluded"], json!(true));
    assert_eq!(reply_shot.value["mimeType"], json!("image/png"));
    assert!(reply_shot.value.get("screenshotBase64").is_none());
    let img = reply_shot.image.expect("PNG AppImage attached");
    assert_eq!(img.mime_type, "image/png");
    assert_eq!(img.bytes, fake_png);
    assert_eq!(reply_shot.value["imageRef"], json!(img.image_ref));

    // 2. includeMedia: true also attaches PNG AppImage.
    let reply_media = engine
        .call(
            make_ctx(1_048_576),
            PhoneMethod::PhoneObserve,
            json!({ "includeMedia": true }),
        )
        .await
        .expect("observe({ includeMedia: true }) succeeds");
    assert_eq!(reply_media.value["imageIncluded"], json!(true));
    assert!(reply_media.image.is_some());
    assert_eq!(
        saw_include_image.load(std::sync::atomic::Ordering::Acquire),
        2
    );

    // 3. Fail-closed on locked device: withholds PNG even when screenshot: true.
    mode.store(1, std::sync::atomic::Ordering::Release);
    let reply_locked = engine
        .call(
            make_ctx(1_048_576),
            PhoneMethod::PhoneObserve,
            json!({ "screenshot": true }),
        )
        .await
        .expect("observe on locked device succeeds without pixels");
    assert_eq!(reply_locked.value["imageIncluded"], json!(false));
    assert!(reply_locked.value.get("imageRef").is_none());
    assert!(reply_locked.image.is_none());

    // 4. Fail-closed on secure element even when maxElements truncates the list before it.
    mode.store(2, std::sync::atomic::Ordering::Release);
    let reply_secure = engine
        .call(
            make_ctx(1_048_576),
            PhoneMethod::PhoneObserve,
            json!({ "screenshot": true, "maxElements": 1 }),
        )
        .await
        .expect("observe with secure element succeeds without pixels");
    assert_eq!(reply_secure.value["imageIncluded"], json!(false));
    assert!(reply_secure.image.is_none());

    // 5. Enforces ctx.limits.image_bytes.
    mode.store(0, std::sync::atomic::Ordering::Release);
    let err = engine
        .call(
            make_ctx(8),
            PhoneMethod::PhoneObserve,
            json!({ "screenshot": true }),
        )
        .await
        .expect_err("oversized screenshot must fail with image_too_large");
    assert_eq!(err.code(), "image_too_large");

    // 6. Fail-closed SIM-03: an observe receipt with missing/null `locked` or
    // `secureScreenDetected` must NOT clear session taint; only explicit `false` flags do.
    let mut tap_ctx = make_ctx(1_048_576);
    tap_ctx.binding = Some(PhoneBinding {
        device_id: "ios-img-1".into(),
        control_epoch: Some(1),
    });
    let tap_err = engine
        .call(tap_ctx, PhoneMethod::PhoneTap, json!({ "ref": "@e1" }))
        .await
        .expect_err("unknown tap effect must fail with tainting error");
    assert_eq!(tap_err.effect, Effect::Unknown);
    assert!(
        adapter.is_tainted("ios-img-1").await.unwrap(),
        "unknown tap effect over sidecar must taint adapter session"
    );
    mode.store(3, std::sync::atomic::Ordering::Release);
    let _ = engine
        .call(make_ctx(1_048_576), PhoneMethod::PhoneObserve, json!({}))
        .await
        .expect("observe with missing/null security flags completes");
    assert!(
        adapter.is_tainted("ios-img-1").await.unwrap(),
        "missing/null locked or secureScreenDetected MUST NOT clear taint (fail-closed)"
    );
    mode.store(4, std::sync::atomic::Ordering::Release);
    let _ = engine
        .call(make_ctx(1_048_576), PhoneMethod::PhoneObserve, json!({}))
        .await
        .expect("clean observe with explicit false flags completes");
    assert!(
        !adapter.is_tainted("ios-img-1").await.unwrap(),
        "fresh observe with explicit false lock/secure/curtain flags clears sidecar taint"
    );

    server.abort();
}

#[tokio::test]
async fn sim01_sim07_sim13_element_ref_rebind_lease_unobserved_stale_and_scoped_estop() {
    let driver_a = Arc::new(goat2_phone::MockPhoneDriver::new("sim-a"));
    driver_a.set_locked(false);
    let driver_b = Arc::new(goat2_phone::MockPhoneDriver::new("usb-b"));
    driver_b.set_locked(false);

    let adapter = Arc::new(Goat2PhoneAdapter::with_mock(Arc::clone(&driver_a)));
    adapter
        .register_device_driver(driver_b.descriptor(), driver_b.clone())
        .await;
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    let supervisor = Supervisor::new(helper()).with_phone_engine(Some(phone_engine));

    // 1. SIM-07 (unobserved @eN): tapping '@e2' before any observe() returns stale_reference.
    let before_obs = run_cell(
        &supervisor,
        "t-multi",
        "turn-1",
        "cell-1",
        r#"
            const phone = await screen.phone('sim-a');
            const lease = await phone.claimControl();
            let err = null;
            try {
                await phone.tap('@e2');
            } catch (e) {
                err = { code: e.code, nothingSent: e.nothingSent };
            }
            return { epoch: lease.controlEpoch, err };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(
        before_obs.frame["status"], "completed",
        "{}",
        before_obs.frame
    );
    assert_eq!(
        before_obs.frame["value"]["err"],
        json!({ "code": "stale_reference", "nothingSent": true }),
        "{}",
        before_obs.frame
    );
    let claimed_epoch = before_obs.frame["value"]["epoch"].as_u64().unwrap();

    // 2. SIM-07 (rebind preserves control lease) + SIM-01/AND-02 (tap/type accept el.elementRef).
    // New turn + new cell in the SAME thread rebinds screen.phone('sim-a') WITHOUT calling claimControl().
    let rebind_same = run_cell(
        &supervisor,
        "t-multi",
        "turn-2",
        "cell-2",
        r#"
            const phone = await screen.phone('sim-a');
            const rehydratedEpoch = phone.controlEpoch;
            const obs = await phone.observe();
            const tapRes = await phone.tap(obs.elements[1].elementRef);
            const typeRes = await phone.type(obs.elements[0].elementRef, 'hello');
            const ptTap = await phone.tap({ x: 100, y: 200 });
            return { rehydratedEpoch, tapRef: tapRes.refId, typeLen: typeRes.textLength, ptVerdict: ptTap.verdict };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(
        rebind_same.frame["status"], "completed",
        "{}",
        rebind_same.frame
    );
    assert_eq!(
        rebind_same.frame["value"],
        json!({
            "rehydratedEpoch": claimed_epoch,
            "tapRef": "@e2",
            "typeLen": 5,
            "ptVerdict": "confirmed",
        }),
        "{}",
        rebind_same.frame
    );

    // 3. SIM-07 isolation: ANOTHER thread binding 'sim-a' MUST NOT inherit t-multi's lease!
    let other_thread = run_cell(
        &supervisor,
        "t-other",
        "turn-1",
        "cell-other",
        r#"
            const phone = await screen.phone('sim-a');
            let ptErr = null;
            try { await phone.tap({ x: 50, y: 50 }); }
            catch (e) { ptErr = { code: e.code, nothingSent: e.nothingSent }; }
            return { epoch: phone.controlEpoch ?? null, ptErr };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(
        other_thread.frame["status"], "completed",
        "{}",
        other_thread.frame
    );
    assert_eq!(
        other_thread.frame["value"],
        json!({
            "epoch": null,
            "ptErr": { "code": "control_locked", "nothingSent": true },
        }),
        "{}",
        other_thread.frame
    );

    // 4. SIM-13: device-scoped phone.emergencyStop() on 'sim-a' MUST NOT stop or block 'usb-b'!
    let scoped_estop = run_cell(
        &supervisor,
        "t-multi",
        "turn-3",
        "cell-3",
        r#"
            const simA = await screen.phone('sim-a');
            const usbB = await screen.phone('usb-b');
            await usbB.claimControl();
            await usbB.observe();
            const estopA = await simA.emergencyStop();
            let simAErr = null;
            try { await simA.press('home'); }
            catch (e) { simAErr = { code: e.code, nothingSent: e.nothingSent }; }
            const usbBTap = await usbB.tap('@e2');
            return {
                estopAStopped: estopA.stoppedDevices,
                estopAScope: estopA.scope,
                simAErr,
                usbBRef: usbBTap.refId,
            };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(
        scoped_estop.frame["status"], "completed",
        "{}",
        scoped_estop.frame
    );
    assert_eq!(
        scoped_estop.frame["value"]["estopAStopped"],
        json!(1),
        "{}",
        scoped_estop.frame
    );
    assert_eq!(
        scoped_estop.frame["value"]["estopAScope"],
        json!("device"),
        "{}",
        scoped_estop.frame
    );
    assert_eq!(
        scoped_estop.frame["value"]["simAErr"]["nothingSent"],
        json!(true),
        "{}",
        scoped_estop.frame
    );
    assert_eq!(
        scoped_estop.frame["value"]["usbBRef"],
        json!("@e2"),
        "stopping sim-a must NOT block usb-b: {}",
        scoped_estop.frame
    );
    assert_eq!(driver_b.tapped_refs(), vec!["@e2".to_owned()]);
    assert_eq!(
        driver_b.release_hid_count(),
        0,
        "scoped emergencyStop on sim-a must not release HID on usb-b"
    );

    // 5. Explicit phone.emergencyStop({ all: true }) stops ALL devices including usb-b,
    //    AND clears controlEpoch on ALL bound phone handles in the same cell (R1-P1 #5).
    let global_estop = run_cell(
        &supervisor,
        "t-multi",
        "turn-4",
        "cell-4",
        r#"
            const simA = await screen.phone('sim-a');
            const usbB = await screen.phone('usb-b');
            const usbBEpochBefore = usbB.controlEpoch ?? null;
            let badSecretRefErr = null;
            try { await screen.phone_fill_secret({ targetRef: usbB.targetRef, refId: '@e5' }); }
            catch (e) { badSecretRefErr = { code: e.code, nothingSent: e.nothingSent }; }
            const estopAll = await simA.emergencyStop({ all: true });
            const usbBEpochAfter = usbB.controlEpoch ?? null;
            let usbBErr = null;
            try { await usbB.press('home'); }
            catch (e) { usbBErr = { code: e.code, nothingSent: e.nothingSent }; }
            return {
                stopped: estopAll.stoppedDevices,
                scope: estopAll.scope,
                usbBEpochBefore,
                usbBEpochAfter,
                usbBErr,
                badSecretRefErr,
            };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(
        global_estop.frame["status"], "completed",
        "{}",
        global_estop.frame
    );
    assert_eq!(global_estop.frame["value"]["stopped"], json!(2));
    assert_eq!(global_estop.frame["value"]["scope"], json!("all"));
    assert!(
        global_estop.frame["value"]["usbBEpochBefore"].is_number(),
        "usb-b should hold a rehydrated controlEpoch before global stop: {}",
        global_estop.frame
    );
    assert_eq!(
        global_estop.frame["value"]["usbBEpochAfter"],
        json!(null),
        "simA.emergencyStop({{ all: true }}) must clear usbB.controlEpoch in the same cell: {}",
        global_estop.frame
    );
    assert_eq!(
        global_estop.frame["value"]["usbBErr"]["nothingSent"],
        json!(true)
    );
    assert_eq!(
        global_estop.frame["value"]["badSecretRefErr"],
        json!({ "code": "invalid_argument", "nothingSent": true }),
        "phone_fill_secret must reject refId/@eN element refs: {}",
        global_estop.frame
    );
    assert!(driver_b.release_hid_count() >= 1);
}

/// SIM-14: `emergency_stop_phone()` -> `resume_phone_device()` / `resume_phone()` clears global
/// stop & per-device curtains so `screen.phone()` observe + claimControl work again.
#[tokio::test]
async fn sim14_supervisor_resume_phone_and_device_unblock_targets() {
    let driver_a = Arc::new(goat2_phone::MockPhoneDriver::new("sim-a"));
    driver_a.set_locked(false);
    let driver_b = Arc::new(goat2_phone::MockPhoneDriver::new("usb-b"));
    driver_b.set_locked(false);

    let adapter = Arc::new(Goat2PhoneAdapter::with_mock(Arc::clone(&driver_a)));
    adapter
        .register_device_driver(driver_b.descriptor(), driver_b.clone())
        .await;
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    let supervisor = Supervisor::new(helper()).with_phone_engine(Some(phone_engine.clone()));

    assert!(!phone_engine.is_emergency_stopped());
    let _ = supervisor.emergency_stop_phone().await;
    assert!(phone_engine.is_emergency_stopped());
    assert!(phone_engine.is_device_stopped("sim-a"));
    assert!(phone_engine.is_device_stopped("usb-b"));

    // Partial resume unblocks sim-a while keeping usb-b stopped.
    supervisor.resume_phone_device("sim-a").await;
    assert!(!phone_engine.is_emergency_stopped());
    assert!(!phone_engine.is_device_stopped("sim-a"));
    assert!(phone_engine.is_device_stopped("usb-b"));

    let make_ctx = |binding: Option<PhoneBinding>| PhoneCallCtx {
        thread: ThreadId::new("t-sim14"),
        run_id: RunId::new("run-sim14"),
        turn_id: "turn-1".to_owned(),
        cell_id: "cell-1".to_owned(),
        call_id: 1,
        binding,
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        secret_requests: None,
    };

    let obs_a = phone_engine
        .call(
            make_ctx(Some(PhoneBinding {
                device_id: "sim-a".to_owned(),
                control_epoch: None,
            })),
            PhoneMethod::PhoneObserve,
            json!({}),
        )
        .await
        .expect("resumed sim-a must observe cleanly");
    assert!(obs_a.value["snapshotId"].is_string());

    let claim_a = phone_engine
        .call(
            make_ctx(Some(PhoneBinding {
                device_id: "sim-a".to_owned(),
                control_epoch: None,
            })),
            PhoneMethod::PhoneClaimControl,
            json!({}),
        )
        .await
        .expect("resumed sim-a must claimControl cleanly");
    assert!(claim_a.value["controlEpoch"].as_u64().unwrap() > 0);

    let claim_b_err = phone_engine
        .call(
            make_ctx(Some(PhoneBinding {
                device_id: "usb-b".to_owned(),
                control_epoch: None,
            })),
            PhoneMethod::PhoneClaimControl,
            json!({}),
        )
        .await
        .expect_err("unresumed usb-b must stay paused");
    assert_eq!(claim_b_err.code(), "control_paused");

    // Global resume unblocks usb-b as well.
    let _ = supervisor.emergency_stop_phone().await;
    assert!(phone_engine.is_emergency_stopped());
    let resume_report = supervisor
        .resume_phone()
        .await
        .expect("resume_phone returns report");
    assert_eq!(resume_report["resumed"], json!(true));
    assert!(!phone_engine.is_emergency_stopped());
    assert!(!phone_engine.is_device_stopped("usb-b"));
    let claim_b = phone_engine
        .call(
            make_ctx(Some(PhoneBinding {
                device_id: "usb-b".to_owned(),
                control_epoch: None,
            })),
            PhoneMethod::PhoneClaimControl,
            json!({}),
        )
        .await
        .expect("resume_phone must unblock usb-b");
    assert!(claim_b.value["controlEpoch"].as_u64().unwrap() > 0);
}

/// AND-01 residual + PHY-02:
/// - `screen.phone({ deviceId: "goat-dev" })` resolves to `"emulator-5554"` via policy alias and
///   via unique Android emulator descriptor name, while rejecting ambiguous duplicate names.
/// - Read-only physical iPhone (`control_disabled`) reports `allowControl: false` in
///   `describe().locks` and `bind().control` even when the daemon holds a keep-awake lease.
#[cfg(unix)]
#[tokio::test]
async fn and01_avd_alias_bind_and_phy02_readonly_describe_locks() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    struct AliasAndReadOnlyPolicy;

    #[async_trait]
    impl PhoneAccessPolicy for AliasAndReadOnlyPolicy {
        async fn check_readiness(&self, _thread: &ThreadId) -> PhoneReadiness {
            PhoneReadiness::Ready
        }
        async fn check_mutation(&self, _thread: &ThreadId, device_id: &str) -> PhoneAccessDecision {
            if device_id.eq_ignore_ascii_case("00008130-READONLY") {
                PhoneAccessDecision::Denied {
                    code: "control_disabled",
                    next_step: "Device is in read-only mode.",
                }
            } else {
                PhoneAccessDecision::Allowed
            }
        }
        async fn resolve_device_alias(&self, requested: &str) -> Option<String> {
            (requested == "goat-dev-policy").then(|| "emulator-5554".to_owned())
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("and01-phy02.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("");
            let params = req["params"].clone();
            let resp = match method {
                "list_devices" | "refresh_devices" => json!({
                    "id": id,
                    "ok": true,
                    "result": [
                        {
                            "deviceId": "emulator-5554",
                            "hostId": "local",
                            "platform": "android_emulator",
                            "name": "goat-dev",
                            "osVersion": "16",
                            "transport": "adb",
                            "locked": false,
                            "orientation": "portrait",
                            "scaleFactor": 2.625
                        },
                        {
                            "deviceId": "emulator-5556",
                            "hostId": "local",
                            "platform": "android_emulator",
                            "name": "dup-avd",
                            "osVersion": "16",
                            "transport": "adb",
                            "locked": false,
                            "orientation": "portrait",
                            "scaleFactor": 2.625
                        },
                        {
                            "deviceId": "emulator-5558",
                            "hostId": "local",
                            "platform": "android_emulator",
                            "name": "dup-avd",
                            "osVersion": "16",
                            "transport": "adb",
                            "locked": false,
                            "orientation": "portrait",
                            "scaleFactor": 2.625
                        },
                        {
                            "deviceId": "00008130-READONLY",
                            "hostId": "local",
                            "platform": "physical_ios",
                            "name": "Jun's iPhone",
                            "osVersion": "27.3",
                            "transport": "usb",
                            "locked": false,
                            "orientation": "portrait",
                            "scaleFactor": 3.0
                        }
                    ]
                }),
                "control" if params["action"] == "status" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "deviceId": params["deviceId"],
                        "allowControl": true,
                        "paused": false,
                        "owner": "physical-ios-service",
                        "controlEpoch": 7
                    }
                }),
                "status" | "describe" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "emergencyStopped": false,
                        "devices": [
                            {
                                "deviceId": "00008130-READONLY",
                                "hostId": "local",
                                "platform": "physical_ios",
                                "name": "Jun's iPhone",
                                "osVersion": "27.3",
                                "transport": "usb",
                                "locked": false,
                                "orientation": "portrait",
                                "scaleFactor": 3.0
                            }
                        ],
                        "locks": [
                            {
                                "deviceId": "00008130-READONLY",
                                "allowControl": true,
                                "paused": false,
                                "owner": "physical-ios-service",
                                "controlEpoch": 7
                            }
                        ]
                    }
                }),
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock_path));
    let engine = Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AliasAndReadOnlyPolicy));
    let make_ctx = |binding: Option<PhoneBinding>| PhoneCallCtx {
        thread: ThreadId::new("t-and01"),
        run_id: RunId::new("run-and01"),
        turn_id: "turn-1".to_owned(),
        cell_id: "cell-1".to_owned(),
        call_id: 1,
        binding,
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        secret_requests: None,
    };

    // 1. Unique Android emulator AVD name "goat-dev" resolves to "emulator-5554".
    let by_name = engine
        .call(
            make_ctx(None),
            PhoneMethod::PhoneBind,
            json!({ "deviceId": "goat-dev" }),
        )
        .await
        .expect("unique AVD name must resolve");
    assert_eq!(by_name.value["deviceId"], json!("emulator-5554"));

    // 2. Policy alias "goat-dev-policy" resolves to "emulator-5554".
    let by_policy = engine
        .call(
            make_ctx(None),
            PhoneMethod::PhoneBind,
            json!({ "deviceId": "goat-dev-policy" }),
        )
        .await
        .expect("policy alias must resolve");
    assert_eq!(by_policy.value["deviceId"], json!("emulator-5554"));

    // 3. Ambiguous duplicate emulator name "dup-avd" must fail closed with device_not_found.
    let dup_err = engine
        .call(
            make_ctx(None),
            PhoneMethod::PhoneBind,
            json!({ "deviceId": "dup-avd" }),
        )
        .await
        .expect_err("ambiguous duplicate AVD name must not silently pick one");
    assert_eq!(dup_err.code(), "device_not_found");

    // 4. PHY-02: Read-only physical iPhone must report allowControl: false in bind.control AND describe().locks.
    let bound_ios = engine
        .call(
            make_ctx(None),
            PhoneMethod::PhoneBind,
            json!({ "deviceId": "00008130-READONLY" }),
        )
        .await
        .expect("read-only physical iPhone must bind");
    assert_eq!(bound_ios.value["control"]["allowControl"], json!(false));

    let described = engine
        .call(
            make_ctx(Some(PhoneBinding {
                device_id: "00008130-READONLY".to_owned(),
                control_epoch: None,
            })),
            PhoneMethod::PhoneDescribe,
            json!({}),
        )
        .await
        .expect("read-only physical iPhone must describe");
    assert_eq!(
        described.value["locks"][0]["allowControl"],
        json!(false),
        "read-only physical iPhone must not leak allowControl: true in describe().locks: {}",
        described.value
    );
    assert!(described.value["locks"][0]["owner"].is_null());

    server.abort();
}

/// H3-09: A clean post-taint observation clears session taint even if `screenshot: true` fails
/// with `image_too_large` due to the cell's `image_bytes` limit.
#[cfg(unix)]
#[tokio::test]
async fn h3_09_observe_clears_taint_before_image_too_large_error() {
    use base64::Engine as _;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("h3-09.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let clear_taint_calls = Arc::new(AtomicUsize::new(0));
    let clear_taint_calls_srv = Arc::clone(&clear_taint_calls);

    let mut oversized_png = b"\x89PNG\r\n\x1a\n".to_vec();
    oversized_png.extend_from_slice(&vec![0u8; 4096]);
    let oversized_b64 = base64::engine::general_purpose::STANDARD.encode(&oversized_png);

    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("");
            let resp = match method {
                "observe" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap-clean-h309",
                        "nothingSent": false,
                        "detail": {
                            "snapshotId": "snap-clean-h309",
                            "locked": false,
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "elements": [],
                            "screenshotBase64": oversized_b64
                        }
                    }
                }),
                "clear_taint" => {
                    clear_taint_calls_srv.fetch_add(1, Ordering::SeqCst);
                    json!({ "id": id, "ok": true, "result": { "cleared": true } })
                }
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock_path));
    let engine = Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AllowAllPhonePolicy));
    let limits = AppLimits {
        image_bytes: 64,
        ..AppLimits::default()
    };
    let err = engine
        .call(
            PhoneCallCtx {
                thread: ThreadId::new("t-h309"),
                run_id: RunId::new("run-h309"),
                turn_id: "turn-1".to_owned(),
                cell_id: "cell-1".to_owned(),
                call_id: 1,
                binding: Some(PhoneBinding {
                    device_id: "emulator-5554".to_owned(),
                    control_epoch: None,
                }),
                target_ref: None,
                limits,
                deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
                secret_requests: None,
            },
            PhoneMethod::PhoneObserve,
            json!({ "screenshot": true }),
        )
        .await
        .expect_err("oversized screenshot must still error image_too_large");
    assert_eq!(err.code(), "image_too_large");
    assert_eq!(
        clear_taint_calls.load(Ordering::SeqCst),
        1,
        "clean observation must still invoke sidecar clear_taint before image_too_large"
    );
    server.abort();
}
