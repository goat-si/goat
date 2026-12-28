//! Two desktops with their own disks and control records, and a relay that both know. The Hub moves from "second" to
//! "first", and the coordinator's own passes have to bring its public webhooks along.
use super::super::tests::{link, move_home};
use super::*;
use crate::control_plane::{ControlPlaneConfig, ControlPlaneHandle};
use crate::core::HostOptions;
use goat2_contracts::public_webhook::{
    OldHubWebhookLeaseRevoked, PublicWebhookBindingState, WebhookBindUpdate,
};
use goat2_contracts::{BotProfile, BotRole, ClientFrame, LogEvent};
use goat2_host_core::gateway::store::GatewayStore;
use goat2_host_core::gateway::webhooks::{
    InboundWebhookRequest, WebhookEndpoint, WebhookIngressGateway, WebhookSecret,
    compute_github_signature,
};
use goat2_pen_proto::identity::PenIdentity;
use std::path::Path;
use std::sync::Arc;

use super::super::webhook_transfer::{
    ExportJournalState, NodeSigner, PeerKeys, RelayBinding, WebhookRelayControl,
};
use crate::api::WsHost as _;

const SECRET: &[u8] = b"MOVED_WEBHOOK_SECRET_CANARY_5d1c";
const HOST: &str = "hooks.example.com";

type Outcome<T> = std::result::Result<T, TransferError>;

/// This computer's identity, and the public keys of both.
struct Identity(PenIdentity);

impl NodeSigner for Identity {
    fn node_id(&self) -> Outcome<String> {
        Ok(self.0.node_id())
    }

    fn sign(&self, message: &[u8]) -> Outcome<String> {
        use base64::Engine as _;
        let sig = self.0.sign_ed25519(message).unwrap();
        Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sig))
    }
}

fn known(node_id: &str) -> Outcome<PenIdentity> {
    let found = ids().into_iter().find(|id| id.node_id() == node_id);
    found.ok_or(TransferError::PeerKeyUnavailable)
}

impl PeerKeys for Identity {
    fn x25519_public(&self, node_id: &str) -> Outcome<[u8; 32]> {
        Ok(*known(node_id)?.noise_pub())
    }

    fn ed25519_public(&self, node_id: &str) -> Outcome<[u8; 32]> {
        Ok(*known(node_id)?.sign_pub())
    }

    fn own_x25519_secret(&self) -> Outcome<[u8; 32]> {
        Ok(*self.0.noise_priv())
    }
}

/// The relay's bindings, and how often one was held for a move.
#[derive(Default)]
struct Relay(std::sync::Mutex<(BTreeMap<String, RelayBinding>, usize)>);

impl Relay {
    fn change(&self, id: &str, epoch: u64, f: impl FnOnce(&mut RelayBinding)) -> Outcome<()> {
        let mut state = self.0.lock().unwrap();
        let bound = state.0.get_mut(id).ok_or(TransferError::RelayState)?;
        if bound.hub_epoch != epoch {
            return Err(TransferError::RelayState);
        }
        f(bound);
        Ok(())
    }

    fn holds(&self) -> usize {
        self.0.lock().unwrap().1
    }
}

impl WebhookRelayControl for Relay {
    fn hold(&self, id: &str, _: &str, proof: &OldHubWebhookLeaseRevoked) -> Outcome<()> {
        self.change(id, proof.hub_epoch, |b| {
            b.state = PublicWebhookBindingState::Migrating;
        })?;
        self.0.lock().unwrap().1 += 1;
        Ok(())
    }

    fn release(&self, id: &str, epoch: u64) -> Outcome<()> {
        self.change(id, epoch, |b| b.state = PublicWebhookBindingState::Active)
    }

    fn binding(&self, id: &str) -> Outcome<RelayBinding> {
        let state = self.0.lock().unwrap();
        state
            .0
            .get(id)
            .cloned()
            .ok_or(TransferError::RelayUnavailable)
    }

    fn publish_bind_update(&self, update: &WebhookBindUpdate) -> Outcome<()> {
        self.change(&update.webhook_id, update.hub_epoch - 1, |b| {
            assert_eq!(b.state, PublicWebhookBindingState::Migrating);
            *b = RelayBinding {
                hub_epoch: update.hub_epoch,
                active_hub_node_id: Some(update.hub_node_id.clone()),
                state: PublicWebhookBindingState::Active,
                expired: false,
            };
        })
    }
}

/// A webhook routine signed the way GitHub does.
fn task(id: &str) -> crate::scheduled_tasks::TaskRecord {
    serde_json::from_value::<WebhookTaskSnapshot>(serde_json::json!({
        "task": {
            "id": id, "projectId": "only-there", "title": id, "prompt": "Handle it", "enabled": true,
            "boundThreadId": null, "freshSession": false,
            "schedule": {"type": "webhook", "signature": {
                "header": "X-Hub-Signature-256", "prefix": "sha256=", "encoding": "hex",
                "required": null, "secretSet": true, "secretRef": null, "scheme": "github",
            }},
            "notificationPolicy": "all_runs", "nextRunAtMs": null, "lastRunStatus": "never",
            "lastRun": null, "recentRuns": [], "lastRunError": null, "runCount": 0,
            "lastRunAtMs": null, "webhookToken": format!("url-token-of-{id}"),
            "webhookSecretDigest": null, "webhookSignatureSecretRef": null,
            "creatorModelSelection": null, "creatorRuntimeMode": null,
            "creatorCwd": "/only/there", "gateScript": null, "gateTimeoutMs": null,
            "timing": crate::scheduled_tasks::StoredTiming::default(),
            "createdAtMs": 1, "updatedAtMs": 1,
        },
        "admissions": [], "deliveries": [],
    }))
    .unwrap()
    .task
}

struct Desktop {
    host: Host,
    cp: Arc<ControlPlaneHandle>,
    gateway: Arc<GatewayStore>,
    ports: MovePorts,
    dir: tempfile::TempDir,
}

fn ids() -> [PenIdentity; 2] {
    [([31; 32], [32; 32]), ([41; 32], [42; 32])]
        .map(|(sign, noise)| PenIdentity::from_seeds(sign, noise).unwrap())
}

async fn eventually(what: &str, done: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(60), async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(25)).await; // discipline-allow: test-fixed-sleep pause of a bounded poll
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

fn main_of(host: &Host) -> BotProfile {
    let mut bots = host.bots_snapshot().into_iter();
    bots.find(|b| b.role == BotRole::Main).unwrap()
}

/// A person's message to the main bot, answered by the fake engine.
async fn talk(host: &Host, text: &str) {
    let thread = main_of(host).session_thread_id;
    let frame = serde_json::json!({
        "type": "send_input", "reqId": "r", "clientRequestId": format!("talk-{text}"),
        "threadId": thread, "text": text, "mode": "followup",
    });
    let frame: ClientFrame = serde_json::from_value(frame).unwrap();
    host.command(frame).await.unwrap();
    eventually("the answer", || {
        let lines = host.store().read_after(&thread, 0).unwrap();
        lines
            .iter()
            .any(|l| matches!(l.event, LogEvent::RunFinished(_)))
    })
    .await;
}

impl Desktop {
    async fn open(name: &str, relay: &Arc<Relay>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_owned();
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let mut options = HostOptions::new(path.clone(), 1, "t".into(), "/tmp".into());
        options.bot_runtime = Some(crate::BotService::FACTORY);
        let host = Host::open(
            options,
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(&path).unwrap(),
        )
        .unwrap();
        host.set_machine(goat2_contracts::MachineRef {
            node_id: name.into(),
            name: name.into(),
        });
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.bot_services().pool_switch.set(true).unwrap();
        host.start(&[]).await.unwrap();
        if name == "second" {
            // The fixture's link expects the more active desktop to bring a two-bot roster.
            let member = serde_json::json!({
                "type": "create_bot", "reqId": "r", "clientRequestId": "create", "name": "Planner",
                "purpose": "Test", "face": {"shape": "circle", "color": "#225588", "goat": false},
                "modelSelection": {"instanceId": "codex", "model": "gpt-5"},
            });
            let member: ClientFrame = serde_json::from_value(member).unwrap();
            host.command(member).await.unwrap();
        }
        // The desktop that was used last keeps the Hub.
        talk(&host, &format!("hello from {name}")).await;
        let gateway = Arc::new(GatewayStore::open(path.join("gateway.sqlite")).unwrap());
        gateway
            .relay_offers()
            .set([(HOST.to_owned(), 640 << 10)].into());
        let [first, second] = ids();
        let pen_ids = BTreeMap::from([
            ("first".to_owned(), first.node_id()),
            ("second".to_owned(), second.node_id()),
        ]);
        let own = Arc::new(Identity(if name == "first" { first } else { second }));
        let ports = MovePorts {
            gateway: gateway.clone(),
            relay: relay.clone(),
            keys: own.clone(),
            signer: own,
            control: None,
            pen_ids,
        };
        let cp = Self::plane(&host, &path, name).await;
        Desktop {
            host,
            cp,
            gateway,
            ports,
            dir,
        }
    }

    async fn plane(host: &Host, path: &Path, name: &str) -> Arc<ControlPlaneHandle> {
        let config = ControlPlaneConfig::from_env(path.to_owned(), name.into());
        let cp = ControlPlaneHandle::start(config).await.unwrap();
        assert!(host.control_plane_slot().set(cp.clone()).is_ok());
        eventually("the local Hub", || {
            cp.fleet_home_device_id().as_deref() == Some(name)
                && crate::bot::pool_brain::held(host).is_some()
        })
        .await;
        cp
    }

    /// A GitHub webhook routine of the main bot's chat with a public address.
    fn webhook(&self, id: &str, portable: bool, relay: &Relay) {
        let mut routine = task(id);
        routine.bound_thread_id = Some(main_of(&self.host).session_thread_id.to_string());
        self.insert(&routine);
        let ingress = self.ingress();
        ingress
            .register_endpoint(WebhookEndpoint::github(id, secret()))
            .unwrap();
        self.gateway.open_public_route(id, portable, false).unwrap();
        let binding = RelayBinding {
            hub_epoch: 1,
            active_hub_node_id: Some(ids()[1].node_id()),
            state: PublicWebhookBindingState::Active,
            expired: false,
        };
        relay.0.lock().unwrap().0.insert(id.into(), binding);
    }

    fn insert(&self, routine: &crate::scheduled_tasks::TaskRecord) {
        let mut store = self.host.scheduled_tasks().store().lock().unwrap();
        store.insert_task(routine).unwrap();
    }

    fn ingress(&self) -> WebhookIngressGateway {
        WebhookIngressGateway::with_store(Arc::new(now_ms), self.gateway.clone()).unwrap()
    }

    fn deliver(&self, id: &str, delivery: &str) {
        let body = format!(r#"{{"delivery":"{delivery}"}}"#).into_bytes();
        let headers = BTreeMap::from([
            (
                "X-Hub-Signature-256".to_owned(),
                compute_github_signature(&secret(), &body),
            ),
            ("X-GitHub-Delivery".to_owned(), delivery.to_owned()),
        ]);
        let request = InboundWebhookRequest::new(id, headers, body);
        let decision = self.ingress().verify_delivery(&request).unwrap();
        assert_eq!(
            decision.verdict,
            goat2_contracts::WebhookIngressVerdict::Accepted
        );
    }

    fn routine(&self, id: &str) -> Option<crate::scheduled_tasks::TaskRecord> {
        self.host.scheduled_tasks().get_task(id).unwrap()
    }

    fn start_webhooks(&self) {
        let webhooks = &self.host.bot_services().auto_hub.webhooks;
        webhooks.start(self.ports.clone());
        self.look_now();
    }

    /// Ends the pause between two looks.
    fn look_now(&self) {
        let coordinator = &self.host.bot_services().auto_hub;
        *coordinator.webhooks.tried() = Tried::default();
        coordinator.wake.notify_one();
    }

    async fn stop(self) {
        self.host.shutdown().await;
        self.cp.shutdown().await;
        drop(self.dir);
    }
}

fn secret() -> WebhookSecret {
    WebhookSecret::new(SECRET.to_vec()).unwrap()
}

fn holder(relay: &Relay, id: &str) -> (Option<String>, PublicWebhookBindingState) {
    let RelayBinding {
        active_hub_node_id,
        state,
        ..
    } = relay.binding(id).unwrap();
    (active_hub_node_id, state)
}

#[tokio::test]
async fn portable_webhooks_follow_the_hub_and_the_others_stay_home() {
    let [first_id, second_id] = ids().map(|id| id.node_id());
    let relay = Arc::new(Relay::default());
    let first = Desktop::open("first", &relay).await;
    let second = Desktop::open("second", &relay).await;
    let _mesh = link(&first.host, &second.host).await;

    second.webhook("moves", true, &relay);
    second.webhook("pinned", false, &relay);
    second.webhook("taken", true, &relay);
    // The other desktop has a routine of that id already.
    first.insert(&task("taken"));
    second.deliver("moves", "waiting");
    second.start_webhooks();
    let chat = main_of(&second.host).session_thread_id;

    move_home(&first.host, &second.host).await;
    eventually("the installed Hub", || first.host.roster_main().is_some()).await;
    let moved_chat = first.host.roster_main().unwrap().session_thread_id;
    assert_ne!(moved_chat, chat);

    // The new Hub does not take webhooks yet, as a computer from before this never does: nothing is even held.
    second.look_now();
    drive(&second.host).await.unwrap_err();
    assert_eq!(relay.holds(), 0);
    assert!(open_exports(second.dir.path()).unwrap().is_empty());
    assert!(second.routine("moves").unwrap().enabled);

    first.start_webhooks();
    second.look_now();
    eventually("the webhook on the new Hub", || {
        first.routine("moves").is_some_and(|t| t.enabled) && second.routine("moves").is_none()
    })
    .await;
    let arrived = first.routine("moves").unwrap();
    assert_eq!(arrived.bound_thread_id, Some(moved_chat.to_string()));
    assert_eq!(
        (arrived.project_id.as_str(), &arrived.creator_cwd),
        ("", &None)
    );
    let active = PublicWebhookBindingState::Active;
    assert_eq!(holder(&relay, "moves"), (Some(first_id), active));
    let route = first.gateway.public_route("moves").unwrap().unwrap();
    assert_eq!((route.hub_epoch, route.portable), (2, true));
    assert_eq!(second.gateway.public_route("moves").unwrap(), None);
    // What waited came along, and the secret signs new ones.
    assert_eq!(first.gateway.pending_webhooks(9).unwrap().len(), 1);
    assert!(second.gateway.pending_webhooks(9).unwrap().is_empty());
    first.deliver("moves", "new");
    assert_eq!(first.gateway.pending_webhooks(9).unwrap().len(), 2);

    // Refused by the new Hub: back at work where it was.
    eventually("the refused one's return", || {
        open_exports(second.dir.path()).unwrap().is_empty() && relay.holds() >= 2
    })
    .await;
    for id in ["taken", "pinned"] {
        assert_eq!(
            holder(&relay, id),
            (Some(second_id.clone()), active),
            "{id}"
        );
        assert!(second.routine(id).unwrap().enabled, "{id}");
        second.deliver(id, &format!("after-{id}"));
    }
    assert_eq!(second.gateway.pending_webhooks(9).unwrap().len(), 2);
    assert!(first.routine("pinned").is_none());
    let held = relay.holds();
    drive(&second.host).await.unwrap();
    assert_eq!(relay.holds(), held, "a refused one rests");
    first.stop().await;
    second.stop().await;
}

/// The Hub moved on or came back while a webhook was on its way: the relay lifts the hold, and it works again here.
#[tokio::test]
async fn a_webhook_on_its_way_to_a_former_hub_comes_back() {
    let relay = Arc::new(Relay::default());
    let desktop = Desktop::open("second", &relay).await;
    desktop.webhook("moves", true, &relay);
    desktop.start_webhooks();
    // Alone in its mesh, so the coordinator's own passes end before this one.
    let peers = Arc::new(BTreeMap::from([(
        "second".to_owned(),
        desktop.host.clone(),
    )]));
    let mesh = super::super::tests::TestMesh {
        me: "second".into(),
        peers: Arc::downgrade(&peers),
    };
    let coordinator = &desktop.host.bot_services().auto_hub;
    coordinator.test_mesh.set(mesh).unwrap();
    let target = ids()[0].node_id();
    let (id, _) = export(desktop.dir.path(), &desktop.ports, "moves", &target)
        .unwrap()
        .unwrap();
    let migrating = PublicWebhookBindingState::Migrating;
    assert_eq!(holder(&relay, "moves").1, migrating);
    // The same export goes on under its id, also after a restart.
    let (again, _) = export(desktop.dir.path(), &desktop.ports, "moves", &target)
        .unwrap()
        .unwrap();
    assert_eq!(id, again);
    desktop.look_now();
    eventually("the webhook's return", || {
        open_exports(desktop.dir.path()).unwrap().is_empty()
    })
    .await;
    assert_eq!(
        holder(&relay, "moves"),
        (Some(ids()[1].node_id()), PublicWebhookBindingState::Active)
    );
    desktop.deliver("moves", "after");
    assert_eq!(desktop.gateway.pending_webhooks(9).unwrap().len(), 1);
    let journal = super::super::webhook_transfer::ExportJournal::load(desktop.dir.path(), &id);
    assert_eq!(journal.unwrap().state, ExportJournalState::Aborted);
    desktop.stop().await;
}

#[test]
fn a_routine_is_bound_only_to_a_chat_of_the_installed_hub() {
    let snapshot = |thread: Option<&str>| WebhookTaskSnapshot {
        task: crate::scheduled_tasks::TaskRecord {
            bound_thread_id: thread.map(str::to_owned),
            creator_cwd: Some("/only/there".into()),
            ..task("moves")
        },
        admissions: Vec::new(),
        deliveries: Vec::new(),
        capture_armed_at_ms: None,
        routing: None,
        applied_secret_rotation: None,
    };
    let chats = BTreeMap::from([(ThreadId::new("thr_a"), ThreadId::new("thr_b"))]);
    let mut known = snapshot(Some("thr_a"));
    bind(&mut known, &chats).unwrap();
    assert_eq!(known.task.bound_thread_id.as_deref(), Some("thr_b"));
    assert_eq!(
        (known.task.creator_cwd, known.task.project_id),
        (None, String::new())
    );
    for thread in [Some("thr_other"), None] {
        assert!(bind(&mut snapshot(thread), &chats).is_err());
    }
}
