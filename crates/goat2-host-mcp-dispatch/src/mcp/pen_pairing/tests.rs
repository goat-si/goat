//! Red-first security and functional regression tests for the R4 single-use user-presence
//! guided Pen pairing & VM attach/detach flow (`pen.*`).

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use goat2_contracts::human_approval::{
    ActionApproval, ActionOffer, ApprovalRiskClass, HumanApprovalDecision, UvMethod,
    approval_key_id,
};
use goat2_contracts::{MachineRef, RuntimeMode};
use goat2_host_kit::push::sign::{PushSigner, SeedSigner};
use goat2_host_mcp::human_approval_lease::{LeaseGrantRequest, LeaseRequest};
use goat2_host_mesh::pen_links::{
    Bindings, PeerTransport, PenLinks, Refusal as BindingRefusal, TransportFuture,
};
use goat2_host_mesh::phones::{NodeInfo, Phones};
use goat2_host_mesh::remote_links::RemoteLinks;
use goat2_host_ports::human_approval::{
    ApprovalClock, ApproverKey, ApproverKeys, HumanApprovalError,
};
use goat2_mesh::link::LinkError;
use goat2_mesh::pen::{PenChannel, ServiceKey, ServiceTarget, SnapshotMember, register_on};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

#[cfg(unix)]
use crate::api::ErrorCode;
use crate::api::{Caller, SurfaceResult};
use crate::core::Host;
use crate::mcp::extra_dispatch::handle_host;
use crate::mcp::extra_dispatch::test_support::{make_host, start_thread_with_mode};

use super::{
    LocalUiInviteDelivery, build_requester, enroll_desktop_in_app_approver, gate_for_host,
    install_test_gate, revoke_approver, set_r4_guided_pairing_enabled, subscribe_local_ui_invites,
};

const LOCAL_PEN_NODE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
const VM_PEN_NODE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
const VM_NEW_PEN_NODE: &str = "cccccccccccccccccccccccccc";
const VM_DEVICE_ID: &str = "device-cc-15";
const VM_NAME: &str = "cc-15";
const PHONE_NOISE_PUB: &str = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";

struct FixedClock {
    wall: AtomicI64,
    mono: AtomicI64,
}

impl FixedClock {
    fn new(wall_ms: i64) -> Self {
        Self {
            wall: AtomicI64::new(wall_ms),
            mono: AtomicI64::new(10_000),
        }
    }
}

impl ApprovalClock for FixedClock {
    fn now_ms(&self) -> i64 {
        self.wall.load(Ordering::SeqCst)
    }
    fn monotonic_ms(&self) -> i64 {
        self.mono.load(Ordering::SeqCst)
    }
}

#[derive(Default)]
struct TestApprovers {
    keys: Mutex<HashMap<String, ApproverKey>>,
}

impl TestApprovers {
    fn enroll(&self, signer: &SeedSigner, uv_method: Option<UvMethod>, device_id: &str) -> String {
        let public_key = signer.public_key();
        let key_id = approval_key_id(&public_key);
        self.keys.lock().unwrap().insert(
            key_id.clone(),
            ApproverKey {
                public_key,
                uv_method,
                device_id: device_id.to_owned(),
                enrollment: 1,
            },
        );
        key_id
    }
}

impl ApproverKeys for TestApprovers {
    fn approver_key(&self, key_id: &str) -> Option<ApproverKey> {
        self.keys.lock().unwrap().get(key_id).cloned()
    }
}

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
    caller_full: Caller,
    caller_auto: Caller,
    pen_links: Arc<PenLinks>,
    bindings: Arc<Bindings>,
    host_signer: Arc<SeedSigner>,
    human_signer: SeedSigner,
    device_key_signer: SeedSigner,
    unproven_signer: SeedSigner,
    approvers: Arc<TestApprovers>,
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

    let host_signer = Arc::new(SeedSigner::new(&[1u8; 32]));
    let human_signer = SeedSigner::new(&[2u8; 32]);
    let device_key_signer = SeedSigner::new(&[3u8; 32]);
    let unproven_signer = SeedSigner::new(&[4u8; 32]);
    let approvers = Arc::new(TestApprovers::default());
    approvers.enroll(
        &human_signer,
        Some(UvMethod::InAppConfirmation),
        "owner-desktop-ui",
    );
    approvers.enroll(
        &device_key_signer,
        Some(UvMethod::DeviceKey),
        "unattended-device",
    );
    approvers.enroll(&unproven_signer, None, "unproven-phone");

    let clock = Arc::new(FixedClock::new(1_800_000_000_000));
    set_r4_guided_pairing_enabled(&host, true);
    install_test_gate(&host, host_signer.clone(), approvers.clone(), clock);

    let cwd = dir.path().display().to_string();
    let (_, caller_full) =
        start_thread_with_mode(&host, &codex, "r4-full", &cwd, RuntimeMode::FullAccess).await;
    let (_, caller_auto) =
        start_thread_with_mode(&host, &codex, "r4-auto", &cwd, RuntimeMode::Auto).await;

    TestLab {
        host,
        _codex: codex,
        _dir: dir,
        caller_full,
        caller_auto,
        pen_links,
        bindings,
        host_signer,
        human_signer,
        device_key_signer,
        unproven_signer,
        approvers,
    }
}

fn sign_offer(
    signer: &SeedSigner,
    offer: &ActionOffer,
    decision: HumanApprovalDecision,
    uv_method: UvMethod,
) -> ActionApproval {
    let mut approval = ActionApproval {
        offer_hash: offer.offer_hash(),
        decision,
        approver_key_id: approval_key_id(&signer.public_key()),
        uv_method,
        signature: Vec::new(),
    };
    approval.signature = signer.sign(&approval.signing_bytes()).to_vec();
    approval
}

fn extract_r4_offer(res: &SurfaceResult) -> (ActionOffer, Value) {
    let SurfaceResult::NeedsHuman { handoff, next, .. } = res else {
        panic!("expected SurfaceResult::NeedsHuman, got {res:?}");
    };
    assert_eq!(handoff.kind, "human_approval_r4");
    assert_eq!(handoff.state, "pending");
    let next_args = next
        .as_ref()
        .and_then(|n| n.args.as_ref())
        .expect("needs_human next.args");
    assert_eq!(next_args["riskClass"], "R4");
    assert_eq!(next_args["leasable"], false);
    assert_eq!(next_args["requiresUserPresence"], true);
    assert_eq!(next_args["confirmationMode"], "in_app_confirmation");
    let offer: ActionOffer =
        serde_json::from_value(next_args["offer"].clone()).expect("valid ActionOffer");
    assert_eq!(offer.risk_class, ApprovalRiskClass::R4);
    (offer, next_args.clone())
}

fn read_audit_lines(data_dir: &Path) -> String {
    std::fs::read_to_string(data_dir.join("audit").join("remote-calls.jsonl")).unwrap_or_default()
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
async fn r4_unattended_and_full_access_never_auto_approve_vm_detach_or_attach() {
    let lab = setup_lab().await;

    for (label, caller) in [("full", &lab.caller_full), ("auto", &lab.caller_auto)] {
        let res = handle_host(
            &lab.host,
            caller,
            "pen.unpair_machine",
            json!({
                "target": VM_NAME,
                "mode": "disable",
                "reason": "Pause worker VM goat2pen1_SHOULD_SCRUB_IN_REASON",
                "clientRequestId": format!("unpair-{label}")
            }),
        )
        .await
        .expect("dispatched");
        let (offer, next_args) = extract_r4_offer(&res);
        assert_eq!(offer.action, "pen.unpair_machine");
        assert_eq!(next_args["target"]["targetLabel"], VM_NAME);
        assert_eq!(next_args["target"]["deviceId"], VM_DEVICE_ID);
        assert_eq!(next_args["target"]["penNodeId"], VM_PEN_NODE);
        assert_eq!(next_args["target"]["reversible"], true);
        assert!(
            offer
                .unverified_agent_reason
                .as_deref()
                .is_some_and(|r| !r.contains("SHOULD_SCRUB_IN_REASON")),
            "reason must be scrubbed before entering signed offer: {:?}",
            offer.unverified_agent_reason
        );
        assert!(
            offer
                .display_fields
                .iter()
                .any(|f| f.label == "Identity fingerprint" && !f.value.is_empty()),
            "offer must display identity fingerprint: {:?}",
            offer.display_fields
        );
        assert!(
            offer
                .display_fields
                .iter()
                .any(|f| f.label == "Noise key fingerprint" && !f.value.is_empty()),
            "offer must display Pen noise key fingerprint when member is known"
        );
        assert_eq!(lab.pen_links.machine_enabled(VM_DEVICE_ID), Some(true));
    }
    lab.pen_links.stop();
}

#[tokio::test]
async fn r4_device_key_unproven_key_self_approval_and_tampering_are_strictly_refused() {
    let lab = setup_lab().await;

    let res = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.unpair_machine",
        json!({
            "target": VM_NAME,
            "mode": "disable",
            "clientRequestId": "detach-1"
        }),
    )
    .await
    .unwrap();
    let (offer, _) = extract_r4_offer(&res);

    // 1. DeviceKey (unattended auto-signing) MUST be refused.
    let device_approval = sign_offer(
        &lab.device_key_signer,
        &offer,
        HumanApprovalDecision::Approve,
        UvMethod::DeviceKey,
    );
    let err = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.unpair_machine",
        json!({
            "target": VM_NAME,
            "mode": "disable",
            "humanApproval": { "offer": offer, "approval": device_approval },
            "clientRequestId": "detach-device-key"
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        err.error().map(|e| e.reason.as_str()),
        Some("approval_user_presence_required"),
    );
    assert_eq!(lab.pen_links.machine_enabled(VM_DEVICE_ID), Some(true));

    // 2. Unproven key (uv_method = None) claiming InAppConfirmation MUST be refused.
    let unproven_approval = sign_offer(
        &lab.unproven_signer,
        &offer,
        HumanApprovalDecision::Approve,
        UvMethod::InAppConfirmation,
    );
    let err = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.unpair_machine",
        json!({
            "target": VM_NAME,
            "mode": "disable",
            "humanApproval": { "offer": offer, "approval": unproven_approval },
            "clientRequestId": "detach-unproven"
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        err.error().map(|e| e.reason.as_str()),
        Some("approval_uv_method_mismatch"),
    );

    // 3. Self-approval (host signing its own approval even if enrolled) MUST be refused.
    lab.approvers.enroll(
        &lab.host_signer,
        Some(UvMethod::InAppConfirmation),
        "self-host",
    );
    let self_approval = sign_offer(
        &lab.host_signer,
        &offer,
        HumanApprovalDecision::Approve,
        UvMethod::InAppConfirmation,
    );
    let err = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.unpair_machine",
        json!({
            "target": VM_NAME,
            "mode": "disable",
            "humanApproval": { "offer": offer, "approval": self_approval },
            "clientRequestId": "detach-self"
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        err.error().map(|e| e.reason.as_str()),
        Some("approval_self_approval"),
    );

    // 4. Tampering mode from 'disable' to 'forget' MUST be refused.
    let human_approval = sign_offer(
        &lab.human_signer,
        &offer,
        HumanApprovalDecision::Approve,
        UvMethod::InAppConfirmation,
    );
    let err = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.unpair_machine",
        json!({
            "target": VM_NAME,
            "mode": "forget",
            "humanApproval": { "offer": offer, "approval": human_approval },
            "clientRequestId": "detach-tampered"
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        err.error().map(|e| e.reason.as_str()),
        Some("approval_request_mismatch"),
    );
    assert!(lab.pen_links.is_bound_device(VM_DEVICE_ID));
    assert_eq!(lab.pen_links.machine_enabled(VM_DEVICE_ID), Some(true));

    lab.pen_links.stop();
}

#[tokio::test]
async fn r4_offline_machine_uses_real_bound_node_and_refuses_rebind_between_offer_and_approval() {
    let lab = setup_lab().await;

    // Make VM offline (empty Pen member snapshot; binding still persisted in Bindings).
    lab.pen_links.sync(&[]);
    let ask = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.unpair_machine",
        json!({
            "target": VM_DEVICE_ID,
            "mode": "disable",
            "clientRequestId": "offline-1"
        }),
    )
    .await
    .unwrap();
    let (offer, next_args) = extract_r4_offer(&ask);
    // Must show real persisted Pen node ID, NEVER a placeholder like "offline-bound".
    assert_eq!(next_args["target"]["penNodeId"], VM_PEN_NODE);
    assert!(
        offer
            .display_fields
            .iter()
            .any(|f| f.label == "Pen node" && f.value == VM_PEN_NODE),
        "offline offer must show real Pen node ID: {:?}",
        offer.display_fields
    );

    // Rebind the offline device to a different Pen node between offer and approval!
    lab.bindings
        .rebind(VM_DEVICE_ID, VM_NEW_PEN_NODE, "2026-12-29T00:00:00Z");

    let approval = sign_offer(
        &lab.human_signer,
        &offer,
        HumanApprovalDecision::Approve,
        UvMethod::InAppConfirmation,
    );
    let err = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.unpair_machine",
        json!({
            "target": VM_DEVICE_ID,
            "mode": "disable",
            "humanApproval": { "offer": offer, "approval": approval },
            "clientRequestId": "offline-1"
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        err.error().map(|e| e.reason.as_str()),
        Some("approval_state_changed"),
        "offline rebind must invalidate prior R4 offer: {err:?}"
    );
    assert_eq!(lab.pen_links.machine_enabled(VM_DEVICE_ID), Some(true));

    lab.pen_links.stop();
}

#[tokio::test]
async fn r4_scoped_task_lease_is_strictly_refused_for_all_pen_pairing_actions() {
    let lab = setup_lab().await;
    let _phones = install_fake_phones(&lab.host).await;
    let gate = gate_for_host(&lab.host).unwrap();
    let requester = build_requester(&lab.host, &lab.caller_full).await;

    for (action, args) in [
        (
            "pen.pair_machine",
            json!({"mode": "enable", "target": VM_NAME}),
        ),
        (
            "pen.unpair_machine",
            json!({"mode": "disable", "target": VM_NAME}),
        ),
        (
            "pen.create_phone_invite",
            json!({"scope": "local_phone_invite", "ttlSeconds": 120}),
        ),
    ] {
        let err = gate
            .issue_lease_offer(
                LeaseRequest {
                    requester: requester.clone(),
                    plan_hash: [7u8; 32],
                    grants: vec![LeaseGrantRequest {
                        action: action.into(),
                        args,
                        uses: 1,
                    }],
                    ttl_ms: 60_000,
                },
                None,
            )
            .unwrap_err();
        assert_eq!(err, HumanApprovalError::LeaseNotAllowed);
    }

    let res = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.unpair_machine",
        json!({
            "target": VM_NAME,
            "mode": "disable",
            "leaseId": "lease_forged_1",
            "clientRequestId": "lease-attempt-1"
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        res.error().map(|e| e.reason.as_str()),
        Some("approval_lease_not_allowed"),
    );
    assert_eq!(lab.pen_links.machine_enabled(VM_DEVICE_ID), Some(true));

    lab.pen_links.stop();
}

#[tokio::test]
async fn r4_replay_of_used_approval_is_strictly_refused_and_revisions_are_monotonic() {
    let lab = setup_lab().await;

    let ask1 = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.unpair_machine",
        json!({
            "target": VM_NAME,
            "mode": "disable",
            "clientRequestId": "replay-ask"
        }),
    )
    .await
    .unwrap();
    let (offer1, _) = extract_r4_offer(&ask1);
    let approval1 = sign_offer(
        &lab.human_signer,
        &offer1,
        HumanApprovalDecision::Approve,
        UvMethod::InAppConfirmation,
    );

    let first = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.unpair_machine",
        json!({
            "target": VM_NAME,
            "mode": "disable",
            "humanApproval": { "offer": offer1, "approval": approval1 },
            "clientRequestId": "replay-use-1"
        }),
    )
    .await
    .unwrap();
    assert!(first.is_ok(), "first R4 execution must succeed: {first:?}");
    assert_eq!(lab.pen_links.machine_enabled(VM_DEVICE_ID), Some(false));

    // Immediate replay on same state fails closed (either StateChanged or OfferReplayed).
    let replay_same_offer = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.unpair_machine",
        json!({
            "target": VM_NAME,
            "mode": "disable",
            "humanApproval": { "offer": offer1, "approval": approval1 },
            "clientRequestId": "replay-use-2"
        }),
    )
    .await
    .unwrap();
    assert!(
        matches!(
            replay_same_offer.error().map(|e| e.reason.as_str()),
            Some("approval_offer_replayed" | "approval_state_changed")
        ),
        "replay must be refused: {replay_same_offer:?}"
    );

    // Re-enable out-of-band: monotonic bindings_gen ensures a fresh offer has a NEW state_revision
    // (never repeating offer1's state_revision across disable -> enable!).
    lab.pen_links
        .set_machine_enabled(VM_DEVICE_ID, true)
        .unwrap();
    let ask2 = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.unpair_machine",
        json!({
            "target": VM_NAME,
            "mode": "disable",
            "clientRequestId": "replay-ask-2"
        }),
    )
    .await
    .unwrap();
    let (offer2, _) = extract_r4_offer(&ask2);
    assert_ne!(
        offer1.state_revision, offer2.state_revision,
        "state_revision must be strictly monotonic across disable -> enable"
    );

    // Also test direct OfferReplayed on an unchanged state (no-op re-disable when already disabled).
    lab.pen_links
        .set_machine_enabled(VM_DEVICE_ID, false)
        .unwrap();
    let ask_noop = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.unpair_machine",
        json!({
            "target": VM_NAME,
            "mode": "disable",
            "clientRequestId": "noop-1"
        }),
    )
    .await
    .unwrap();
    let (offer_noop, _) = extract_r4_offer(&ask_noop);
    let approve_noop = sign_offer(
        &lab.human_signer,
        &offer_noop,
        HumanApprovalDecision::Approve,
        UvMethod::InAppConfirmation,
    );
    let ok_once = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.unpair_machine",
        json!({
            "target": VM_NAME,
            "mode": "disable",
            "humanApproval": { "offer": offer_noop, "approval": approve_noop },
            "clientRequestId": "noop-1"
        }),
    )
    .await
    .unwrap();
    assert!(ok_once.is_ok());
    let replayed = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.unpair_machine",
        json!({
            "target": VM_NAME,
            "mode": "disable",
            "humanApproval": { "offer": offer_noop, "approval": approve_noop },
            "clientRequestId": "noop-2"
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        replayed.error().map(|e| e.reason.as_str()),
        Some("approval_offer_replayed"),
        "exact replay on unchanged state must fail with approval_offer_replayed: {replayed:?}"
    );

    lab.pen_links.stop();
}

#[tokio::test]
async fn r4_valid_in_app_confirmation_succeeds_for_vm_detach_reattach_retrust_forget_and_invite_with_audit()
 {
    let lab = setup_lab().await;

    // 1. Reversible VM detach (`disable`).
    let ask_detach = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.unpair_machine",
        json!({ "target": VM_NAME, "mode": "disable", "clientRequestId": "vm-1" }),
    )
    .await
    .unwrap();
    let (offer_detach, detach_next) = extract_r4_offer(&ask_detach);
    let approve_detach = sign_offer(
        &lab.human_signer,
        &offer_detach,
        HumanApprovalDecision::Approve,
        UvMethod::InAppConfirmation,
    );
    let res_detach = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.unpair_machine",
        json!({
            "target": VM_NAME,
            "mode": "disable",
            "humanApproval": { "offer": offer_detach, "approval": approve_detach },
            "clientRequestId": "vm-1"
        }),
    )
    .await
    .unwrap();
    assert!(res_detach.is_ok(), "detach failed: {res_detach:?}");
    assert_eq!(lab.pen_links.machine_enabled(VM_DEVICE_ID), Some(false));

    // 2. Reattach VM (`enable`) — fingerprint matches detach fingerprint consistently!
    let ask_enable = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.pair_machine",
        json!({ "mode": "enable", "target": VM_NAME, "clientRequestId": "vm-2" }),
    )
    .await
    .unwrap();
    let (offer_enable, enable_next) = extract_r4_offer(&ask_enable);
    assert_eq!(
        detach_next["target"]["fingerprint"], enable_next["target"]["fingerprint"],
        "fingerprint for the same machine must be consistent across detach and reattach"
    );
    let approve_enable = sign_offer(
        &lab.human_signer,
        &offer_enable,
        HumanApprovalDecision::Approve,
        UvMethod::InAppConfirmation,
    );
    let res_enable = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.pair_machine",
        json!({
            "mode": "enable",
            "target": VM_NAME,
            "humanApproval": { "offer": offer_enable, "approval": approve_enable },
            "clientRequestId": "vm-2"
        }),
    )
    .await
    .unwrap();
    assert!(res_enable.is_ok(), "reattach failed: {res_enable:?}");
    assert_eq!(lab.pen_links.machine_enabled(VM_DEVICE_ID), Some(true));

    // 3. Re-trust changed Pen identity (`retrust`) shows BOTH Previous Pen node and New Pen node.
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
    let ask_retrust = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.pair_machine",
        json!({
            "mode": "retrust",
            "penNodeId": VM_NEW_PEN_NODE,
            "deviceId": VM_DEVICE_ID,
            "clientRequestId": "vm-3"
        }),
    )
    .await
    .unwrap();
    let (offer_retrust, retrust_next) = extract_r4_offer(&ask_retrust);
    assert_eq!(retrust_next["target"]["formerPenNodeId"], VM_PEN_NODE);
    assert!(
        offer_retrust
            .display_fields
            .iter()
            .any(|f| f.label == "Previous Pen node" && f.value.contains(VM_PEN_NODE)),
        "retrust offer must display the previous Pen node being replaced: {:?}",
        offer_retrust.display_fields
    );
    let approve_retrust = sign_offer(
        &lab.human_signer,
        &offer_retrust,
        HumanApprovalDecision::Approve,
        UvMethod::InAppConfirmation,
    );
    let res_retrust = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.pair_machine",
        json!({
            "mode": "retrust",
            "penNodeId": VM_NEW_PEN_NODE,
            "deviceId": VM_DEVICE_ID,
            "humanApproval": { "offer": offer_retrust, "approval": approve_retrust },
            "clientRequestId": "vm-3"
        }),
    )
    .await
    .unwrap();
    assert!(res_retrust.is_ok(), "retrust failed: {res_retrust:?}");
    assert_eq!(
        lab.pen_links
            .bound_device_for_node(VM_NEW_PEN_NODE)
            .as_deref(),
        Some(VM_DEVICE_ID)
    );

    // 4. Hard-detach (`forget`).
    let ask_forget = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.unpair_machine",
        json!({ "target": VM_DEVICE_ID, "mode": "forget", "clientRequestId": "vm-4" }),
    )
    .await
    .unwrap();
    let (offer_forget, _) = extract_r4_offer(&ask_forget);
    let approve_forget = sign_offer(
        &lab.human_signer,
        &offer_forget,
        HumanApprovalDecision::Approve,
        UvMethod::InAppConfirmation,
    );
    let res_forget = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.unpair_machine",
        json!({
            "target": VM_DEVICE_ID,
            "mode": "forget",
            "humanApproval": { "offer": offer_forget, "approval": approve_forget },
            "clientRequestId": "vm-4"
        }),
    )
    .await
    .unwrap();
    assert!(res_forget.is_ok(), "forget failed: {res_forget:?}");
    assert!(!lab.pen_links.is_bound_device(VM_DEVICE_ID));

    // 5. Onboarding invite (`invite`): fails closed without local UI listener, succeeds and delivers
    //    real token ONLY to local UI subscriber (never into MCP response or audit log!).
    #[cfg(unix)]
    {
        let no_ui = handle_host(
            &lab.host,
            &lab.caller_full,
            "pen.pair_machine",
            json!({ "mode": "invite", "machineLabel": "cc-16", "clientRequestId": "vm-5-noui" }),
        )
        .await
        .unwrap();
        assert_eq!(
            no_ui.error().map(|e| e.reason.as_str()),
            Some("local_ui_required"),
            "invite without local UI listener must fail closed"
        );

        let mut ui_rx = subscribe_local_ui_invites(&lab.host);
        const SECRET_TOKEN: &str = "goat2pen1_TOPSECRET_VM_INVITE_987654321";
        let ask_invite = handle_host(
            &lab.host,
            &lab.caller_full,
            "pen.pair_machine",
            json!({ "mode": "invite", "machineLabel": "cc-16", "clientRequestId": "vm-5" }),
        )
        .await
        .unwrap();
        let ask_wire = serde_json::to_string(&ask_invite).unwrap();
        assert!(!ask_wire.contains(SECRET_TOKEN));
        let (offer_invite, _) = extract_r4_offer(&ask_invite);
        let approve_invite = sign_offer(
            &lab.human_signer,
            &offer_invite,
            HumanApprovalDecision::Approve,
            UvMethod::InAppConfirmation,
        );
        let pen_task = spawn_fake_pen_socket(
            &lab.host.options().data_dir,
            format!(
                "{{\"token\":\"{SECRET_TOKEN}\",\"relay\":\"relay.trygoat.ai\",\"expiresAt\":1800000600000,\"command\":\"goat2 join {SECRET_TOKEN}\"}}\n"
            ),
        )
        .await;
        let res_invite = handle_host(
            &lab.host,
            &lab.caller_full,
            "pen.pair_machine",
            json!({
                "mode": "invite",
                "machineLabel": "cc-16",
                "humanApproval": { "offer": offer_invite, "approval": approve_invite },
                "clientRequestId": "vm-5"
            }),
        )
        .await
        .unwrap();
        pen_task.await.unwrap();
        let invite_wire = serde_json::to_string(&res_invite).unwrap();
        assert!(res_invite.is_ok(), "invite failed: {invite_wire}");
        assert!(
            !invite_wire.contains(SECRET_TOKEN),
            "raw Pen invite token leaked into MCP response: {invite_wire}"
        );
        assert!(invite_wire.contains("\"deliveredToLocalUi\":true"));
        assert!(invite_wire.contains("\"secretRedacted\":true"));

        // Local UI subscriber received the real invite token!
        let delivered = ui_rx.try_recv().expect("local UI received machine invite");
        let debug_text = format!("{delivered:?}");
        assert!(
            !debug_text.contains(SECRET_TOKEN),
            "Debug must redact token"
        );
        match delivered {
            LocalUiInviteDelivery::Machine {
                machine_label,
                invite,
            } => {
                assert_eq!(machine_label, "cc-16");
                assert_eq!(invite.token, SECRET_TOKEN);
            }
            other => panic!("expected machine invite delivery, got {other:?}"),
        }
    }

    // 6. Verify structured audit log entries recorded for offer/approve/start/finish.
    let audit = read_audit_lines(&lab.host.options().data_dir);
    for expected in [
        "human_approval.offer/pen.unpair_machine/",
        "human_approval.approve/pen.unpair_machine/",
        "human_approval.start/pen.unpair_machine/",
        "human_approval.finish/pen.unpair_machine/",
        "human_approval.offer/pen.pair_machine/",
        "human_approval.approve/pen.pair_machine/",
        "human_approval.start/pen.pair_machine/",
        "human_approval.finish/pen.pair_machine/",
        "in_app_confirmation",
    ] {
        assert!(
            audit.contains(expected),
            "missing audit record '{expected}' in:\n{audit}"
        );
    }
    assert!(!audit.contains("TOPSECRET_VM_INVITE"));

    lab.pen_links.stop();
}

#[tokio::test]
async fn r4_phone_invite_list_sas_answer_and_cancel_deliver_qr_to_local_ui_only() {
    let lab = setup_lab().await;
    let phones = install_fake_phones(&lab.host).await;

    // 0. Without a local UI listener, phone invite fails closed BEFORE creating or clobbering any invite.
    let no_ui = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.create_phone_invite",
        json!({ "clientRequestId": "ph-noui" }),
    )
    .await
    .unwrap();
    assert_eq!(
        no_ui.error().map(|e| e.reason.as_str()),
        Some("local_ui_required")
    );

    let mut ui_rx = subscribe_local_ui_invites(&lab.host);

    // 1. Unapproved create_phone_invite returns NeedsHuman R4 offer and does NOT arm invite yet.
    let ask_invite = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.create_phone_invite",
        json!({ "reason": "Pair owner's phone", "clientRequestId": "ph-1" }),
    )
    .await
    .unwrap();
    let ask_wire = serde_json::to_string(&ask_invite).unwrap();
    assert!(!ask_wire.contains("goat2://pair"));
    assert!(!ask_wire.contains("goat2-dev://pair"));
    let (offer_invite, _) = extract_r4_offer(&ask_invite);

    // 2. Confirm with 1-click InAppConfirmation -> arms 2-min invite, delivers QR ONLY to local UI.
    let approve_invite = sign_offer(
        &lab.human_signer,
        &offer_invite,
        HumanApprovalDecision::Approve,
        UvMethod::InAppConfirmation,
    );
    let created = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.create_phone_invite",
        json!({
            "reason": "Pair owner's phone",
            "humanApproval": { "offer": offer_invite, "approval": approve_invite },
            "clientRequestId": "ph-1"
        }),
    )
    .await
    .unwrap();
    let created_wire = serde_json::to_string(&created).unwrap();
    assert!(created.is_ok(), "phone invite failed: {created_wire}");
    assert!(
        !created_wire.contains("goat2://pair") && !created_wire.contains("goat2-dev://pair"),
        "raw QR secret leaked into MCP response: {created_wire}"
    );
    let SurfaceResult::Ok {
        value: created_val, ..
    } = created
    else {
        unreachable!();
    };
    let invite_id = created_val["inviteId"].as_str().unwrap().to_owned();
    assert_eq!(created_val["ttlSeconds"], 120);
    assert_eq!(created_val["deliveredToLocalUi"], true);
    assert_eq!(created_val["qrSecretRedacted"], true);

    // Local UI subscriber received the real PhoneInvite QR!
    let delivered = ui_rx.try_recv().expect("local UI received phone invite");
    match delivered {
        LocalUiInviteDelivery::Phone(phone_invite) => {
            assert_eq!(phone_invite.invite_id, invite_id);
            assert!(phone_invite.qr.starts_with("goat2://pair"));
        }
        other => panic!("expected phone invite delivery, got {other:?}"),
    }

    // 3. Simulate phone presenting 6-digit SAS code against that live invite.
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

    // 4. Read-only pen.phone_pairings shows 6-digit SAS code and never leaks private/noise keys.
    let listed = handle_host(&lab.host, &lab.caller_auto, "pen.phone_pairings", json!({}))
        .await
        .unwrap();
    let listed_wire = serde_json::to_string(&listed).unwrap();
    assert!(listed.is_ok(), "pen.phone_pairings failed: {listed_wire}");
    assert!(listed_wire.contains("482913"));
    assert!(
        !listed_wire.contains(PHONE_NOISE_PUB),
        "raw noise_pub leaked: {listed_wire}"
    );

    // 5. Answer phone pairing (accept: true): R4 popup displays exact 6-digit SAS code!
    let ask_answer = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.answer_phone_pairing",
        json!({
            "pairingId": pairing_id,
            "accept": true,
            "clientRequestId": "ph-2"
        }),
    )
    .await
    .unwrap();
    let (offer_answer, answer_next) = extract_r4_offer(&ask_answer);
    assert_eq!(answer_next["target"]["sasCode"], "482913");
    assert!(
        offer_answer
            .display_fields
            .iter()
            .any(|f| f.label == "6-digit SAS code" && f.value == "482913"),
    );
    assert!(phones.rows().is_empty());

    let approve_answer = sign_offer(
        &lab.human_signer,
        &offer_answer,
        HumanApprovalDecision::Approve,
        UvMethod::InAppConfirmation,
    );
    let answered = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.answer_phone_pairing",
        json!({
            "pairingId": pairing_id,
            "accept": true,
            "humanApproval": { "offer": offer_answer, "approval": approve_answer },
            "clientRequestId": "ph-2"
        }),
    )
    .await
    .unwrap();
    assert!(answered.is_ok(), "answer failed: {answered:?}");
    assert_eq!(phones.rows().len(), 1);
    assert_eq!(phones.rows()[0].name, "Owner iPhone");

    // 6. Attempting to cancel an already-used invite fails closed with invite_not_live!
    let cancel_used = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.cancel_phone_invite",
        json!({ "inviteId": invite_id, "clientRequestId": "ph-3-used" }),
    )
    .await
    .unwrap();
    assert_eq!(
        cancel_used.error().map(|e| e.reason.as_str()),
        Some("invite_not_live"),
        "cancelling an already-used invite must fail closed: {cancel_used:?}"
    );

    // 7. Create a second live invite and cancel it cleanly via R4 confirmation.
    let ask_invite2 = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.create_phone_invite",
        json!({ "clientRequestId": "ph-4" }),
    )
    .await
    .unwrap();
    let (offer_invite2, _) = extract_r4_offer(&ask_invite2);
    let approve_invite2 = sign_offer(
        &lab.human_signer,
        &offer_invite2,
        HumanApprovalDecision::Approve,
        UvMethod::InAppConfirmation,
    );
    let created2 = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.create_phone_invite",
        json!({
            "humanApproval": { "offer": offer_invite2, "approval": approve_invite2 },
            "clientRequestId": "ph-4"
        }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok {
        value: created2_val,
        ..
    } = created2
    else {
        panic!("expected ok: {created2:?}");
    };
    let invite_id2 = created2_val["inviteId"].as_str().unwrap().to_owned();

    let ask_cancel = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.cancel_phone_invite",
        json!({ "inviteId": invite_id2, "clientRequestId": "ph-5" }),
    )
    .await
    .unwrap();
    let (offer_cancel, _) = extract_r4_offer(&ask_cancel);
    let approve_cancel = sign_offer(
        &lab.human_signer,
        &offer_cancel,
        HumanApprovalDecision::Approve,
        UvMethod::InAppConfirmation,
    );
    let cancelled = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.cancel_phone_invite",
        json!({
            "inviteId": invite_id2,
            "humanApproval": { "offer": offer_cancel, "approval": approve_cancel },
            "clientRequestId": "ph-5"
        }),
    )
    .await
    .unwrap();
    assert!(cancelled.is_ok(), "cancel failed: {cancelled:?}");

    let audit = read_audit_lines(&lab.host.options().data_dir);
    assert!(audit.contains("human_approval.approve/pen.create_phone_invite/"));
    assert!(audit.contains("human_approval.approve/pen.answer_phone_pairing/"));
    assert!(!audit.contains("goat2://pair"));
    assert!(!audit.contains(PHONE_NOISE_PUB));

    lab.pen_links.stop();
}

#[tokio::test]
async fn r4_production_gate_fails_closed_without_pen_identity_and_uses_enrolled_approvers() {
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
        bindings,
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
    let (_, caller) =
        start_thread_with_mode(&host, &codex, "prod-r4", &cwd, RuntimeMode::FullAccess).await;

    // 0. By default (feature switch off), mutating pen.* tools fail closed with r4_guided_pairing_disabled.
    let disabled = handle_host(
        &host,
        &caller,
        "pen.unpair_machine",
        json!({ "target": VM_NAME, "mode": "disable", "clientRequestId": "prod-off" }),
    )
    .await
    .unwrap();
    assert_eq!(
        disabled.error().map(|e| e.reason.as_str()),
        Some("r4_guided_pairing_disabled"),
        "default-off switch must refuse mutations until PR-9 enables popup: {disabled:?}"
    );
    set_r4_guided_pairing_enabled(&host, true);

    // 1. Without Pen identity.json on disk, gate MUST fail closed with pen_unavailable.
    let no_id = handle_host(
        &host,
        &caller,
        "pen.unpair_machine",
        json!({ "target": VM_NAME, "mode": "disable", "clientRequestId": "prod-1" }),
    )
    .await
    .unwrap();
    assert_eq!(
        no_id.error().map(|e| e.reason.as_str()),
        Some("pen_unavailable"),
        "missing Pen identity must fail closed: {no_id:?}"
    );

    // 2. Provision real Pen identity.json and enroll a desktop InAppConfirmation approver key.
    let pen_dir = goat2_host_peer::pen::pen_node(&host.options().data_dir).dir;
    std::fs::create_dir_all(&pen_dir).unwrap();
    std::fs::write(
        pen_dir.join("identity.json"),
        serde_json::to_vec(&json!({
            "signSeed": URL_SAFE_NO_PAD.encode([11u8; 32])
        }))
        .unwrap(),
    )
    .unwrap();

    let desktop_signer = SeedSigner::new(&[12u8; 32]);
    let key_id =
        enroll_desktop_in_app_approver(&host, desktop_signer.public_key(), "desktop-ui-1".into())
            .expect("enrolled");

    // Issue R4 offer via production gate_for_host and approve with enrolled key.
    let ask = handle_host(
        &host,
        &caller,
        "pen.unpair_machine",
        json!({ "target": VM_NAME, "mode": "disable", "clientRequestId": "prod-2" }),
    )
    .await
    .unwrap();
    let (offer, _) = extract_r4_offer(&ask);
    let approval = sign_offer(
        &desktop_signer,
        &offer,
        HumanApprovalDecision::Approve,
        UvMethod::InAppConfirmation,
    );
    let ok = handle_host(
        &host,
        &caller,
        "pen.unpair_machine",
        json!({
            "target": VM_NAME,
            "mode": "disable",
            "humanApproval": { "offer": offer, "approval": approval },
            "clientRequestId": "prod-2"
        }),
    )
    .await
    .unwrap();
    assert!(
        ok.is_ok(),
        "enrolled production approver must succeed: {ok:?}"
    );
    assert_eq!(pen_links.machine_enabled(VM_DEVICE_ID), Some(false));

    // 3. Revoke approver key -> subsequent R4 confirmation MUST fail closed with approval_approver_unknown!
    assert!(revoke_approver(&host, &key_id).unwrap());
    let ask2 = handle_host(
        &host,
        &caller,
        "pen.pair_machine",
        json!({ "mode": "enable", "target": VM_NAME, "clientRequestId": "prod-3" }),
    )
    .await
    .unwrap();
    let (offer2, _) = extract_r4_offer(&ask2);
    let approval2 = sign_offer(
        &desktop_signer,
        &offer2,
        HumanApprovalDecision::Approve,
        UvMethod::InAppConfirmation,
    );
    let revoked_err = handle_host(
        &host,
        &caller,
        "pen.pair_machine",
        json!({
            "mode": "enable",
            "target": VM_NAME,
            "humanApproval": { "offer": offer2, "approval": approval2 },
            "clientRequestId": "prod-3"
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        revoked_err.error().map(|e| e.reason.as_str()),
        Some("approval_approver_unknown"),
    );

    pen_links.stop();
}

#[cfg(unix)]
#[tokio::test]
async fn r4_tool_errors_and_logs_scrub_raw_invite_tokens_and_qr_secrets() {
    let lab = setup_lab().await;
    let _ui_rx = subscribe_local_ui_invites(&lab.host);

    let ask = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.pair_machine",
        json!({ "mode": "invite", "machineLabel": "cc-17", "clientRequestId": "err-1" }),
    )
    .await
    .unwrap();
    let (offer, _) = extract_r4_offer(&ask);
    let approval = sign_offer(
        &lab.human_signer,
        &offer,
        HumanApprovalDecision::Approve,
        UvMethod::InAppConfirmation,
    );

    let pen_task = spawn_fake_pen_socket(
        &lab.host.options().data_dir,
        "{\"error\":\"relay rejected goat2pen1_LEAKED_SECRET_ABC123 and goat2://pair?s=LEAKED_QR_XYZ\"}\n".to_owned(),
    )
    .await;
    let res = handle_host(
        &lab.host,
        &lab.caller_full,
        "pen.pair_machine",
        json!({
            "mode": "invite",
            "machineLabel": "cc-17",
            "humanApproval": { "offer": offer, "approval": approval },
            "clientRequestId": "err-1"
        }),
    )
    .await
    .unwrap();
    pen_task.await.unwrap();

    let err = res.error().expect("expected error");
    assert_eq!(err.code, ErrorCode::FailedPrecondition);
    assert!(
        !err.message.contains("LEAKED_SECRET_ABC123") && !err.message.contains("LEAKED_QR_XYZ"),
        "secret leaked into error message: {}",
        err.message
    );
    let audit = read_audit_lines(&lab.host.options().data_dir);
    assert!(!audit.contains("LEAKED_SECRET_ABC123"));
    assert!(!audit.contains("LEAKED_QR_XYZ"));

    lab.pen_links.stop();
}
