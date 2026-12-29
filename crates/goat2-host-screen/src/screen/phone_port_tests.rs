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

pub(super) async fn run_cell(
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
    assert_eq!(PhoneMethod::ALL.len(), 32);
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
    assert!(PhoneMethod::PhoneOpenUrl.is_effecting());
    assert!(PhoneMethod::PhoneClipboard.is_effecting());
    assert!(PhoneMethod::PhoneEmergencyStop.is_effecting());
}

/// The lists the compiler does not complete by itself. A new method has to be placed here too.
#[test]
fn every_phone_method_is_placed_in_the_lists_about_it() {
    use PhoneMethod::*;
    let reads = [
        PhoneBind,
        PhoneDescribe,
        PhoneObserve,
        PhoneWaitFor,
        PhoneWaitGone,
        PhoneWaitStable,
        PhoneListApps,
        PhoneAssert,
        PhoneSyslog,
    ];
    for method in PhoneMethod::ALL {
        let name = method.wire_name();
        assert_eq!(method.is_effecting(), !reads.contains(&method), "{name}");
        assert!(
            goat2_contracts::turn_item::screen_call_verb(name).is_some(),
            "{name} has no words for the work log"
        );
        if crate::screen::phone_cursor::is_privacy_or_control_excluded(method) {
            assert!(
                crate::screen::phone_cursor::phone_call_action(method).is_none(),
                "{name}"
            );
        }
    }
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
        .with_browser_policy(Arc::new(
            crate::screen::browser_policy::AllowAllBrowserPolicy,
        ))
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
            "tapPtVerdict": "delivered",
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

#[path = "phone_port_tests_part2.rs"]
mod part2;
#[path = "phone_port_tests_part3.rs"]
mod part3;
#[path = "phone_port_tests_part4.rs"]
mod part4;
#[path = "phone_port_tests_part5.rs"]
mod part5;
