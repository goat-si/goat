//! This Hub's adapter over an attached connection, against a relay that keeps its routes in memory. A host crate never
//! depends on the relay, so the relay here speaks only the attach messages of goat2-pen-proto and checks what the real one
//! checks about a move. The real relay and daemon run together in goat2-pen-cli's webhook_attach tests.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use goat2_host_core::gateway::store::PublicWebhookRoute;
use goat2_pen_proto::webhook::{
    AckReason, Answer, Delivery, EdgeAck, HostCommand, HostEvent, OfflineOffer, PROTOCOL_OFFLINE,
    Refusal, Registration, Request, ToNode, ToRelay, attach_len, encode_attach,
};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, DuplexStream};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use super::*;

const HOST: &str = "hooks.example.com";

async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep pause of a bounded poll
    }
    panic!("timed out waiting for {what}");
}

/// Runs a blocking transfer step beside the async parts it talks to.
async fn step<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    tokio::task::block_in_place(f)
}

/// What became of a sender's request.
#[derive(Debug, PartialEq, Eq)]
enum Sent {
    /// The Hub's own answer.
    Hub(EdgeAck, Option<AckReason>),
    UnknownToken,
    /// Held for a move.
    Migrating,
    /// No Hub is attached for the route.
    Offline,
}

const STORED: Sent = Sent::Hub(EdgeAck::Stored, None);

struct Bound {
    registration: Registration,
    moving_to: Option<String>,
}

impl Bound {
    /// Whether a sender's address ends in this route's segment.
    fn serves(&self, segment: &str) -> bool {
        segment.eq(&self.registration.opaque_token)
    }
}

struct Attached {
    sign_pub: [u8; 32],
    events: mpsc::UnboundedSender<HostEvent>,
}

#[derive(Default)]
struct RelayState {
    hubs: HashMap<String, Attached>,
    /// By webhook id: every Hub here is in one account.
    routes: HashMap<String, Bound>,
    waiting: HashMap<u32, oneshot::Sender<Sent>>,
    last_delivery: u32,
    /// The relay is from before kept deliveries, or speaks of them and says there are this many.
    kept: Option<u32>,
    not_entitled: bool,
    /// The relay can not save a change right now.
    disk_full: bool,
    /// The last rotation's grace.
    grace_secs: Option<u32>,
}

#[derive(Clone, Default)]
struct TestRelay(Arc<Mutex<RelayState>>);

impl RelayState {
    fn signed_by(&self, node: &str, message: &[u8], sig: &str) -> bool {
        URL_SAFE_NO_PAD
            .decode(sig)
            .is_ok_and(|sig| verify_ed25519(&self.hubs[node].sign_pub, message, &sig).is_ok())
    }

    fn change(&mut self, node: &str, request: Request) -> Result<Answer, Refusal> {
        if self.not_entitled {
            return Err(Refusal::NotEntitled);
        }
        if self.disk_full {
            return Err(Refusal::Storage);
        }
        match request {
            Request::Register { registration } => {
                assert!(self.kept.is_some() || registration.offline_ttl_secs == 0);
                registration.validate().map_err(|_| Refusal::Invalid)?;
                if registration.hub_node_id != node {
                    return Err(Refusal::WrongNode);
                }
                if let Some(held) = self.routes.get(&registration.webhook_id) {
                    let same = Registration {
                        offline_ttl_secs: held.registration.offline_ttl_secs,
                        ..registration.clone()
                    };
                    if held.registration == same && held.moving_to.is_none() {
                        let bound = self.routes.get_mut(&registration.webhook_id).unwrap();
                        bound.registration = registration;
                        return Ok(Answer::Done);
                    }
                    if held.registration.hub_node_id != node {
                        return Err(Refusal::WrongNode);
                    }
                    if held.moving_to.is_some() {
                        return Err(Refusal::Migrating);
                    }
                    if held.registration.hub_epoch >= registration.hub_epoch {
                        return Err(Refusal::StaleEpoch);
                    }
                }
                let bound = Bound {
                    registration,
                    moving_to: None,
                };
                self.routes
                    .insert(bound.registration.webhook_id.clone(), bound);
            }
            Request::Binding { webhook_id } => {
                return Ok(match self.routes.get(&webhook_id) {
                    None => Answer::Unknown,
                    Some(b) => Answer::Binding {
                        hub_epoch: b.registration.hub_epoch,
                        hub_node_id: b.registration.hub_node_id.clone(),
                        migrating: b.moving_to.is_some(),
                    },
                });
            }
            Request::Hold {
                webhook_id,
                target_node_id,
                proof,
            } => {
                if proof.node_id != node
                    || !self.signed_by(node, &proof.signing_bytes(), &proof.sig)
                {
                    return Err(Refusal::BadSignature);
                }
                self.own(node, &webhook_id, proof.hub_epoch)?.moving_to = Some(target_node_id);
            }
            Request::Release {
                webhook_id,
                hub_epoch,
            } => self.own(node, &webhook_id, hub_epoch)?.moving_to = None,
            Request::Revoke {
                webhook_id,
                hub_epoch,
            } => {
                self.own(node, &webhook_id, hub_epoch)?;
                self.routes.remove(&webhook_id);
            }
            // A relay from before these drops the connection over them.
            Request::Rotate { .. } | Request::Offline { .. } if self.kept.is_none() => {
                panic!("sent to a relay that does not know it")
            }
            Request::Offline { .. } => {
                return Ok(Answer::Offline {
                    ttl_secs: 3600,
                    items: self.kept.unwrap_or_default(),
                    bytes: 10,
                    oldest_received_at_ms: Some(START_MS),
                });
            }
            Request::Rotate {
                registration,
                grace_secs,
            } => {
                self.grace_secs = Some(grace_secs);
                return self.change(node, Request::Register { registration });
            }
            Request::PublishBindUpdate { update } => {
                if !self.signed_by(node, &update.signing_bytes(), &update.sig) {
                    return Err(Refusal::BadSignature);
                }
                let bound = self
                    .routes
                    .get_mut(&update.webhook_id)
                    .ok_or(Refusal::WrongNode)?;
                match &bound.moving_to {
                    None => return Err(Refusal::NotMigrating),
                    Some(to) if to != node => return Err(Refusal::WrongNode),
                    Some(_) => {}
                }
                if update.hub_epoch != bound.registration.hub_epoch + 1 {
                    return Err(Refusal::StaleEpoch);
                }
                bound.registration.hub_epoch = update.hub_epoch;
                bound.registration.hub_node_id = node.to_owned();
                bound.moving_to = None;
            }
        }
        Ok(Answer::Done)
    }

    /// The caller's own binding at this epoch.
    fn own(&mut self, node: &str, id: &str, epoch: u64) -> Result<&mut Bound, Refusal> {
        let bound = self.routes.get_mut(id).ok_or(Refusal::WrongNode)?;
        if bound.registration.hub_node_id != node {
            return Err(Refusal::WrongNode);
        }
        if bound.registration.hub_epoch != epoch {
            return Err(Refusal::StaleEpoch);
        }
        Ok(bound)
    }
}

impl TestRelay {
    fn state(&self) -> std::sync::MutexGuard<'_, RelayState> {
        self.0.lock().unwrap()
    }

    /// Serves one attached Hub, as the daemon and the relay behind it would, until its connection ends.
    async fn serve(self, id: ([u8; 32], String), stream: DuplexStream) {
        let (sign_pub, node) = id;
        let (events, mut out) = mpsc::unbounded_channel();
        let say = |id, message| {
            let _ = events.send(HostEvent::Message {
                link: 1,
                id,
                message,
            });
        };
        let _ = events.send(HostEvent::Up {
            link: 1,
            relay: "wss://relay.example.com".into(),
        });
        let welcome = |offline| ToNode::Welcome {
            account_id: "acct-1".into(),
            public_host: HOST.into(),
            max_body_bytes: 640 << 10,
            offline,
        };
        if self.state().not_entitled {
            say(0, ToNode::NotEntitled);
        } else {
            say(0, welcome(None));
        }
        let attached = Attached {
            sign_pub,
            events: events.clone(),
        };
        self.state().hubs.insert(node.clone(), attached);
        let (mut reader, mut writer) = tokio::io::split(stream);
        let tell = async {
            while let Some(event) = out.recv().await {
                let bytes = encode_attach(&event).unwrap();
                if writer.write_all(&bytes).await.is_err() {
                    return;
                }
            }
        };
        let hear = async {
            let mut header = [0; 4];
            while reader.read_exact(&mut header).await.is_ok() {
                let mut body = vec![0; attach_len(header).unwrap()];
                reader.read_exact(&mut body).await.unwrap();
                let command: HostCommand = serde_json::from_slice(&body).unwrap();
                if command.link == 0 {
                    assert_eq!(command, HostCommand::hello(PROTOCOL_OFFLINE));
                    if self.state().kept.is_some() {
                        let offer = OfflineOffer {
                            max_ttl_secs: 3600,
                            route_items: 200,
                            route_bytes: 1 << 24,
                        };
                        say(0, welcome(Some(offer)));
                    }
                    continue;
                }
                match command.message {
                    ToRelay::Ready { .. } => panic!("the daemon says ready, never the host"),
                    ToRelay::Ack { ack, reason } => {
                        if let Some(sender) = self.state().waiting.remove(&command.id) {
                            let _ = sender.send(Sent::Hub(ack, reason));
                        }
                    }
                    ToRelay::Request { request } => {
                        let answer = self
                            .state()
                            .change(&node, request)
                            .unwrap_or_else(|reason| Answer::Refused { reason });
                        say(command.id, ToNode::Answer { answer });
                    }
                }
            }
        };
        tokio::select! {
            () = tell => {}
            () = hear => {}
        }
        self.state().hubs.remove(&node);
    }

    /// A sender's request to an address: what the Hub that holds the route answers.
    fn post(&self, segment: &str, request: &InboundWebhookRequest) -> JoinHandle<Sent> {
        self.deliver(segment, request, None, START_MS)
    }

    fn deliver(
        &self,
        segment: &str,
        request: &InboundWebhookRequest,
        kept: Option<&str>,
        received_at_ms: u64,
    ) -> JoinHandle<Sent> {
        let mut state = self.state();
        let state = &mut *state;
        let now = |sent| tokio::spawn(std::future::ready(sent));
        let Some(bound) = state.routes.values().find(|bound| bound.serves(segment)) else {
            return now(Sent::UnknownToken);
        };
        if bound.moving_to.is_some() {
            return now(Sent::Migrating);
        }
        let Some(hub) = state.hubs.get(&bound.registration.hub_node_id) else {
            return now(Sent::Offline);
        };
        let delivery = Delivery {
            webhook_id: bound.registration.webhook_id.clone(),
            hub_epoch: bound.registration.hub_epoch,
            url_secret: None,
            headers: request
                .headers
                .iter()
                .filter(|(name, _)| !name.starts_with("x-goat-internal-"))
                .map(|(name, value)| (name.to_lowercase(), value.clone()))
                .collect(),
            path: format!("/v1/hooks/{}", bound.registration.webhook_id),
            query: String::new(),
            body_b64: URL_SAFE_NO_PAD.encode(&request.body),
            peer_ip: "198.51.100.7".into(),
            received_at_ms,
        };
        state.last_delivery += 1;
        let id = state.last_delivery;
        let (tx, rx) = oneshot::channel();
        state.waiting.insert(id, tx);
        let _ = hub.events.send(HostEvent::Message {
            link: 1,
            id,
            message: ToNode::Deliver {
                delivery,
                relay_delivery_id: kept.map(str::to_owned),
            },
        });
        tokio::spawn(async move { rx.await.unwrap_or(Sent::Offline) })
    }
}

struct Hub {
    control: LivePenWebhookRelayControl,
    attached: JoinHandle<()>,
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.attached.abort();
    }
}

impl Hub {
    async fn start(
        dir: &Path,
        store: &Arc<GatewayStore>,
        id: &PenIdentity,
        relay: &TestRelay,
    ) -> Self {
        let hub = Self::start_unwelcome(dir, store, id, relay);
        eventually("the relay's welcome", || hub.control.welcomed_relays() == 1).await;
        hub
    }

    fn start_unwelcome(
        dir: &Path,
        store: &Arc<GatewayStore>,
        id: &PenIdentity,
        relay: &TestRelay,
    ) -> Self {
        let pen = dir.join("pen");
        std::fs::create_dir_all(&pen).unwrap();
        std::fs::write(
            pen.join(goat2_pen_proto::node_identity::FILE),
            serde_json::to_vec(&goat2_pen_proto::node_identity::IdentityFile::from_identity(id))
                .unwrap(),
        )
        .unwrap();
        let control = LivePenWebhookRelayControl::new(dir, Arc::clone(store));
        let ingress = control.ingress(Arc::default()).unwrap();
        let attached = Self::attach(&control, ingress, id, relay);
        Hub { control, attached }
    }

    fn attach(
        control: &LivePenWebhookRelayControl,
        ingress: Arc<WebhookIngressGateway>,
        id: &PenIdentity,
        relay: &TestRelay,
    ) -> JoinHandle<()> {
        let (host, daemon) = tokio::io::duplex(1 << 20);
        let served = relay.clone().serve((*id.sign_pub(), id.node_id()), daemon);
        tokio::spawn(served);
        let me = control.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = me.serve(host, &ingress) => {}
                () = me.keep_in_step() => {}
            }
        })
    }
}

async fn registered(hub: &Hub, world: &World) -> PublicWebhookRoute {
    let route = world
        .source_gateway
        .open_public_route("hook", true, false)
        .unwrap();
    for _ in 0..200 {
        let known = step(|| hub.control.binding("hook")).await;
        if known.is_ok_and(|b| b.hub_epoch == route.hub_epoch) {
            return route;
        }
        tokio::time::sleep(Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep pause of a bounded poll
    }
    panic!("the route never reached the relay");
}

fn pending(store: &GatewayStore) -> usize {
    store.pending_webhooks(64).unwrap().len()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delivery_is_acknowledged_only_after_the_commit() {
    let world = World::new();
    let relay = TestRelay::default();
    let hub = Hub::start(&world.source_dir, &world.source_gateway, &world.old, &relay).await;
    let route = registered(&hub, &world).await;

    // While something else holds SQLite's write lock the delivery can not commit, and its sender waits.
    let blocker = rusqlite::Connection::open(world.source_dir.join("gateway.sqlite")).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let sent = relay.post(&route.token, &world.request("github-delivery-1"));
    tokio::time::sleep(Duration::from_millis(400)).await; // discipline-allow: test-fixed-sleep proves that no answer comes yet; the answer itself is awaited
    assert!(!sent.is_finished(), "answered before the commit");
    blocker.execute_batch("COMMIT").unwrap();
    assert_eq!(sent.await.unwrap(), STORED);
    assert_eq!(pending(&world.source_gateway), 1);
    let again = relay.post(&route.token, &world.request("github-delivery-1"));
    assert_eq!(again.await.unwrap(), Sent::Hub(EdgeAck::Duplicate, None));

    let mut forged = world.request("github-delivery-2");
    forged.body.push(b' ');
    let refused = Sent::Hub(EdgeAck::Rejected(401), None);
    assert_eq!(relay.post(&route.token, &forged).await.unwrap(), refused);

    // Given up: the relay forgets the address.
    world.source_gateway.close_public_route("hook").unwrap();
    for _ in 0..200 {
        let sent = relay.post(&route.token, &world.request("github-delivery-3"));
        if sent.await.unwrap() == Sent::UnknownToken
            && world
                .source_gateway
                .public_route_tasks(HOST)
                .unwrap()
                .is_empty()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep pause of a bounded poll
    }
    assert!(
        world
            .source_gateway
            .public_route_tasks(HOST)
            .unwrap()
            .is_empty()
    );

    let route = registered(&hub, &world).await;
    hub.attached.abort();
    eventually("the host's detach", || hub.control.welcomed_relays() == 0).await;
    eventually("the relay's side", || relay.state().hubs.is_empty()).await;
    let sent = relay.post(&route.token, &world.request("github-delivery-4"));
    assert_eq!(sent.await.unwrap(), Sent::Offline);
    assert_eq!(
        step(|| hub.control.binding("hook")).await,
        Err(TransferError::RelayUnavailable)
    );
}

struct Move<'a> {
    world: &'a World,
    source: Hub,
    target: Hub,
}

impl Move<'_> {
    fn export(&self, id: &str) -> Result<PortableWebhookBundle, TransferError> {
        let w = self.world;
        export_portable_webhook(
            &w.source_dir,
            &w.source_gateway,
            &PortableTransferRequest {
                transfer_id: id.into(),
                task_id: "hook".into(),
                target_hub_node_id: w.target.node_id(),
                old_hub_epoch: 1,
                now_ms: START_MS,
                portable_webhooks: true,
            },
            &self.source.control,
            &FakeSigner(&w.old),
            &FakeKeys::new(&w.old, &[&w.old, &w.target]),
        )
    }

    fn stage(&self, bundle: &PortableWebhookBundle) -> Result<TransferJournal, TransferError> {
        let w = self.world;
        stage_portable_webhook(
            &w.target_dir,
            &w.target_gateway,
            bundle,
            true,
            &self.target.control,
            &FakeSigner(&w.target),
            &FakeKeys::new(&w.target, &[&w.old, &w.target]),
        )
    }

    fn activate(&self, id: &str) -> Result<TransferJournal, TransferError> {
        let w = self.world;
        activate_portable_webhook(
            &w.target_dir,
            &w.target_gateway,
            id,
            &self.target.control,
            &FakeSigner(&w.target),
            &FakeKeys::new(&w.target, &[&w.old, &w.target]),
            START_MS,
        )
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_webhook_moves_between_two_hubs_and_keeps_its_address() {
    let world = World::new();
    let relay = TestRelay::default();
    let source = Hub::start(&world.source_dir, &world.source_gateway, &world.old, &relay).await;
    let target = Hub::start(
        &world.target_dir,
        &world.target_gateway,
        &world.target,
        &relay,
    )
    .await;
    let route = registered(&source, &world).await;
    let mv = Move {
        world: &world,
        source,
        target,
    };

    // Given up after the bundle left: the relay's release decides, and the target can no longer bind.
    let bundle = step(|| mv.export("transfer-given-up")).await.unwrap();
    step(|| mv.stage(&bundle)).await.unwrap();
    let held = relay.post(&route.token, &world.request("github-held"));
    assert_eq!(held.await.unwrap(), Sent::Migrating);
    let control = &mv.source.control;
    let given_up = step(|| {
        abort_portable_export(
            &world.source_dir,
            &world.source_gateway,
            "hook",
            "transfer-given-up",
            control,
        )
    });
    assert_eq!(given_up.await, Ok(true));
    assert!(step(|| mv.activate("transfer-given-up")).await.is_err());
    step(|| mv.target.control.recover()).await;
    assert!(
        world
            .target_gateway
            .staged_webhook_transfer_ids()
            .unwrap()
            .is_empty()
    );
    let back = relay.post(&route.token, &world.request("github-back"));
    assert_eq!(back.await.unwrap(), STORED);
    assert_eq!(pending(&world.source_gateway), 1);

    // The real move, with a recovery pass on both sides in its middle.
    let bundle = step(|| mv.export("transfer-moved")).await.unwrap();
    assert!(!format!("{bundle:?}").contains("whpub_"));
    assert!(
        !String::from_utf8(bundle.to_json().unwrap())
            .unwrap()
            .contains("whpub_")
    );
    step(|| mv.stage(&bundle)).await.unwrap();
    step(|| mv.target.control.recover()).await;
    step(|| mv.source.control.recover()).await;
    step(|| mv.activate("transfer-moved")).await.unwrap();
    let binding = step(|| mv.source.control.binding("hook")).await.unwrap();
    assert_eq!(binding.hub_epoch, 2);
    assert_eq!(binding.active_hub_node_id, Some(world.target.node_id()));
    let moved = world.target_gateway.public_route("hook").unwrap().unwrap();
    assert_eq!(
        (moved.token.as_str(), moved.hub_epoch),
        (route.token.as_str(), 2)
    );

    let after = relay.post(&route.token, &world.request("github-after"));
    assert_eq!(after.await.unwrap(), STORED);
    assert_eq!(
        pending(&world.target_gateway),
        2,
        "the moved delivery and the new one"
    );
    assert_eq!(pending(&world.source_gateway), 0);
    // The old Hub learns from the relay that the target is live, and cleans up.
    step(|| mv.source.control.recover()).await;
    assert!(
        world
            .source_gateway
            .load_webhook_endpoint("hook")
            .unwrap()
            .is_none()
    );
    assert_eq!(world.source_gateway.public_route("hook").unwrap(), None);
    assert!(
        world
            .source_gateway
            .public_route_tasks(HOST)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_member_key_must_derive_its_node_id() {
    let id = PenIdentity::from_seeds([5; 32], [6; 32]).unwrap();
    let other = PenIdentity::from_seeds([7; 32], [8; 32]).unwrap();
    let encode = |key: &[u8; 32]| URL_SAFE_NO_PAD.encode(key);
    let noise = encode(id.noise_pub());
    let pair =
        |sign: &[u8; 32]| super::super::live::member_key_pair(&id.node_id(), &encode(sign), &noise);
    assert_eq!(pair(id.sign_pub()), Some((*id.sign_pub(), *id.noise_pub())));
    assert_eq!(pair(other.sign_pub()), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_owner_can_tell_why_an_address_works_or_not() {
    let world = World::new();
    let relay = TestRelay::default();
    relay.state().kept = Some(0);
    let hub = Hub::start(&world.source_dir, &world.source_gateway, &world.old, &relay).await;
    let c = &hub.control;
    let status = async || {
        let status = step(|| c.route_status("hook")).await.unwrap();
        status.map(|s| (s.state, s.offline_ttl_secs))
    };
    assert_eq!(status().await, None, "no address yet");
    eventually("the relay's offer", || {
        matches!(&c.relays()[..], [RelayStatus { relay, offer: RelayOffer::Offered { offline_max_ttl_secs: Some(3600), .. } }]
            if relay == "wss://relay.example.com")
    })
    .await;
    let route = registered(&hub, &world).await;
    assert_eq!(
        status().await,
        Some((RouteState::Active, DEFAULT_OFFLINE_TTL_SECS))
    );
    let ttl = || relay.state().routes["hook"].registration.offline_ttl_secs;
    assert_eq!(ttl(), DEFAULT_OFFLINE_TTL_SECS);
    // The owner turns it off, which reaches the relay and outlives this process.
    c.set_offline_ttl("hook", 0).unwrap();
    eventually("the new limit", || ttl() == 0).await;
    assert!(c.set_offline_ttl("hook", 259_201).is_err());
    let again = LivePenWebhookRelayControl::new(&world.source_dir, world.source_gateway.clone());
    assert_eq!(again.offline_ttl("hook"), 0);

    relay.state().kept = Some(3);
    let buffered = RouteState::Buffered {
        items: 3,
        bytes: 10,
        oldest_received_at_ms: Some(START_MS),
    };
    assert_eq!(status().await, Some((buffered, 0)));
    relay.state().routes.get_mut("hook").unwrap().moving_to = Some("n".into());
    assert_eq!(status().await.unwrap().0, RouteState::Moving);
    relay.state().routes.remove("hook");
    assert_eq!(status().await.unwrap().0, RouteState::Unregistered);

    // The plan ends while connected. No new address is opened on that relay.
    relay.state().not_entitled = true;
    assert_eq!(status().await.unwrap().0, RouteState::NotEntitled);
    assert_eq!(c.relays()[0].offer, RelayOffer::NotEntitled);
    world.source_gateway.close_public_route("hook").unwrap();
    assert!(
        world
            .source_gateway
            .open_public_route("hook", true, false)
            .is_err()
    );
    // It comes back.
    relay.state().not_entitled = false;
    c.set_offline_ttl("hook", 60).unwrap();
    eventually("the offer again", || {
        world
            .source_gateway
            .open_public_route("hook", true, false)
            .is_ok()
    })
    .await;
    assert_ne!(
        world
            .source_gateway
            .public_route("hook")
            .unwrap()
            .unwrap()
            .token,
        route.token
    );
    let json = serde_json::to_value(c.relays()).unwrap();
    assert_eq!(json[0]["offer"]["state"], "offered");
    hub.attached.abort();
    eventually("the host's detach", || c.relays().is_empty()).await;
    assert_eq!(status().await.unwrap().0, RouteState::Disconnected);
}

/// What used to be one line in the log.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_relay_that_does_not_serve_the_account_says_so_from_the_start() {
    let world = World::new();
    let relay = TestRelay::default();
    relay.state().not_entitled = true;
    let hub = Hub::start_unwelcome(&world.source_dir, &world.source_gateway, &world.old, &relay);
    eventually("the refusal", || {
        hub.control
            .relays()
            .first()
            .is_some_and(|r| r.offer == RelayOffer::NotEntitled)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_leaked_address_is_replaced_or_revoked_at_once() {
    let world = World::new();
    let relay = TestRelay::default();
    relay.state().kept = Some(0);
    let hub = Hub::start(&world.source_dir, &world.source_gateway, &world.old, &relay).await;
    eventually("the relay's offer", || {
        hub.control.relays().iter().any(|r| {
            matches!(
                r.offer,
                RelayOffer::Offered {
                    offline_max_ttl_secs: Some(_),
                    ..
                }
            )
        })
    })
    .await;
    let leaked = registered(&hub, &world).await;
    let c = &hub.control;
    let next = step(|| c.rotate_public_route("hook", 0)).await.unwrap();
    assert_eq!(next.relay, RelayTold::Confirmed);
    let next = next.route;
    assert_ne!(next.token, leaked.token);
    assert!(next.hub_epoch > leaked.hub_epoch);
    // Before the call returned, not at some later pass.
    let sent = relay.post(&leaked.token, &world.request("github-leaked"));
    assert_eq!(sent.await.unwrap(), Sent::UnknownToken);
    let sent = relay.post(&next.token, &world.request("github-new"));
    assert_eq!(sent.await.unwrap(), STORED);
    assert_eq!(relay.state().grace_secs, None);
    step(|| c.rotate_public_route("hook", 600)).await.unwrap();
    assert_eq!(relay.state().grace_secs, Some(600));
    assert!(
        step(|| c.rotate_public_route("hook", 86_401))
            .await
            .is_err()
    );

    let revoked = Revoked {
        was_open: true,
        relay: RelayTold::Confirmed,
    };
    assert_eq!(step(|| c.revoke_public_route("hook")).await, Ok(revoked));
    assert!(relay.state().routes.is_empty());
    assert_eq!(world.source_gateway.public_route("hook").unwrap(), None);
    assert!(step(|| c.rotate_public_route("hook", 0)).await.is_err());

    // Without a relay a leaked address still stops here.
    let last = registered(&hub, &world).await;
    hub.attached.abort();
    eventually("the host's detach", || c.relays().is_empty()).await;
    world.source_gateway.relay_offers().set(Default::default());
    let offline = step(|| c.rotate_public_route("hook", 0)).await;
    assert_eq!(offline, Err(TransferError::RelayUnavailable));
    assert_eq!(world.source_gateway.public_route("hook").unwrap(), None);
    assert!(!last.token.is_empty());
    let revoked = step(|| c.revoke_public_route("hook")).await.unwrap();
    assert_eq!(revoked.relay, RelayTold::Pending);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_kept_delivery_sent_twice_is_stored_once() {
    let world = World::new();
    let relay = TestRelay::default();
    let hub = Hub::start(&world.source_dir, &world.source_gateway, &world.old, &relay).await;
    let route = registered(&hub, &world).await;
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() as u64;
    let arrived = now - 24 * 3_600_000;
    let request = world.request("github-kept");
    for expected in [EdgeAck::Stored, EdgeAck::Duplicate] {
        let sent = relay.deliver(&route.token, &request, Some("whbuf-1"), arrived);
        assert_eq!(sent.await.unwrap(), Sent::Hub(expected, None));
    }
    assert_eq!(pending(&world.source_gateway), 1);
}

/// The relay sets such a delivery aside. Without the reason it would send it again and hold up the others.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_relay_is_told_when_a_kept_delivery_may_have_run() {
    let world = World::new();
    let relay = TestRelay::default();
    let hub = Hub::start(&world.source_dir, &world.source_gateway, &world.old, &relay).await;
    let route = registered(&hub, &world).await;
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() as u64;
    // An hour ago is the last time something had to be forgotten.
    rusqlite::Connection::open(world.source_gateway.path())
        .unwrap()
        .execute(
            "INSERT INTO webhook_relay_forgotten (webhook_id, relay_ids_at_ms) VALUES ('hook', ?1)",
            [(now - 3_600_000) as i64],
        )
        .unwrap();
    let request = world.request("github-kept");
    let unknown = Sent::Hub(EdgeAck::Rejected(503), Some(AckReason::MayHaveRun));
    for (arrived, expected) in [(now - 7_200_000, unknown), (now - 60_000, STORED)] {
        let sent = relay.deliver(&route.token, &request, Some("whbuf-1"), arrived);
        assert_eq!(sent.await.unwrap(), expected);
    }
    assert_eq!(pending(&world.source_gateway), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revocation_the_relay_could_not_save_is_asked_for_again() {
    let world = World::new();
    let relay = TestRelay::default();
    let hub = Hub::start(&world.source_dir, &world.source_gateway, &world.old, &relay).await;
    let leaked = registered(&hub, &world).await;
    relay.state().disk_full = true;
    let pending = |was_open| Revoked {
        was_open,
        relay: RelayTold::Pending,
    };
    for was_open in [true, false] {
        let revoked = step(|| hub.control.revoke_public_route("hook")).await;
        assert_eq!(revoked, Ok(pending(was_open)));
    }
    // This Hub takes nothing for it from here on.
    let sent = relay.post(&leaked.token, &world.request("github-leaked"));
    let refused = Sent::Hub(EdgeAck::Rejected(404), None);
    assert_eq!(sent.await.unwrap(), refused);
    relay.state().disk_full = false;
    eventually("the relay forgets the address", || {
        relay.state().routes.is_empty()
    })
    .await;
}

/// A store that hangs, and senders that do not stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deliveries_past_the_queue_are_refused_at_once() {
    let world = World::new();
    let relay = TestRelay::default();
    let mut hub = Hub::start(&world.source_dir, &world.source_gateway, &world.old, &relay).await;
    let route = registered(&hub, &world).await;
    let ingress = hub.control.ingress(Arc::default()).unwrap();
    let mut db = rusqlite::Connection::open(world.source_gateway.path()).unwrap();
    let stuck = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let request = world.request("github-1");
    let mut waiting: Vec<_> = (0..64)
        .map(|_| relay.post(&route.token, &request))
        .collect();
    let refused = relay.post(&route.token, &request);
    tokio::select! {
        sent = refused => {
            assert_eq!(sent.unwrap(), Sent::Hub(EdgeAck::Rejected(503), None));
        }
        _ = waiting.remove(0) => panic!("the store hangs"),
    }
    // A new connection does not get a queue of its own while the old one is still full.
    hub.attached.abort();
    eventually("the old connection's end", || relay.state().hubs.is_empty()).await;
    hub.attached = Hub::attach(&hub.control, ingress, &world.old, &relay);
    eventually("the relay's welcome", || hub.control.welcomed_relays() == 1).await;
    // One that got a place would wait for the store, and hear 503 only then.
    let refused = relay.post(&route.token, &request);
    let refused = tokio::time::timeout(Duration::from_secs(4), refused).await;
    let refused = refused.expect("refused without a wait").unwrap();
    assert_eq!(refused, Sent::Hub(EdgeAck::Rejected(503), None));
    drop(stuck);
}
