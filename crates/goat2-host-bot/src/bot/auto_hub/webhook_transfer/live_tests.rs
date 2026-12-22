//! The whole transport with nothing faked between a sender and SQLite but the daemon process: a served relay, the
//! node's uplink and bridge, and this Hub's adapter over its attached connection.

use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use goat2_host_core::gateway::store::PublicWebhookRoute;
use goat2_pen_net::clock::Cancel;
use goat2_pen_net::socket::NetEnv;
use goat2_pen_net::uplink::{Uplink, UplinkOptions, WebhookBridge, serve_attached};
use goat2_pen_relay::policy::entitlement::{Entitlement, sign_entitlement};
use goat2_pen_relay::serve::server::{EntitlementOptions, ServeOptions, TlsMode, listen, serve_on};
use goat2_pen_relay::webhook_ingress::WebhookListenerConfig;
use goat2_pen_relay::{CoreRelayFactory, NoHooks};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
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

struct LiveRelay {
    url: String,
    hooks: SocketAddr,
    _task: JoinHandle<()>,
}

/// The relay as relay serve runs it, with a webhook listener.
async fn relay(state: &Path) -> LiveRelay {
    let ln = listen("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", ln.local_addr().unwrap());
    let mut opts = ServeOptions::new("", TlsMode::Plain);
    opts.config.webhook_ingress = Some(WebhookListenerConfig::new(
        "127.0.0.1:0".into(),
        HOST.into(),
        state.join("relay-webhooks.json"),
    ));
    let signer = PenIdentity::from_seeds([1; 32], [2; 32]).unwrap();
    opts.entitlement = Some(EntitlementOptions {
        keys: [("k1".to_owned(), *signer.sign_pub())].into(),
        ..EntitlementOptions::default()
    });
    opts.getenv = Some(Arc::new(|_: &str| String::new()));
    let (tx, hooks) = tokio::sync::oneshot::channel();
    opts.webhook_ready = Some(Box::new(move |addr| tx.send(addr).unwrap()));
    let task = tokio::spawn(async move {
        let forever = std::future::pending::<()>();
        serve_on(
            opts,
            ln,
            forever,
            |_| {},
            Arc::new(NoHooks),
            &CoreRelayFactory,
        )
        .await
        .unwrap();
    });
    LiveRelay {
        url,
        hooks: hooks.await.unwrap(),
        _task: task,
    }
}

fn entitlement(node_id: &str) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let ent = Entitlement {
        account_id: "acct-1".into(),
        jti: format!("jti-{node_id}"),
        node_id: node_id.into(),
        relay_allowed: true,
        issued_at: now - 10,
        expires_at: now + 3600,
        ..Entitlement::default()
    };
    sign_entitlement(&[1; 32], "k1", &ent).unwrap()
}

struct Hub {
    control: LivePenWebhookRelayControl,
    attached: JoinHandle<()>,
    cancel: Cancel,
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.attached.abort();
        self.cancel.cancel();
    }
}

impl Hub {
    async fn start(
        dir: &Path,
        store: &Arc<GatewayStore>,
        id: PenIdentity,
        relay: &LiveRelay,
    ) -> Self {
        let pen = dir.join("pen");
        std::fs::create_dir_all(&pen).unwrap();
        std::fs::write(
            pen.join(goat2_pen_proto::node_identity::FILE),
            serde_json::to_vec(&goat2_pen_proto::node_identity::IdentityFile::from_identity(&id))
                .unwrap(),
        )
        .unwrap();
        let bridge = WebhookBridge::new();
        let token = entitlement(&id.node_id());
        let uplink = Uplink::new(
            &relay.url,
            Arc::new(id),
            NetEnv::system(),
            UplinkOptions {
                entitlement: Some(Arc::new(move || token.clone())),
                webhooks: Some(Arc::clone(&bridge)),
                ..UplinkOptions::default()
            },
        );
        let cancel = Cancel::new();
        let until = cancel.clone();
        tokio::spawn(async move { uplink.run(&until).await });

        let control = LivePenWebhookRelayControl::new(dir, Arc::clone(store));
        let ingress = control.ingress(Arc::default()).unwrap();
        let (host, daemon) = tokio::io::duplex(1 << 20);
        let (events, commands) = bridge.attach().unwrap();
        let me = control.clone();
        let attached = tokio::spawn(async move {
            let (mut reader, mut writer) = tokio::io::split(daemon);
            tokio::select! {
                _ = serve_attached(events, commands, &mut reader, &mut writer, Duration::from_secs(5)) => {}
                _ = me.serve(host, &ingress) => {}
                () = me.keep_in_step() => {}
            }
        });
        let hub = Hub {
            control,
            attached,
            cancel,
        };
        eventually("the relay's welcome", || hub.control.welcomed_relays() == 1).await;
        hub
    }
}

/// Posts a GitHub-signed delivery to the webhook's public address.
fn post(
    relay: &LiveRelay,
    route: &PublicWebhookRoute,
    delivery: &InboundWebhookRequest,
) -> JoinHandle<(u16, String)> {
    let mut head = format!(
        "POST /v1/hooks/{} HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\nContent-Length: {}\r\n",
        route.token,
        delivery.body.len()
    );
    for (name, value) in &delivery.headers {
        if !name.starts_with("x-goat-internal-") {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    head.push_str("\r\n");
    let (addr, body) = (relay.hooks, delivery.body.clone());
    tokio::spawn(async move {
        let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
        c.write_all(head.as_bytes()).await.unwrap();
        c.write_all(&body).await.unwrap();
        let mut text = String::new();
        c.read_to_string(&mut text).await.unwrap();
        let status = text.split(' ').nth(1).unwrap().parse().unwrap();
        (status, text)
    })
}

async fn registered(relay: &LiveRelay, hub: &Hub, world: &World) -> PublicWebhookRoute {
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
    panic!("the route never reached {}", relay.url);
}

fn pending(store: &GatewayStore) -> usize {
    store.pending_webhooks(64).unwrap().len()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sender_gets_200_only_after_the_commit_and_503_without_a_hub() {
    let world = World::new();
    let relay = relay(&world.source_dir).await;
    let id = PenIdentity::from_seeds([11; 32], [12; 32]).unwrap();
    let hub = Hub::start(&world.source_dir, &world.source_gateway, id, &relay).await;
    let route = registered(&relay, &hub, &world).await;

    // While something else holds SQLite's write lock the delivery can not commit, and its sender waits.
    let blocker = rusqlite::Connection::open(world.source_dir.join("gateway.sqlite")).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let sent = post(&relay, &route, &world.request("github-delivery-1"));
    tokio::time::sleep(Duration::from_millis(400)).await; // discipline-allow: test-fixed-sleep proves that no answer comes yet; the answer itself is awaited
    assert!(!sent.is_finished(), "answered before the commit");
    blocker.execute_batch("COMMIT").unwrap();
    let (status, text) = sent.await.unwrap();
    assert_eq!(status, 200, "{text}");
    assert_eq!(pending(&world.source_gateway), 1);
    let again = post(&relay, &route, &world.request("github-delivery-1"));
    assert_eq!(again.await.unwrap().0, 409);

    let mut forged = world.request("github-delivery-2");
    forged.body.push(b' ');
    assert_eq!(post(&relay, &route, &forged).await.unwrap().0, 401);

    // Given up: the relay forgets the address.
    world.source_gateway.close_public_route("hook").unwrap();
    for _ in 0..200 {
        let (status, _) = post(&relay, &route, &world.request("github-delivery-3"))
            .await
            .unwrap();
        if status == 404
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

    let route = registered(&relay, &hub, &world).await;
    hub.attached.abort();
    eventually("the host's detach", || hub.control.welcomed_relays() == 0).await;
    let (status, text) = post(&relay, &route, &world.request("github-delivery-4"))
        .await
        .unwrap();
    assert_eq!(status, 503, "{text}");
    assert!(
        text.contains("hub_offline") && text.contains("retry-after: 5"),
        "{text}"
    );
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
    let relay = relay(&world.source_dir).await;
    let id = |a, b| PenIdentity::from_seeds([a; 32], [b; 32]).unwrap();
    let source = Hub::start(&world.source_dir, &world.source_gateway, id(11, 12), &relay).await;
    let target = Hub::start(&world.target_dir, &world.target_gateway, id(21, 22), &relay).await;
    let route = registered(&relay, &source, &world).await;
    let mv = Move {
        world: &world,
        source,
        target,
    };

    // Given up after the bundle left: the relay's release decides, and the target can no longer bind.
    let bundle = step(|| mv.export("transfer-given-up")).await.unwrap();
    step(|| mv.stage(&bundle)).await.unwrap();
    let (status, text) = post(&relay, &route, &world.request("github-held"))
        .await
        .unwrap();
    assert!(status == 503 && text.contains("migrating"), "{text}");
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
    let back = post(&relay, &route, &world.request("github-back"))
        .await
        .unwrap();
    assert_eq!(back.0, 200, "{}", back.1);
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

    let after = post(&relay, &route, &world.request("github-after"))
        .await
        .unwrap();
    assert_eq!(after.0, 200, "{}", after.1);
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
