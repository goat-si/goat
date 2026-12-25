//! Two-host integration tests for Remote Phone Use over Pen 2 (`screen.phone({ host })`, S6 / 6C-3):
//! an agent on Mac A drives a simulator or emulator attached to Mac B through Mac A's real routing
//! engine, `/mesh/rpc` and Mac B's handler. Mac B decides by its `remoteLiveAccess.devices`, its
//! physical phone switch and its peer trust; `fillSecret` never leaves Mac A (INV-4).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use goat2_contracts::{LiveAccessMode, RunId, ThreadId};
use goat2_host::api::McpHost;
use goat2_host::screen::phone_port::{
    AppLimits, Effect, PhoneBinding, PhoneCallCtx, PhoneControlLease, PhoneEngine, PhoneError,
    PhoneMethod, PhoneReadiness, PhoneReply,
};
use goat2_host::ws::peer::PeerRole;
use serde_json::{Value, json};

mod remote_settings_support;
use remote_settings_support::*;

const SIM: &str = "11111111-2222-3333-4444-555555555555";
const EMU: &str = "emulator-5554";
const IPHONE: &str = "00008110-0011223344556677";

/// One call Mac B's engine saw: method, its caller thread, bound device, arguments.
type SeenCall = (PhoneMethod, String, Option<String>, Value);

/// Mac B's phone engine: records what reaches it, as Mac B's own engine would run it.
#[derive(Default)]
struct RecordingEngine {
    calls: Mutex<Vec<SeenCall>>,
    /// The phone's control lease (a claim gives it to the claiming thread, epoch 7).
    lease: Mutex<Option<PhoneControlLease>>,
}

impl RecordingEngine {
    fn methods(&self) -> Vec<PhoneMethod> {
        self.calls.lock().unwrap().iter().map(|c| c.0).collect()
    }
}

#[async_trait]
impl PhoneEngine for RecordingEngine {
    async fn readiness(&self, _thread: &ThreadId) -> PhoneReadiness {
        PhoneReadiness::Ready
    }

    async fn call(
        &self,
        ctx: PhoneCallCtx,
        method: PhoneMethod,
        args: Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.calls.lock().unwrap().push((
            method,
            ctx.thread.as_str().to_owned(),
            ctx.binding.as_ref().map(|b| b.device_id.clone()),
            args.clone(),
        ));
        if method == PhoneMethod::PhoneClaimControl {
            *self.lease.lock().unwrap() = Some(PhoneControlLease {
                owner: Some(format!("screen-cell:{}", ctx.thread.as_str())),
                control_epoch: 7,
            });
        }
        let value = if method == PhoneMethod::PhoneBind {
            let id = args["deviceId"].as_str().unwrap_or_default();
            json!({"deviceId": id, "binding": {"deviceId": id, "controlEpoch": null}})
        } else {
            json!({"ok": true})
        };
        Ok(PhoneReply {
            value,
            effect: if method.is_effecting() {
                Effect::Started
            } else {
                Effect::NotSent
            },
            image: None,
        })
    }

    async fn emergency_stop_all(&self) -> Value {
        json!({})
    }

    async fn control_lease(&self, _device_id: &str) -> Option<PhoneControlLease> {
        self.lease.lock().unwrap().clone()
    }
}

/// Mac B with a booted iOS Simulator, a booted Android emulator and a physical iPhone, and the
/// recording engine; Mac A has no phones of its own.
async fn phone_mesh() -> (Mesh, Arc<RecordingEngine>, tempfile::TempDir) {
    use goat2_host_device::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
    let fake = FakeDeviceHost::with_android(vec![
        FakeHubDevice::ios(SIM, "iPhone 17").booted(),
        FakeHubDevice::android(EMU, "Pixel 9").booted(),
        FakeHubDevice::ios(IPHONE, "Phone of B").booted().physical(),
    ]);
    let dir = tempfile::tempdir().unwrap();
    let service = goat2_host_device::DeviceService::with_host(
        dir.path().to_path_buf(),
        "ui-token".into(),
        fake,
    );
    enable_device_support(&service, false).await;
    service.set_android_adb_probe_for_test(Arc::new(|_serial, _read| None));
    let engine = Arc::new(RecordingEngine::default());
    let on_b = engine.clone();
    let mesh = Mesh::with_b_options(move |opts| {
        opts.devices = Some(service);
        opts.phone_engine = Some(on_b as Arc<dyn PhoneEngine>);
    })
    .await;
    (mesh, engine, dir)
}

/// The engine Mac A's screen cells use (the router).
fn router_of(host: &goat2_host::core::Host) -> Arc<dyn PhoneEngine> {
    McpHost::screen_supervisor(host.mcp())
        .unwrap()
        .phone_engine()
        .unwrap()
        .clone()
}

fn ctx(binding: Option<&PhoneBinding>) -> PhoneCallCtx {
    PhoneCallCtx {
        thread: ThreadId::new("thr_agent"),
        run_id: RunId::new("run-1"),
        turn_id: "turn-1".into(),
        cell_id: "cell-1".into(),
        call_id: 1,
        binding: binding.cloned(),
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(10),
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    }
}

async fn bind(engine: &Arc<dyn PhoneEngine>, args: Value) -> Result<PhoneBinding, PhoneError> {
    let reply = engine.call(ctx(None), PhoneMethod::PhoneBind, args).await?;
    Ok(serde_json::from_value(reply.value["binding"].clone()).unwrap())
}

fn set_devices_access(mesh: &Mesh, mode: LiveAccessMode) {
    mesh.b
        .host
        .settings_store()
        .update(|s| s.remote_live_access.devices = mode)
        .unwrap();
}

#[tokio::test]
async fn owner_advertises_remote_phone_beside_live_access() {
    let (mesh, _engine, _dir) = phone_mesh().await;
    let hello = goat2_host::ws::peer::hello_for_host(&mesh.b.host);
    for cap in [
        goat2_contracts::LIVE_ACCESS_CAPABILITY,
        goat2_contracts::remote_phone::REMOTE_PHONE_CAPABILITY,
    ] {
        assert!(
            hello.capabilities.iter().any(|c| c == cap),
            "{cap}: {:?}",
            hello.capabilities
        );
    }
    mesh.close().await;
}

#[tokio::test]
async fn control_drives_a_remote_simulator_as_the_owners_own_caller() {
    let (mesh, engine, _dir) = phone_mesh().await;
    let phone = router_of(&mesh.a.host);
    // No deviceId: Mac B picks a booted simulator or emulator, never its physical iPhone.
    let binding = bind(&phone, json!({"deviceId": "auto", "host": "device-b"}))
        .await
        .unwrap();
    assert_eq!(binding.host.as_deref(), Some("device-b"));
    assert!(
        binding.device_id == SIM || binding.device_id == EMU,
        "{binding:?}"
    );

    phone
        .call(ctx(Some(&binding)), PhoneMethod::PhoneObserve, json!({}))
        .await
        .unwrap();
    phone
        .call(
            ctx(Some(&binding)),
            PhoneMethod::PhoneClaimControl,
            json!({}),
        )
        .await
        .unwrap();
    let tap = phone
        .call(
            ctx(Some(&binding)),
            PhoneMethod::PhoneTap,
            json!({"x": 10, "y": 20}),
        )
        .await
        .unwrap();
    assert_eq!(tap.effect, Effect::Started);
    assert_eq!(tap.value["host"], "device-b");

    let calls = engine.calls.lock().unwrap().clone();
    assert_eq!(
        calls.iter().map(|c| c.0).collect::<Vec<_>>(),
        vec![
            PhoneMethod::PhoneBind,
            PhoneMethod::PhoneObserve,
            PhoneMethod::PhoneClaimControl,
            PhoneMethod::PhoneTap
        ]
    );
    for (_, thread, _, _) in calls.iter() {
        assert_eq!(
            thread, "peer:node-a:thr_agent",
            "Mac B runs it as this remote caller"
        );
    }
    assert_eq!(calls[3].2.as_deref(), Some(binding.device_id.as_str()));
    assert_eq!(calls[3].3, json!({"x": 10, "y": 20}));
    mesh.close().await;
}

#[tokio::test]
async fn view_allows_reads_only_and_off_refuses_the_phone() {
    let (mesh, engine, _dir) = phone_mesh().await;
    let phone = router_of(&mesh.a.host);
    let binding = bind(&phone, json!({"deviceId": SIM, "host": "device-b"}))
        .await
        .unwrap();

    set_devices_access(&mesh, LiveAccessMode::View);
    phone
        .call(ctx(Some(&binding)), PhoneMethod::PhoneObserve, json!({}))
        .await
        .expect("view still reads the phone");
    for (method, args) in [
        (PhoneMethod::PhoneListApps, json!({"query": "설정"})),
        (PhoneMethod::PhoneAssert, json!({"text": "General"})),
    ] {
        phone
            .call(ctx(Some(&binding)), method, args)
            .await
            .unwrap_or_else(|e| panic!("view allows {method:?}: {e:?}"));
    }
    let err = phone
        .call(
            ctx(Some(&binding)),
            PhoneMethod::PhoneBatch,
            json!({"steps": [{"method": "assert", "args": {"text": "x"}}], "finalObserve": {"token": "x"}}),
        )
        .await
        .unwrap_err();
    assert!(err.nothing_sent(), "{err:?}");
    for (method, args) in [
        (PhoneMethod::PhoneTap, json!({"x": 1, "y": 1})),
        (PhoneMethod::PhoneType, json!({"ref": "@e1", "text": "hi"})),
        (PhoneMethod::PhoneClaimControl, json!({})),
    ] {
        let err = phone
            .call(ctx(Some(&binding)), method, args)
            .await
            .unwrap_err();
        assert_eq!(err.code(), "live_access_view_only", "{method:?}");
        assert!(err.nothing_sent(), "{method:?}");
    }

    set_devices_access(&mesh, LiveAccessMode::Off);
    for (method, args) in [
        (PhoneMethod::PhoneObserve, json!({})),
        (PhoneMethod::PhoneListApps, json!({})),
        (PhoneMethod::PhoneAssert, json!({"text": "General"})),
    ] {
        let err = phone
            .call(ctx(Some(&binding)), method, args)
            .await
            .unwrap_err();
        assert_eq!(err.code(), "live_access_off", "{method:?}");
    }
    let err = bind(&phone, json!({"deviceId": SIM, "host": "device-b"}))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "live_access_off");
    assert!(err.nothing_sent());
    // Stopping and giving back still work while off.
    phone
        .call(ctx(Some(&binding)), PhoneMethod::PhoneReleaseHid, json!({}))
        .await
        .unwrap();

    assert_eq!(
        engine.methods(),
        vec![
            PhoneMethod::PhoneBind,
            PhoneMethod::PhoneObserve,
            PhoneMethod::PhoneListApps,
            PhoneMethod::PhoneAssert,
            PhoneMethod::PhoneReleaseHid
        ],
        "no refused call reached Mac B's phone"
    );
    mesh.close().await;
}

#[tokio::test]
async fn a_physical_phone_fails_closed_until_its_owner_allows_it() {
    let (mesh, engine, _dir) = phone_mesh().await;
    let phone = router_of(&mesh.a.host);
    let err = bind(&phone, json!({"deviceId": IPHONE, "host": "device-b"}))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "remote_physical_phone_refused");
    assert!(err.nothing_sent());
    // A forged binding to it is refused too, before Mac B's engine.
    let forged = PhoneBinding {
        device_id: IPHONE.into(),
        control_epoch: None,
        host: Some("device-b".into()),
    };
    let err = phone
        .call(
            ctx(Some(&forged)),
            PhoneMethod::PhoneTap,
            json!({"x": 1, "y": 1}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "remote_physical_phone_refused");
    assert!(engine.methods().is_empty(), "nothing reached the iPhone");

    // Mac B's owner opens physical phones to remote agents (local route only).
    mesh.b
        .host
        .devices()
        .set_remote_agent_physical_devices(true)
        .await
        .unwrap();
    let binding = bind(&phone, json!({"deviceId": IPHONE, "host": "device-b"}))
        .await
        .unwrap();
    assert_eq!(binding.device_id, IPHONE);
    mesh.close().await;
}

#[tokio::test]
async fn fill_secret_and_wait_auth_never_leave_this_machine() {
    let (mesh, engine, _dir) = phone_mesh().await;
    let phone = router_of(&mesh.a.host);
    let binding = bind(&phone, json!({"deviceId": EMU, "host": "device-b"}))
        .await
        .unwrap();
    let before = engine.methods().len();
    let err = phone
        .call(
            ctx(Some(&binding)),
            PhoneMethod::PhoneFillSecret,
            json!({"handle": {"ref": "secret:bank-pin"}, "mode": "keypad"}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "secret_fill_remote_refused");
    assert!(err.nothing_sent());
    let err = phone
        .call(
            ctx(Some(&binding)),
            PhoneMethod::PhoneWaitAuth,
            json!({"reason": "unlock"}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "remote_phone_unsupported");
    assert_eq!(
        engine.methods().len(),
        before,
        "Mac B never saw either call"
    );
    mesh.close().await;
}

#[tokio::test]
async fn workers_voters_and_phones_cannot_drive_remote_phones() {
    let (mesh, engine, _dir) = phone_mesh().await;
    let phone = router_of(&mesh.a.host);
    for role in [PeerRole::Worker, PeerRole::Voter, PeerRole::Phone] {
        mesh.access.set_member_role("node-a", role);
        let err = bind(&phone, json!({"deviceId": SIM, "host": "device-b"}))
            .await
            .unwrap_err();
        assert!(err.nothing_sent(), "{role:?}: {}", err.code());
    }
    assert!(
        engine.methods().is_empty(),
        "no role below a full peer reached the phone"
    );
    mesh.access.set_member_role("node-a", PeerRole::Peer);
    bind(&phone, json!({"deviceId": SIM, "host": "device-b"}))
        .await
        .unwrap();
    mesh.close().await;
}

#[tokio::test]
async fn an_owner_without_remote_phone_is_remote_outdated() {
    let a = open_test_host("device-a", "Mac A").await;
    a.host.set_peer_dialer(Arc::new(CapsDialer(vec![
        "cards",
        goat2_host::ws::peer::MESH_CAP_REMOTE_DISPATCH,
        goat2_contracts::LIVE_ACCESS_CAPABILITY,
    ])));
    let phone = router_of(&a.host);
    let err = bind(&phone, json!({"deviceId": SIM, "host": "device-b"}))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "remote_outdated");
    assert!(err.nothing_sent());
    a.host.shutdown().await;
}

#[tokio::test]
async fn input_under_another_holders_lease_never_reaches_the_phone() {
    let (mesh, engine, _dir) = phone_mesh().await;
    let phone = router_of(&mesh.a.host);
    let binding = bind(&phone, json!({"deviceId": SIM, "host": "device-b"}))
        .await
        .unwrap();
    // A thread on Mac B holds the simulator under epoch 3; the remote caller replays that epoch.
    *engine.lease.lock().unwrap() = Some(PhoneControlLease {
        owner: Some("screen-cell:thr_local_on_b".into()),
        control_epoch: 3,
    });
    let replayed = PhoneBinding {
        control_epoch: Some(3),
        ..binding.clone()
    };
    for (b, method, args) in [
        (&replayed, PhoneMethod::PhoneTap, json!({"ref": "@e1"})),
        (
            &binding,
            PhoneMethod::PhoneType,
            json!({"ref": "@e1", "text": "x"}),
        ),
        (&replayed, PhoneMethod::PhoneTap, json!({"x": 1, "y": 1})),
    ] {
        let err = phone.call(ctx(Some(b)), method, args).await.unwrap_err();
        assert_eq!(err.code(), "control_not_held", "{method:?}");
        assert!(err.nothing_sent(), "{method:?}");
    }
    assert_eq!(
        engine.methods(),
        vec![PhoneMethod::PhoneBind],
        "only the bind ran on Mac B"
    );
    mesh.close().await;
}
