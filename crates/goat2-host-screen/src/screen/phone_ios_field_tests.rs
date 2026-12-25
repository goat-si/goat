//! Physical-iPhone field reports against `screen.phone()`:
//! - #6348: `observe()` reports the privacy curtain the input gate refuses on;
//! - #6350: binding an unplugged phone releases this thread's control lease and names device.close;
//! - #6352: input refuses `deadline_exceeded`, nothing sent, when the cell cannot see its outcome.

use std::sync::{Arc, Mutex};

use goat2_contracts::ThreadId;
use goat2_phone::Goat2PhoneAdapter;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use super::*;

const DEVICE: &str = "00008130-FIELD";
const THREAD: &str = "t-field";

#[derive(Clone)]
struct FakeState {
    connected: bool,
    lease_owner: &'static str,
    /// Background foreground reads time out (a hung app); `lock_state` still says unlocked.
    hung: bool,
    /// `refresh_devices` fails, so discovery is incomplete.
    refresh_fails: bool,
}

struct BgObserveGate {
    reached: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
}

struct Fake {
    state: Arc<Mutex<FakeState>>,
    bg_observe_gate: Arc<Mutex<Option<BgObserveGate>>>,
    /// Every request other than reads: `method` plus `params`.
    writes: Arc<Mutex<Vec<(String, Value)>>>,
    server: tokio::task::JoinHandle<()>,
    adapter: Arc<Goat2PhoneAdapter>,
    _dir: tempfile::TempDir,
}

fn device_row() -> Value {
    json!({
        "deviceId": DEVICE, "hostId": "local", "platform": "physical_ios", "name": "iPhone",
        "osVersion": "27.3", "transport": "usb", "locked": false, "orientation": "portrait",
        "scaleFactor": 3.0
    })
}

fn spawn(state: FakeState) -> Fake {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("field.sock");
    let listener = UnixListener::bind(&sock).unwrap();
    let state = Arc::new(Mutex::new(state));
    let bg_observe_gate: Arc<Mutex<Option<BgObserveGate>>> = Arc::new(Mutex::new(None));
    let writes = Arc::new(Mutex::new(Vec::new()));
    let (state_t, gate_t, writes_t) = (
        Arc::clone(&state),
        Arc::clone(&bg_observe_gate),
        Arc::clone(&writes),
    );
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
            let method = req["method"].as_str().unwrap_or("").to_owned();
            let params = req["params"].clone();
            let st = state_t.lock().unwrap().clone();
            if method == "observe" && params["background"] == true {
                let gate = gate_t.lock().unwrap().take();
                if let Some(gate) = gate {
                    let _ = gate.reached.send(());
                    let _ = gate.release.await;
                }
            }
            let result = match method.as_str() {
                "observe" if st.hung && params["background"] == true => {
                    let mut out = json!({
                        "id": id, "ok": false,
                        "error": { "code": "ax_timeout", "message": "timed out" }
                    })
                    .to_string();
                    out.push('\n');
                    let _ = write_half.write_all(out.as_bytes()).await;
                    continue;
                }
                "lock_state" => json!({ "lockState": "unlocked" }),
                "refresh_devices" if st.refresh_fails => {
                    let mut out = json!({
                        "id": id, "ok": false,
                        "error": { "code": "usbmuxd_unreachable", "message": "no answer" }
                    })
                    .to_string();
                    out.push('\n');
                    let _ = write_half.write_all(out.as_bytes()).await;
                    continue;
                }
                "list_devices" | "refresh_devices" | "describe" => {
                    json!({ "devices": if st.connected { vec![device_row()] } else { vec![] } })
                }
                "observe" => json!({
                    "verdict": "confirmed", "effect": "done", "snapshotId": "snap_field_1",
                    "errorCode": null, "nothingSent": false,
                    "detail": {
                        "method": "phone.observe", "deviceId": DEVICE, "snapshotId": "snap_field_1",
                        "platform": "physical_ios", "foregroundBundle": "si.goat.goat2.mobile",
                        "locked": false, "secureScreenDetected": false,
                        "privacyCurtainActive": false, "elements": []
                    }
                }),
                "control" if params["action"] == "status" => json!({
                    "deviceId": DEVICE, "allowControl": true, "paused": false,
                    "owner": st.lease_owner, "controlEpoch": 9
                }),
                "status" | "ping" => json!({}),
                // The host's own bookkeeping after a clean observe; it sends no input.
                "clear_taint" => json!(true),
                _ => {
                    writes_t.lock().unwrap().push((method.clone(), params));
                    if method == "control" {
                        json!({ "controlEpoch": 10 })
                    } else {
                        json!({
                            "verdict": "confirmed", "effect": "done", "snapshotId": null,
                            "errorCode": null, "nothingSent": false, "detail": {}
                        })
                    }
                }
            };
            let mut out = json!({ "id": id, "ok": true, "result": result }).to_string();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });
    Fake {
        state,
        bg_observe_gate,
        writes,
        server,
        adapter: Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock)),
        _dir: dir,
    }
}

fn ctx(call_id: u64, bound: bool, left: std::time::Duration) -> PhoneCallCtx {
    PhoneCallCtx {
        thread: ThreadId::new(THREAD),
        run_id: RunId::new("run-field"),
        turn_id: "turn-1".to_owned(),
        cell_id: "cell-1".to_owned(),
        call_id,
        binding: bound.then(|| PhoneBinding {
            device_id: DEVICE.to_owned(),
            control_epoch: Some(9),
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

const PLENTY: std::time::Duration = std::time::Duration::from_secs(60);

fn engine(fake: &Fake) -> Goat2PhoneEngine {
    Goat2PhoneEngine::with_access_policy(Arc::clone(&fake.adapter), Arc::new(AllowAllPhonePolicy))
}

#[tokio::test]
async fn observe_reports_the_host_curtain_that_refuses_input() {
    let fake = spawn(FakeState {
        connected: true,
        lease_owner: "screen-cell:t-field",
        hung: false,
        refresh_fails: false,
    });
    let engine = engine(&fake);
    fake.adapter
        .privacy_curtain()
        .set_device_curtain(DEVICE, true);

    let press = engine
        .call(
            ctx(1, true, PLENTY),
            PhoneMethod::PhonePress,
            json!({ "button": "home" }),
        )
        .await
        .expect_err("a curtained phone refuses input");
    assert_eq!(press.code(), "privacy_curtain_active");
    assert!(press.nothing_sent());

    let observed = engine
        .call(ctx(2, true, PLENTY), PhoneMethod::PhoneObserve, json!({}))
        .await
        .expect("observe still answers under a pause curtain");
    assert_eq!(
        observed.value["privacyCurtainActive"],
        json!(true),
        "observe must report the curtain input is refused on: {}",
        observed.value
    );
    assert_eq!(observed.value["privacyCurtainTrigger"], json!("paused"));
    assert!(press.next_step().unwrap_or_default().contains("resume"));

    // An emergency stop refuses observe too, and says so.
    fake.adapter.privacy_curtain().set_global_curtain(true);
    let stopped = engine
        .call(ctx(3, true, PLENTY), PhoneMethod::PhoneObserve, json!({}))
        .await
        .expect_err("observe refuses under an emergency stop");
    assert_eq!(stopped.code(), "privacy_curtain_active");
    assert!(
        stopped.message().contains("emergency stop"),
        "{}",
        stopped.message()
    );
    assert!(fake.writes.lock().unwrap().is_empty());
    fake.server.abort();
}

#[tokio::test]
async fn binding_an_unplugged_phone_releases_this_threads_lease() {
    let fake = spawn(FakeState {
        connected: false,
        lease_owner: "screen-cell:t-field",
        hung: false,
        refresh_fails: false,
    });
    let engine = engine(&fake);
    let err = engine
        .call(
            ctx(1, false, PLENTY),
            PhoneMethod::PhoneBind,
            json!({ "deviceId": DEVICE }),
        )
        .await
        .expect_err("an unplugged phone does not bind");
    assert_eq!(err.code(), "device_not_found");
    assert!(err.message().contains("was released"), "{}", err.message());
    assert!(err.next_step().unwrap_or_default().contains("device.close"));
    let writes = fake.writes.lock().unwrap().clone();
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert_eq!(writes[0].0, "control");
    assert_eq!(writes[0].1["action"], "release");
    assert_eq!(writes[0].1["owner"], "screen-cell:t-field");
    assert_eq!(writes[0].1["controlEpoch"], 9);
    fake.server.abort();
}

#[tokio::test]
async fn binding_an_unplugged_phone_leaves_another_threads_lease_alone() {
    let fake = spawn(FakeState {
        connected: false,
        lease_owner: "screen-cell:someone-else",
        hung: false,
        refresh_fails: false,
    });
    let engine = engine(&fake);
    let err = engine
        .call(
            ctx(1, false, PLENTY),
            PhoneMethod::PhoneBind,
            json!({ "deviceId": DEVICE }),
        )
        .await
        .expect_err("an unplugged phone does not bind");
    assert_eq!(err.code(), "device_not_found");
    assert!(!err.message().contains("was released"), "{}", err.message());
    assert!(err.next_step().unwrap_or_default().contains("device.close"));
    assert!(fake.writes.lock().unwrap().is_empty());
    fake.state.lock().unwrap().connected = true;
    fake.server.abort();
}

#[tokio::test]
async fn input_on_a_physical_phone_needs_cell_budget_to_see_its_outcome() {
    let fake = spawn(FakeState {
        connected: true,
        lease_owner: "screen-cell:t-field",
        hung: false,
        refresh_fails: false,
    });
    let engine = engine(&fake);
    engine
        .call(ctx(1, true, PLENTY), PhoneMethod::PhoneObserve, json!({}))
        .await
        .expect("observe identifies a physical iPhone");

    let short = std::time::Duration::from_secs(4);
    let err = engine
        .call(
            ctx(2, true, short),
            PhoneMethod::PhonePress,
            json!({ "button": "home" }),
        )
        .await
        .expect_err("4 s is too little for a physical-phone input");
    assert_eq!(err.code(), "deadline_exceeded");
    assert!(err.nothing_sent());
    assert!(fake.writes.lock().unwrap().is_empty());

    // Control calls never need budget.
    engine
        .call(
            ctx(3, true, short),
            PhoneMethod::PhoneReleaseControl,
            json!({}),
        )
        .await
        .expect("releasing control is allowed at any time");

    engine
        .call(
            ctx(4, true, PLENTY),
            PhoneMethod::PhonePress,
            json!({ "button": "home" }),
        )
        .await
        .expect("with enough budget the press goes ahead");
    assert!(
        fake.writes
            .lock()
            .unwrap()
            .iter()
            .any(|(method, _)| method == "act"),
        "the press reached the phone"
    );
    fake.server.abort();
}

/// #6367 review P1: the hung-app Home escape is for a single press only; a `phone.batch` press
/// step keeps batch rules and sends nothing.
#[tokio::test]
async fn hung_app_home_escape_is_single_press_only() {
    let fake = spawn(FakeState {
        connected: true,
        lease_owner: "screen-cell:t-field",
        hung: false,
        refresh_fails: false,
    });
    let engine = engine(&fake);
    engine
        .call(ctx(1, true, PLENTY), PhoneMethod::PhoneObserve, json!({}))
        .await
        .expect("observe the allowed app first");
    fake.state.lock().unwrap().hung = true;
    let acts = |fake: &Fake| {
        fake.writes
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == "act" || m == "batch")
            .count()
    };

    let batch = engine
        .call(
            ctx(2, true, PLENTY),
            PhoneMethod::PhoneBatch,
            json!({ "steps": [{ "method": "press", "args": { "button": "home" } }] }),
        )
        .await;
    match &batch {
        Ok(reply) => assert_ne!(reply.value["completedSteps"], json!(1), "{}", reply.value),
        Err(err) => assert!(err.nothing_sent(), "{err:?}"),
    }
    assert_eq!(
        acts(&fake),
        0,
        "a batch Home step must not escape: {batch:?}"
    );

    engine
        .call(
            ctx(3, true, PLENTY),
            PhoneMethod::PhonePress,
            json!({ "button": "home" }),
        )
        .await
        .expect("a single Home press leaves the hung app");
    assert_eq!(acts(&fake), 1);
    fake.server.abort();
}

/// #6350 review P2: an incomplete discovery (one platform failed) never releases the lease, since
/// the phone may still be connected.
#[tokio::test]
async fn an_incomplete_discovery_never_releases_the_lease() {
    let fake = spawn(FakeState {
        connected: false,
        lease_owner: "screen-cell:t-field",
        hung: false,
        refresh_fails: true,
    });
    let local = goat2_phone::MockPhoneDriver::new("sim-local-1");
    fake.adapter
        .register_device_driver(local.descriptor(), Arc::new(local))
        .await;
    let engine = engine(&fake);
    let err = engine
        .call(
            ctx(1, false, PLENTY),
            PhoneMethod::PhoneBind,
            json!({ "deviceId": DEVICE }),
        )
        .await
        .expect_err("a phone missing from an incomplete discovery does not bind");
    assert_eq!(err.code(), "device_not_found");
    assert!(!err.message().contains("was released"), "{}", err.message());
    assert!(fake.writes.lock().unwrap().is_empty());
    fake.server.abort();
}

/// #6408 P1: a slow accessibility/foreground read inside the adapter can burn the remaining cell
/// budget after the initial check in `call_inner`; the adapter must re-check before writing so no
/// input goes on the wire with too little time left to observe its outcome.
#[tokio::test(start_paused = true)]
async fn slow_foreground_read_refuses_input_when_budget_is_burned_before_write() {
    let fake = spawn(FakeState {
        connected: true,
        lease_owner: "screen-cell:t-field",
        hung: false,
        refresh_fails: false,
    });
    let engine = engine(&fake);
    engine
        .call(ctx(1, true, PLENTY), PhoneMethod::PhoneObserve, json!({}))
        .await
        .expect("observe identifies a physical iPhone");

    let (reached_tx, reached_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    *fake.bg_observe_gate.lock().unwrap() = Some(BgObserveGate {
        reached: reached_tx,
        release: release_rx,
    });

    // Starts with 12s left (> 10s physical budget), then the foreground read burns 4s so only 8s
    // remain right before the adapter writes the swipe.
    let call_fut = engine.call(
        ctx(2, true, std::time::Duration::from_secs(12)),
        PhoneMethod::PhoneSwipe,
        json!({ "startX": 100, "startY": 300, "endX": 100, "endY": 100 }),
    );
    tokio::pin!(call_fut);

    let ((), res) = tokio::join!(
        async {
            reached_rx
                .await
                .expect("adapter must run background foreground read before swipe");
            tokio::time::advance(std::time::Duration::from_secs(4)).await;
            let _ = release_tx.send(());
        },
        &mut call_fut,
    );
    let err = res.expect_err("burned budget before write must refuse cleanly");
    assert_eq!(err.code(), "deadline_exceeded");
    assert!(
        err.nothing_sent(),
        "nothing sent when budget burned: {err:?}"
    );
    assert!(
        fake.writes.lock().unwrap().is_empty(),
        "no device write may be sent after budget burned: {:?}",
        fake.writes.lock().unwrap()
    );
    fake.server.abort();
}

/// #6408 P1: a slow policy check (`check_mutation`) burning the cell budget after the entry check
/// in `call_inner` must refuse before dispatching to the adapter.
#[tokio::test(start_paused = true)]
async fn slow_policy_check_refuses_input_when_budget_is_burned_before_dispatch() {
    struct GatedPolicy {
        gate: Mutex<Option<BgObserveGate>>,
    }

    #[async_trait::async_trait]
    impl PhoneAccessPolicy for GatedPolicy {
        async fn check_readiness(&self, _thread: &ThreadId) -> PhoneReadiness {
            PhoneReadiness::Ready
        }

        async fn check_mutation(
            &self,
            _thread: &ThreadId,
            _device_id: &str,
        ) -> PhoneAccessDecision {
            let gate = self.gate.lock().unwrap().take();
            if let Some(gate) = gate {
                let _ = gate.reached.send(());
                let _ = gate.release.await;
            }
            PhoneAccessDecision::Allowed
        }
    }

    let fake = spawn(FakeState {
        connected: true,
        lease_owner: "screen-cell:t-field",
        hung: false,
        refresh_fails: false,
    });
    let policy = Arc::new(GatedPolicy {
        gate: Mutex::new(None),
    });
    let engine = Goat2PhoneEngine::with_access_policy(
        Arc::clone(&fake.adapter),
        Arc::clone(&policy) as Arc<dyn PhoneAccessPolicy>,
    );
    engine
        .call(ctx(1, true, PLENTY), PhoneMethod::PhoneObserve, json!({}))
        .await
        .expect("observe identifies a physical iPhone");

    let (reached_tx, reached_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    *policy.gate.lock().unwrap() = Some(BgObserveGate {
        reached: reached_tx,
        release: release_rx,
    });

    let call_fut = engine.call(
        ctx(2, true, std::time::Duration::from_secs(12)),
        PhoneMethod::PhoneSwipe,
        json!({ "startX": 100, "startY": 300, "endX": 100, "endY": 100 }),
    );
    tokio::pin!(call_fut);

    let ((), res) = tokio::join!(
        async {
            reached_rx.await.expect("policy check_mutation must run");
            tokio::time::advance(std::time::Duration::from_secs(4)).await;
            let _ = release_tx.send(());
        },
        &mut call_fut,
    );
    let err = res.expect_err("burned budget during policy check must refuse cleanly");
    assert_eq!(err.code(), "deadline_exceeded");
    assert!(
        err.nothing_sent(),
        "nothing sent when budget burned: {err:?}"
    );
    assert!(
        fake.writes.lock().unwrap().is_empty(),
        "no device write may be sent after budget burned: {:?}",
        fake.writes.lock().unwrap()
    );
    fake.server.abort();
}
