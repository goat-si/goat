//! Op webhook.attach on a real daemon, its uplink on a served relay with a webhook listener.
#![cfg(unix)]

#[path = "../../goat2-pen-node/tests/p2c_support.rs"]
mod support;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use base64::Engine as _;
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::webhook::{
    Answer, BindUpdate, EdgeAck, HostCommand, HostEvent, LeaseRevoked, PROTOCOL_OFFLINE, Refusal,
    Registration, Request, ToNode, ToRelay, attach_len, encode_attach,
};
use goat2_pen_relay::serve::server::{EntitlementOptions, ServeOptions, TlsMode, listen, serve_on};
use goat2_pen_relay::webhook_ingress::{OfflineConfig, WebhookListenerConfig};
use goat2_pen_relay::{CoreRelayFactory, NoHooks};
use support::*;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::UnixStream;

const HOST: &str = "hooks.example.com";

async fn relay(state: &Path, signer: &Signer) -> (String, SocketAddr) {
    relay_with(state, signer, OfflineConfig::default()).await
}

async fn relay_with(state: &Path, signer: &Signer, offline: OfflineConfig) -> (String, SocketAddr) {
    let ln = listen("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", ln.local_addr().unwrap());
    let mut opts = ServeOptions::new("", TlsMode::Plain);
    opts.config.webhook_ingress = Some(WebhookListenerConfig {
        offline,
        ..WebhookListenerConfig::new("127.0.0.1:0".into(), HOST.into(), state.join("routes.json"))
    });
    let (keys, _) =
        goat2_pen_relay::serve::keys::read_entitlement_keys(&[signer.key_flag()], None).unwrap();
    opts.entitlement = Some(EntitlementOptions {
        keys,
        ..EntitlementOptions::default()
    });
    opts.getenv = Some(Arc::new(|_: &str| String::new()));
    let (tx, hooks) = tokio::sync::oneshot::channel();
    opts.webhook_ready = Some(Box::new(move |addr| tx.send(addr).unwrap()));
    tokio::spawn(async move {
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
    });
    (url, hooks.await.unwrap())
}

struct Host(BufReader<UnixStream>);

impl Host {
    async fn attach(sock: &Path) -> Host {
        let mut c = BufReader::new(UnixStream::connect(sock).await.unwrap());
        c.write_all(b"{\"op\":\"status\",\"continue\":true}\n{\"op\":\"webhook.attach\"}\n")
            .await
            .unwrap();
        let mut line = String::new();
        c.read_line(&mut line).await.unwrap();
        line.clear();
        c.read_line(&mut line).await.unwrap();
        assert_eq!(line, "{\"t\":\"webhook.attached\"}\n");
        Host(c)
    }

    /// A connection to nothing, in place of a host that left.
    async fn nowhere() -> Host {
        Host(BufReader::new(UnixStream::pair().unwrap().0))
    }

    async fn hello(&mut self) {
        let hello = encode_attach(&HostCommand::hello(PROTOCOL_OFFLINE)).unwrap();
        self.0.write_all(&hello).await.unwrap();
    }

    async fn next(&mut self) -> HostEvent {
        let read = async {
            let mut header = [0; 4];
            self.0.read_exact(&mut header).await.unwrap();
            let mut body = vec![0; attach_len(header).unwrap()];
            self.0.read_exact(&mut body).await.unwrap();
            serde_json::from_slice(&body).unwrap()
        };
        tokio::time::timeout(WAIT, read).await.expect("an event")
    }

    async fn message(&mut self) -> (u64, u32, ToNode) {
        loop {
            if let HostEvent::Message { link, id, message } = self.next().await {
                return (link, id, message);
            }
        }
    }

    async fn say(&mut self, link: u64, id: u32, message: ToRelay) {
        let bytes = encode_attach(&HostCommand { link, id, message }).unwrap();
        self.0.write_all(&bytes).await.unwrap();
    }
}

/// A daemon with its own identity on the relay, and the host attached to it.
struct Machine {
    host: Host,
    link: u64,
    id: PenIdentity,
    daemon: Running,
    _home: Scratch,
}

impl Machine {
    async fn start(url: &String, signer: &Signer) -> Machine {
        let home = scratch(std::slice::from_ref(url));
        let id = home.identity();
        let mut opts = link_options(None);
        let token = TestToken::default();
        *token.0.lock().unwrap() = signer.token(&id.node_id(), 3600);
        opts.entitlement = Some(Arc::new(token));
        let daemon = start(options(&home, false, &Logs::default()), &[&lane(opts)]).await;
        until("uplink up", || daemon.core.relays().uplink_state() == "up").await;
        let mut host = Host::attach(&home.sock()).await;
        let (link, _, welcome) = host.message().await;
        assert!(matches!(welcome, ToNode::Welcome { .. }), "{welcome:?}");
        Machine {
            host,
            link,
            id,
            daemon,
            _home: home,
        }
    }

    async fn ask(&mut self, request: Request) -> Answer {
        self.host
            .say(self.link, 9, ToRelay::Request { request })
            .await;
        match self.host.message().await {
            (_, 9, ToNode::Answer { answer }) => answer,
            other => panic!("unexpected message {other:?}"),
        }
    }

    fn sign(&self, message: &[u8]) -> String {
        let sig = self.id.sign_ed25519(message).unwrap();
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sig)
    }

    async fn hold_for(&mut self, target: &str) -> Answer {
        let mut proof = LeaseRevoked {
            hub_epoch: 1,
            node_id: self.id.node_id(),
            revoked_at_ms: 1,
            sig: String::new(),
        };
        proof.sig = self.sign(&proof.signing_bytes());
        self.ask(Request::Hold {
            webhook_id: "hook".into(),
            target_node_id: target.into(),
            proof,
        })
        .await
    }

    async fn bind(&mut self) -> Answer {
        let mut update = BindUpdate {
            webhook_id: "hook".into(),
            hub_epoch: 2,
            hub_node_id: self.id.node_id(),
            issued_at_ms: 2,
            sig: String::new(),
        };
        update.sig = self.sign(&update.signing_bytes());
        self.ask(Request::PublishBindUpdate { update }).await
    }

    /// Stores the next delivery and returns the epoch it was framed for.
    async fn store_next(&mut self) -> u64 {
        let (link, id, message) = self.host.message().await;
        let ToNode::Deliver { delivery, .. } = message else {
            panic!("unexpected message {message:?}");
        };
        let ack = EdgeAck::Stored;
        let done = ToRelay::Ack { ack, reason: None };
        self.host.say(link, id, done).await;
        delivery.hub_epoch
    }
}

async fn http(addr: SocketAddr, method: &str, path: &str) -> u16 {
    let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    );
    c.write_all(head.as_bytes()).await.unwrap();
    let mut text = String::new();
    c.read_to_string(&mut text).await.unwrap();
    text.split(' ').nth(1).unwrap().parse().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_host_attaches_and_answers_deliveries_until_it_leaves() {
    let state = tempfile::tempdir().unwrap();
    let signer = Signer::new();
    let (url, hooks) = relay(state.path(), &signer).await;
    let s = scratch(std::slice::from_ref(&url));
    let node_id = s.identity().node_id();
    let mut opts = link_options(None);
    let token = TestToken::default();
    *token.0.lock().unwrap() = signer.token(&node_id, 3600);
    opts.entitlement = Some(Arc::new(token));
    let d = start(options(&s, false, &Logs::default()), &[&lane(opts)]).await;
    until("uplink up", || d.core.relays().uplink_state() == "up").await;

    let mut host = Host::attach(&s.sock()).await;
    let second = call(&s.sock(), "{\"op\":\"webhook.attach\"}").await;
    assert!(second["error"].as_str().unwrap().contains("another host"));

    let (link, _, welcome) = host.message().await;
    assert!(matches!(welcome, ToNode::Welcome { .. }), "{welcome:?}");
    let path = format!("/v1/hooks/whpub_{}", "A".repeat(43));
    let registration = Registration {
        account_id: "acct-p2c".into(),
        verified_custom_domain_host: None,
        normalized_host: HOST.into(),
        opaque_token: path.rsplit('/').next().unwrap().into(),
        webhook_id: "hook".into(),
        hub_node_id: node_id,
        hub_epoch: 1,
        max_body_bytes: 1000,
        portable: false,
        hosted_relay_bearer_opt_in: false,
        offline_ttl_secs: 0,
    };
    let request = Request::Register { registration };
    host.say(link, 7, ToRelay::Request { request }).await;
    let answer = Answer::Done;
    assert_eq!(host.message().await, (link, 7, ToNode::Answer { answer }));

    // Small deliveries one after the other: the daemon acknowledges each one's bytes at once.
    for _ in 0..3 {
        let (to, path) = (hooks, path.clone());
        let sent = tokio::spawn(async move { http(to, "POST", &path).await });
        let (link, id, message) = host.message().await;
        assert!(matches!(message, ToNode::Deliver { .. }), "{message:?}");
        let ack = EdgeAck::Stored;
        host.say(link, id, ToRelay::Ack { ack, reason: None }).await;
        assert_eq!(sent.await.unwrap(), 200);
    }

    // The two listeners share no route.
    let relay_addr = url.trim_start_matches("http://").parse().unwrap();
    assert_eq!(http(relay_addr, "POST", &path).await, 404);
    for other in [
        "/v1/node/x",
        "/v1/client/x",
        "/v2/tunnel/x",
        "/v1/push/x",
        "/revocations/push",
    ] {
        assert_eq!(http(hooks, "POST", other).await, 404, "{other}");
    }

    drop(host);
    let mut status = 0;
    for _ in 0..100 {
        status = http(hooks, "POST", &path).await;
        if status == 503 {
            break;
        }
    }
    assert_eq!(status, 503);
    // The place is free again.
    let mut host = Host::attach(&s.sock()).await;
    assert!(matches!(host.message().await.2, ToNode::Welcome { .. }));
    d.stop().await;
}

/// A signed move between two real daemons through the served relay: a release beats the late bind, then the target binds
/// at the next epoch and the same address reaches it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_route_moves_between_two_daemons_and_keeps_its_address() {
    let state = tempfile::tempdir().unwrap();
    let signer = Signer::new();
    let (url, hooks) = relay(state.path(), &signer).await;
    let mut old = Machine::start(&url, &signer).await;
    let mut new = Machine::start(&url, &signer).await;
    let target = new.id.node_id();
    let path = format!("/v1/hooks/whpub_{}", "B".repeat(43));
    let registration = Registration {
        account_id: "acct-p2c".into(),
        verified_custom_domain_host: None,
        normalized_host: HOST.into(),
        opaque_token: path.rsplit('/').next().unwrap().into(),
        webhook_id: "hook".into(),
        hub_node_id: old.id.node_id(),
        hub_epoch: 1,
        max_body_bytes: 1000,
        portable: true,
        hosted_relay_bearer_opt_in: false,
        offline_ttl_secs: 0,
    };
    let register = Request::Register { registration };
    assert_eq!(old.ask(register).await, Answer::Done);

    assert_eq!(old.hold_for(&target).await, Answer::Done);
    assert_eq!(http(hooks, "POST", &path).await, 503, "held");
    let release = Request::Release {
        webhook_id: "hook".into(),
        hub_epoch: 1,
    };
    assert_eq!(old.ask(release.clone()).await, Answer::Done);
    let reason = Refusal::NotMigrating;
    assert_eq!(new.bind().await, Answer::Refused { reason });
    let (sent, epoch) = tokio::join!(http(hooks, "POST", &path), old.store_next());
    assert_eq!((sent, epoch), (200, 1));

    assert_eq!(old.hold_for(&target).await, Answer::Done);
    assert_eq!(new.bind().await, Answer::Done);
    let reason = Refusal::WrongNode;
    assert_eq!(old.ask(release).await, Answer::Refused { reason });
    let (sent, epoch) = tokio::join!(http(hooks, "POST", &path), new.store_next());
    assert_eq!((sent, epoch), (200, 2));
    old.daemon.stop().await;
    new.daemon.stop().await;
}

/// Through a real daemon and the served relay: a host that never says which version it speaks is told nothing new, and
/// what was kept while no host was attached reaches one that says it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deliveries_kept_without_a_host_reach_one_that_says_it_knows_them() {
    let state = tempfile::tempdir().unwrap();
    let signer = Signer::new();
    let offline = OfflineConfig {
        max_ttl_secs: 3600,
        ..OfflineConfig::default()
    };
    let (url, hooks) = relay_with(state.path(), &signer, offline).await;
    let mut machine = Machine::start(&url, &signer).await;
    let path = format!("/v1/hooks/whpub_{}", "C".repeat(43));
    machine.host.hello().await;
    let (link, _, welcome) = machine.host.message().await;
    assert!(
        matches!(&welcome, ToNode::Welcome { offline: Some(o), .. } if o.max_ttl_secs == 3600),
        "{welcome:?}"
    );
    let registration = Registration {
        account_id: "acct-p2c".into(),
        verified_custom_domain_host: None,
        normalized_host: HOST.into(),
        opaque_token: path.rsplit('/').next().unwrap().into(),
        webhook_id: "hook".into(),
        hub_node_id: machine.id.node_id(),
        hub_epoch: 1,
        max_body_bytes: 1000,
        portable: false,
        hosted_relay_bearer_opt_in: false,
        offline_ttl_secs: 3600,
    };
    let register = Request::Register { registration };
    assert_eq!(machine.ask(register).await, Answer::Done);

    let sock = machine._home.sock();
    let old = std::mem::replace(&mut machine.host, Host::nowhere().await);
    drop(old);
    // Kept once the relay learned that the host left. Before that it is a live delivery nobody answers.
    let kept = || {
        std::fs::read_dir(state.path().join("routes.json.offline"))
            .unwrap()
            .count()
    };
    while kept() < 2 {
        http(hooks, "POST", &path).await;
    }

    machine.host = Host::attach(&sock).await;
    let (_, _, welcome) = machine.host.message().await;
    assert!(
        matches!(welcome, ToNode::Welcome { offline: None, .. }),
        "an older host refuses a field it does not know: {welcome:?}"
    );
    machine.host.hello().await;
    let mut ids = Vec::new();
    while ids.len() < 2 {
        let (to, frame, message) = machine.host.message().await;
        assert!(to >= link);
        if let ToNode::Deliver {
            relay_delivery_id, ..
        } = message
        {
            ids.push(relay_delivery_id.expect("a kept one"));
            let ack = EdgeAck::Stored;
            let done = ToRelay::Ack { ack, reason: None };
            machine.host.say(to, frame, done).await;
        }
    }
    assert_ne!(ids[0], ids[1]);
    until("both settled", || kept() == 0).await;
    machine.daemon.stop().await;
}
