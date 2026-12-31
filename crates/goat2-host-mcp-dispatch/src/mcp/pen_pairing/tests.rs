//! Guided Pen pairing and VM attach/detach (`pen.*`): who may call, what a person approves, and where an
//! invite may appear.

#[cfg(unix)]
use std::path::Path;
use std::sync::Arc;

use goat2_contracts::bot::{BotRole, BotTrustOrigin};
use goat2_contracts::{MachineRef, RequestOutcome, RuntimeMode, ThreadKind};
use goat2_host_mesh::pen_links::{
    Bindings, PeerTransport, PenLinks, Refusal as BindingRefusal, TransportFuture,
};
use goat2_host_mesh::phones::{NodeInfo, Phones};
use goat2_host_mesh::remote_links::RemoteLinks;
use goat2_mesh::link::LinkError;
use goat2_mesh::pen::{PenChannel, ServiceKey, ServiceTarget, SnapshotMember, register_on};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

use crate::api::{Caller, SurfaceResult};
use crate::core::Host;
use crate::mcp::extra_dispatch::handle_host;
use crate::mcp::extra_dispatch::test_support::{
    make_host, resolve_approval, start_thread_with_mode,
};

const LOCAL_PEN_NODE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const VM_PEN_NODE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
const VM_NEW_PEN_NODE: &str = "cccccccccccccccccccccccccc";
const VM_DEVICE_ID: &str = "device-cc-15";
const VM_NAME: &str = "cc-15";
const PHONE_NOISE_PUB: &str = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";

struct StubTransport;

impl PeerTransport for StubTransport {
    fn open(&self, _target: ServiceTarget) -> TransportFuture {
        Box::pin(async { Err(LinkError::Unreachable) })
    }
}

struct TestLab {
    host: Host,
    _codex: crate::engine::fake::FakeEngine,
    _dir: tempfile::TempDir,
    full: Caller,
    auto: Caller,
    pen_links: Arc<PenLinks>,
    bindings: Arc<Bindings>,
}

impl Drop for TestLab {
    fn drop(&mut self) {
        self.pen_links.stop();
    }
}

async fn setup_lab() -> TestLab {
    let (host, codex, dir) = make_host().await;
    host.set_machine_for_test(MachineRef {
        node_id: "hub-mac".into(),
        name: "mbp-hub".into(),
    });
    let bindings = Arc::new(Bindings::in_memory());
    bindings
        .check_and_bind(VM_DEVICE_ID, VM_PEN_NODE, "2026-12-28T00:00:00Z")
        .unwrap();
    let pen_links = PenLinks::with_transport(
        Arc::new(StubTransport),
        LOCAL_PEN_NODE.into(),
        RemoteLinks::new(),
        Arc::clone(&bindings),
        Arc::clone(host.identity_alerts()),
        None,
    );
    pen_links.sync(&[SnapshotMember {
        node_id: VM_PEN_NODE.into(),
        name: VM_NAME.into(),
        noise_pub: "pub-cc-15".into(),
        online: true,
    }]);
    *host.pen_links_slot().lock().unwrap() = Some(Arc::clone(&pen_links));
    let cwd = dir.path().display().to_string();
    let (_, full) =
        start_thread_with_mode(&host, &codex, "pen-full", &cwd, RuntimeMode::FullAccess).await;
    let (_, auto) =
        start_thread_with_mode(&host, &codex, "pen-auto", &cwd, RuntimeMode::Auto).await;
    TestLab {
        host,
        _codex: codex,
        _dir: dir,
        full,
        auto,
        pen_links,
        bindings,
    }
}

impl TestLab {
    async fn call(&self, caller: &Caller, path: &str, args: Value) -> SurfaceResult {
        handle_host(&self.host, caller, path, args)
            .await
            .expect("pen.* is dispatched")
    }

    async fn ok(&self, caller: &Caller, path: &str, args: Value) -> Value {
        match self.call(caller, path, args).await {
            SurfaceResult::Ok { value, .. } => value,
            other => panic!("{path}: expected ok, got {other:?}"),
        }
    }

    /// The request id and the text of the card that a call opened.
    async fn asks(&self, caller: &Caller, path: &str, args: Value) -> (String, String) {
        let SurfaceResult::NeedsHuman { handoff, .. } = self.call(caller, path, args).await else {
            panic!("{path}: expected needs_human");
        };
        assert_eq!(
            (handoff.kind.as_str(), handoff.target_path.as_str()),
            ("approval", path)
        );
        let lines = self.host.store().read_after(&caller.thread_id, 0).unwrap();
        let card = lines.into_iter().find_map(|line| match line.event {
            goat2_contracts::LogEvent::RequestOpened(opened)
                if opened.request_id.as_str() == handoff.handoff_id =>
            {
                opened.context
            }
            _ => None,
        });
        (handoff.handoff_id, card.expect("the card has a text"))
    }

    async fn answer(&self, caller: &Caller, id: &str, outcome: RequestOutcome) {
        resolve_approval(&self.host, &caller.thread_id, id, outcome).await;
    }

    fn enabled(&self) -> Option<bool> {
        self.pen_links.machine_enabled(VM_DEVICE_ID)
    }

    fn log_text(&self, caller: &Caller) -> String {
        serde_json::to_string(&self.host.store().read_after(&caller.thread_id, 0).unwrap()).unwrap()
    }
}

fn reason(result: &SurfaceResult) -> &str {
    result.error().map_or("", |error| error.reason.as_str())
}

fn detach(key: &str) -> Value {
    json!({"target": VM_NAME, "mode": "disable", "clientRequestId": key})
}

async fn install_fake_phones(host: &Host) -> Arc<Phones> {
    let (a, b) = tokio::io::duplex(1 << 16);
    tokio::spawn(async move {
        let mut r = BufReader::new(b);
        let mut line = String::new();
        r.read_line(&mut line).await.unwrap();
        r.get_mut()
            .write_all(b"{\"t\":\"registered\",\"id\":\"r1\",\"name\":\"goat2\",\"port\":1}\n")
            .await
            .unwrap();
        loop {
            let mut op = String::new();
            if r.read_line(&mut op).await.unwrap_or(0) == 0 {
                return;
            }
            let v: Value = serde_json::from_str(&op).unwrap();
            let answer = match v["op"].as_str() {
                Some("service.invite") => json!({"t": "invite", "id": v["id"]}),
                Some("service.invite.cancel") => {
                    json!({"t": "invite-cancelled", "id": v["id"], "was": "live"})
                }
                Some("service.clients.vouch") => json!({"t": "vouched", "gen": v["gen"]}),
                _ => json!({"t": "clients", "gen": v["gen"]}),
            };
            r.get_mut()
                .write_all(format!("{answer}\n").as_bytes())
                .await
                .unwrap();
        }
    });
    let reg = Arc::new(
        register_on(a, "goat2", 1, &ServiceKey::random())
            .await
            .unwrap(),
    );
    let phones = host.phones_or_init(|| Arc::new(Phones::in_memory()));
    phones.set_node(Some(NodeInfo {
        channel: PenChannel::Release,
        node_id: LOCAL_PEN_NODE.into(),
        noise_pub: [9u8; 32],
        relays: goat2_host_mesh::phones::allowed_relays(PenChannel::Release),
    }));
    phones.attach(reg).await;
    phones
}

#[cfg(unix)]
async fn spawn_fake_pen_socket(data_dir: &Path, reply: String) -> tokio::task::JoinHandle<()> {
    let node = goat2_host_peer::pen::pen_node(data_dir);
    std::fs::create_dir_all(&node.dir).unwrap();
    let channel = match node.channel {
        PenChannel::Release => "release",
        PenChannel::Dev => "dev",
    };
    std::fs::write(node.dir.join("channel"), channel).unwrap();
    let sock = node.socket_path();
    let _ = std::fs::remove_file(&sock);
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = tokio::io::split(stream);
        let mut req = Vec::new();
        BufReader::new(read)
            .read_until(b'\n', &mut req)
            .await
            .unwrap();
        write.write_all(reply.as_bytes()).await.unwrap();
    })
}

#[tokio::test]
async fn full_access_attaches_detaches_retrusts_and_forgets_a_machine_directly() {
    let lab = setup_lab().await;
    lab.ok(&lab.full, "pen.unpair_machine", detach("vm-1"))
        .await;
    assert_eq!(lab.enabled(), Some(false));
    let enable = json!({"mode": "enable", "target": VM_NAME, "clientRequestId": "vm-2"});
    lab.ok(&lab.full, "pen.pair_machine", enable).await;
    assert_eq!(lab.enabled(), Some(true));

    lab.host.identity_alerts().raise(
        VM_NEW_PEN_NODE,
        VM_DEVICE_ID,
        BindingRefusal::DeviceHeld {
            holder: VM_PEN_NODE.to_owned(),
        },
        Some(MachineRef {
            node_id: VM_DEVICE_ID.into(),
            name: VM_NAME.into(),
        }),
    );
    let retrust = json!({
        "mode": "retrust", "penNodeId": VM_NEW_PEN_NODE, "deviceId": VM_DEVICE_ID,
        "clientRequestId": "vm-3",
    });
    let trusted = lab.ok(&lab.full, "pen.pair_machine", retrust.clone()).await;
    assert_eq!(trusted["formerPenNodeId"], VM_PEN_NODE);
    let bound = lab.pen_links.bound_node_for_device(VM_DEVICE_ID);
    assert_eq!(bound.as_deref(), Some(VM_NEW_PEN_NODE));
    let settled = lab.call(&lab.full, "pen.pair_machine", retrust).await;
    assert!(!settled.is_ok(), "the alert is gone: {settled:?}");

    let forget = json!({"target": VM_DEVICE_ID, "mode": "forget", "clientRequestId": "vm-4"});
    lab.ok(&lab.full, "pen.unpair_machine", forget).await;
    assert!(!lab.pen_links.is_bound_device(VM_DEVICE_ID));
    assert!(!lab.log_text(&lab.full).contains("request_opened"));
}

#[tokio::test]
async fn elsewhere_one_card_names_the_machine_and_covers_one_call_in_one_state() {
    let lab = setup_lab().await;
    let mut first = detach("ask-1");
    first["reason"] = json!("Pause it goat2pen1_SHOULD_SCRUB_IN_REASON");
    let (id, card) = lab
        .asks(&lab.auto, "pen.unpair_machine", first.clone())
        .await;
    for shown in [
        VM_NAME,
        VM_DEVICE_ID,
        VM_PEN_NODE,
        "fingerprint",
        "noise key",
    ] {
        assert!(card.contains(shown), "{shown}: {card}");
    }
    assert!(!card.contains("SHOULD_SCRUB"), "{card}");
    assert_eq!(lab.enabled(), Some(true), "nothing runs before the answer");
    lab.answer(&lab.auto, &id, RequestOutcome::Accept).await;

    // The approval holds neither for another call nor for another action.
    let (other, _) = lab
        .asks(&lab.auto, "pen.unpair_machine", detach("ask-2"))
        .await;
    let forget = json!({"target": VM_NAME, "mode": "forget", "clientRequestId": "ask-1"});
    let (harder, _) = lab.asks(&lab.auto, "pen.unpair_machine", forget).await;
    assert!(id != other && id != harder && other != harder);
    lab.ok(&lab.auto, "pen.unpair_machine", first.clone()).await;
    assert_eq!(lab.enabled(), Some(false));

    // Back in the same position by another way is another state, so the used approval is spent.
    lab.pen_links
        .set_machine_enabled(VM_DEVICE_ID, true)
        .unwrap();
    let (again, _) = lab.asks(&lab.auto, "pen.unpair_machine", first).await;
    assert_ne!(id, again);
    lab.answer(&lab.auto, &again, RequestOutcome::Decline).await;
    let refused = lab
        .call(&lab.auto, "pen.unpair_machine", detach("ask-1"))
        .await;
    assert!(!refused.is_ok(), "{refused:?}");
    assert_eq!(lab.enabled(), Some(true));
}

#[tokio::test]
async fn an_offline_machine_shows_its_real_node_and_a_rebind_voids_the_approval() {
    let lab = setup_lab().await;
    lab.pen_links.sync(&[]);
    let args = json!({"target": VM_DEVICE_ID, "clientRequestId": "offline-1"});
    let (id, card) = lab
        .asks(&lab.auto, "pen.unpair_machine", args.clone())
        .await;
    assert!(card.contains(VM_PEN_NODE), "{card}");
    lab.answer(&lab.auto, &id, RequestOutcome::Accept).await;
    lab.bindings
        .rebind(VM_DEVICE_ID, VM_NEW_PEN_NODE, "2026-12-29T00:00:00Z");
    let (again, card) = lab.asks(&lab.auto, "pen.unpair_machine", args).await;
    assert_ne!(id, again);
    assert!(card.contains(VM_NEW_PEN_NODE), "{card}");
    assert_eq!(lab.enabled(), Some(true));
}

#[tokio::test]
async fn unattended_runs_ask_and_restricted_or_ended_callers_are_refused() {
    let lab = setup_lab().await;
    let path = "pen.unpair_machine";
    let unattended = crate::control::tests::unattended_run(&lab.host, &lab.full.thread_id).await;
    lab.asks(&unattended, path, detach("routine")).await;

    let worker = Caller {
        kind: ThreadKind::Worker,
        ..lab.full.clone()
    };
    let refused = lab.call(&worker, path, detach("worker")).await;
    assert_eq!(reason(&refused), "not_allowed");

    let card = lab.host.store().card(&lab.full.thread_id).unwrap();
    let bot = goat2_host_core::bot::registry::create_bot(
        &lab.host,
        "Pairing bot".into(),
        "test".into(),
        serde_json::from_value(json!({"shape": "circle", "color": "blue", "goat": false})).unwrap(),
        card.engine.model_selection.clone(),
        BotRole::Member,
    )
    .unwrap();
    goat2_host_core::bot::registry::update_bot(&lab.host, &bot.bot_id, |bot| {
        bot.trust_origin = BotTrustOrigin::SharedExternal;
    })
    .unwrap();
    let shared = Caller {
        thread_id: bot.session_thread_id.clone(),
        kind: ThreadKind::Bot,
        ..lab.full.clone()
    };
    let refused = lab.call(&shared, path, detach("shared")).await;
    assert_eq!(reason(&refused), "not_allowed");

    let ended = Caller {
        run_id: "run-ended".into(),
        ..lab.full.clone()
    };
    let refused = lab.call(&ended, path, detach("ended")).await;
    assert_eq!(reason(&refused), "no_active_run");
    assert_eq!(lab.enabled(), Some(true));
}

#[tokio::test]
async fn a_phone_is_invited_answered_with_its_code_and_cancelled() {
    let lab = setup_lab().await;
    let phones = install_fake_phones(&lab.host).await;
    let path = "pen.create_phone_invite";
    let created = lab
        .ok(&lab.full, path, json!({"clientRequestId": "ph-1"}))
        .await;
    let qr = created["invite"]["qr"].as_str().unwrap();
    assert!(qr.starts_with("goat2://pair"), "{created}");
    assert_eq!(created["ttlSeconds"], 120);
    assert!(!lab.log_text(&lab.full).contains(qr));
    let invite_id = created["inviteId"].as_str().unwrap().to_owned();

    let (pairing_id, _rx) = phones
        .start_pairing(
            &invite_id,
            PHONE_NOISE_PUB,
            "482913".to_owned(),
            "Owner iPhone".to_owned(),
            "ios".to_owned(),
            None,
        )
        .expect("pairing started");
    let listed = lab
        .ok(&lab.auto, "pen.phone_pairings", json!({}))
        .await
        .to_string();
    assert!(listed.contains("482913"), "{listed}");
    assert!(
        !listed.contains(PHONE_NOISE_PUB) && !listed.contains(qr),
        "{listed}"
    );

    let path = "pen.answer_phone_pairing";
    let accept = json!({"pairingId": pairing_id, "accept": true, "clientRequestId": "ph-2"});
    let (id, card) = lab.asks(&lab.auto, path, accept.clone()).await;
    assert!(
        card.contains("482913") && card.contains("Owner iPhone"),
        "{card}"
    );
    assert!(phones.rows().is_empty());
    lab.answer(&lab.auto, &id, RequestOutcome::Accept).await;
    lab.ok(&lab.auto, path, accept).await;
    assert_eq!(phones.rows().len(), 1);
    assert_eq!(phones.rows()[0].name, "Owner iPhone");

    let unknown = json!({"pairingId": "pairing-none", "accept": false, "clientRequestId": "ph-6"});
    let refused = lab.call(&lab.full, path, unknown).await;
    assert!(!refused.is_ok(), "{refused:?}");

    let path = "pen.cancel_phone_invite";
    let used = json!({"inviteId": invite_id, "clientRequestId": "ph-3"});
    assert_eq!(
        reason(&lab.call(&lab.full, path, used).await),
        "invite_not_live"
    );
    let args = json!({"clientRequestId": "ph-4"});
    let second = lab.ok(&lab.full, "pen.create_phone_invite", args).await;
    let live = json!({"inviteId": second["inviteId"], "clientRequestId": "ph-5"});
    lab.ok(&lab.full, path, live).await;

    let args = json!({"clientRequestId": "ph-7"});
    let third = lab.ok(&lab.full, "pen.create_phone_invite", args).await;
    let (pairing_id, _rx) = phones
        .start_pairing(
            third["inviteId"].as_str().unwrap(),
            "Z2dnZ2dnZ2dnZ2dnZ2dnZ2dnZ2dnZ2dnZ2dnZ2dnZ2c",
            "115599".to_owned(),
            "Stranger".to_owned(),
            "ios".to_owned(),
            None,
        )
        .expect("pairing started");
    let decline = json!({"pairingId": pairing_id, "accept": false, "clientRequestId": "ph-8"});
    lab.ok(&lab.full, "pen.answer_phone_pairing", decline).await;
    assert_eq!(phones.rows().len(), 1, "a declined phone is not added");
}

#[cfg(unix)]
#[tokio::test]
async fn a_machine_invite_is_in_the_answer_only_and_errors_hide_it() {
    let lab = setup_lab().await;
    let data_dir = lab.host.options().data_dir.clone();
    let invite =
        |key: &str| json!({"mode": "invite", "machineLabel": "cc-16", "clientRequestId": key});
    let token = "goat2pen1_ONCE_VM_INVITE_987654321";
    let reply = json!({
        "token": token, "relay": "relay.trygoat.ai", "expiresAt": 1_800_000_600_000_i64,
        "command": format!("goat2 join {token}"),
    });
    let pen = spawn_fake_pen_socket(&data_dir, format!("{reply}\n")).await;
    let created = lab.ok(&lab.full, "pen.pair_machine", invite("vm-5")).await;
    pen.await.unwrap();
    assert_eq!(created["invite"]["token"], token);
    assert_eq!(created["machineLabel"], "cc-16");
    assert!(!lab.log_text(&lab.full).contains(token));

    let reply = "{\"error\":\"relay rejected goat2pen1_LEAKED_SECRET_ABC123 and goat2://pair?s=LEAKED_QR_XYZ\"}\n";
    let pen = spawn_fake_pen_socket(&data_dir, reply.to_owned()).await;
    let refused = lab
        .call(&lab.full, "pen.pair_machine", invite("vm-6"))
        .await;
    pen.await.unwrap();
    let error = refused.error().expect("the relay refused");
    assert!(!error.message.contains("LEAKED"), "{}", error.message);
}
