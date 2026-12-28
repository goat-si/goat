//! The public webhook listener against a real relay: a node's uplink carries deliveries, answers and route requests.

mod p3a_support;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::webhook::{
    self, Answer, Delivery, EdgeAck, Refusal, Registration, Request, ToNode, ToRelay,
};
use goat2_pen_proto::wire;
use goat2_pen_relay::Config;
use goat2_pen_relay::policy::EntitlementVerifier;
use goat2_pen_relay::policy::entitlement::{Entitlement, sign_entitlement};
use goat2_pen_relay::service::{Peer, RelayService};
use goat2_pen_relay::transport::Wiring;
use goat2_pen_relay::webhook_ingress::{OfflineConfig, WebhookListenerConfig};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use p3a_support::*;
use tokio::net::TcpListener;

const HOST: &str = "hooks.example.com";

struct Live {
    relay: RustRelay,
    hooks: Target,
    _dir: tempfile::TempDir,
}

/// A relay with a webhook listener that trusts one entitlement key, in observe mode: uplinks without an entitlement
/// connect too.
async fn live() -> Live {
    live_with(OfflineConfig::default()).await
}

async fn live_with(offline: OfflineConfig) -> Live {
    let dir = tempfile::tempdir().unwrap();
    let public = SigningKey::from_bytes(&[1; 32]).verifying_key().to_bytes();
    let webhook_ingress = Some(WebhookListenerConfig {
        store_deadline_ms: 2000,
        offline,
        ..WebhookListenerConfig::new(String::new(), HOST.into(), dir.path().join("routes.json"))
    });
    let config = Config {
        webhook_ingress,
        ..Config::default()
    };
    let wiring = Wiring {
        entitlements: Some(Arc::new(EntitlementVerifier {
            keys: HashMap::from([("k1".to_owned(), public.to_vec())]),
            ..EntitlementVerifier::default()
        })),
        ..Wiring::default()
    };
    let relay = start_rust(config, wiring).await;
    let service = relay.relay.webhook_listener().unwrap().unwrap().service;
    let ln = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", ln.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((io, remote)) = ln.accept().await {
            tokio::spawn(serve_one(Arc::clone(&service), io, remote));
        }
    });
    Live {
        relay,
        hooks: Target { url },
        _dir: dir,
    }
}

async fn serve_one(service: Arc<dyn RelayService>, io: tokio::net::TcpStream, remote: SocketAddr) {
    let answer = service_fn(move |req| {
        let done = service.serve(req, Peer { remote, tls: false });
        async move { Ok::<_, std::convert::Infallible>(done.await) }
    });
    let _ = http1::Builder::new()
        .serve_connection(TokioIo::new(io), answer)
        .await;
}

fn entitlement(account: &str, node_id: &str) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let ent = Entitlement {
        account_id: account.into(),
        jti: format!("jti-{account}"),
        node_id: node_id.into(),
        relay_allowed: true,
        issued_at: now - 10,
        expires_at: now + 3600,
        ..Entitlement::default()
    };
    sign_entitlement(&[1; 32], "k1", &ent).unwrap()
}

struct Hub {
    peer: WsPeer,
    node_id: String,
}

impl Hub {
    async fn connect(live: &Live, account: Option<&str>) -> Hub {
        Self::connect_as(live, account, &PenIdentity::generate().unwrap()).await
    }

    async fn connect_as(live: &Live, account: Option<&str>, id: &PenIdentity) -> Hub {
        let node_id = id.node_id();
        let bearer = account.map(|a| format!("Bearer {}", entitlement(a, &node_id)));
        let headers: Vec<_> = bearer
            .iter()
            .map(|b| ("authorization", b.as_str()))
            .collect();
        let t = &live.relay.target;
        let (mut peer, _, ack) = WsPeer::dial(t, &format!("/v1/node/{node_id}"), &headers).await;
        let challenge = peer.msg().await;
        peer.received
            .store(challenge.len() as u64, Ordering::SeqCst);
        // Every acknowledgement in these tests is sent by hand.
        let _ = ack.send(false);
        let msg = wire::challenge_message(&t.origin(), &node_id, &challenge);
        let mut answer = id.sign_pub().to_vec();
        answer.extend_from_slice(&id.sign_ed25519(&msg).unwrap());
        peer.send(&answer).await;
        while peer.text().await != webhook::CAP {}
        Hub { peer, node_id }
    }

    async fn say(&self, id: u32, message: ToRelay) {
        self.peer
            .send(&webhook::encode_frame(id, &message).unwrap())
            .await;
    }

    async fn hear(&mut self) -> (u32, ToNode) {
        let frame = self.peer.msg().await;
        webhook::decode_frame(&frame).expect("a webhook frame")
    }

    /// Acknowledges the uplink bytes received so far.
    async fn ack_bytes(&self) {
        let n = self.peer.received.load(Ordering::SeqCst);
        self.peer.send_text(&format!("a:{n}")).await;
    }

    async fn ready(&mut self) -> ToNode {
        self.say(0, ToRelay::Ready { ready: true }).await;
        self.hear().await.1
    }

    async fn ask(&mut self, id: u32, request: Request) -> Answer {
        self.say(id, ToRelay::Request { request }).await;
        match self.hear().await {
            (got, ToNode::Answer { answer }) if got == id => answer,
            other => panic!("unexpected answer {other:?}"),
        }
    }

    fn registration(&self, token: &str) -> Registration {
        Registration {
            account_id: "acct-1".into(),
            verified_custom_domain_host: None,
            normalized_host: HOST.into(),
            opaque_token: token.into(),
            webhook_id: "hook-1".into(),
            hub_node_id: self.node_id.clone(),
            hub_epoch: 1,
            max_body_bytes: webhook::MAX_UPLINK_BODY_BYTES,
            portable: true,
            hosted_relay_bearer_opt_in: false,
            offline_ttl_secs: 0,
        }
    }

    /// A kept delivery: its frame, its lasting id and itself.
    async fn kept(&mut self) -> (u32, String, Delivery) {
        match self.hear().await {
            (
                frame,
                ToNode::Deliver {
                    delivery,
                    relay_delivery_id: Some(id),
                },
            ) => (frame, id, delivery),
            other => panic!("unexpected frame {other:?}"),
        }
    }

    async fn delivery(&mut self) -> (u32, Delivery) {
        match self.hear().await {
            (id, ToNode::Deliver { delivery, .. }) => (id, delivery),
            other => panic!("unexpected frame {other:?}"),
        }
    }
}

fn token() -> String {
    format!("whpub_{}", "A".repeat(43))
}

/// Sends one webhook in the background.
fn post(live: &Live, body: Vec<u8>) -> tokio::task::JoinHandle<(u16, String, Option<String>)> {
    let head = format!(
        "POST /v1/hooks/{} HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        token(),
        body.len()
    );
    let addr = live.hooks.addr();
    tokio::spawn(async move {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
        c.write_all(head.as_bytes()).await.unwrap();
        c.write_all(&body).await.unwrap();
        let mut text = String::new();
        within("the listener's answer", c.read_to_string(&mut text))
            .await
            .unwrap();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        let retry = head
            .lines()
            .find_map(|l| l.strip_prefix("retry-after: "))
            .map(str::to_owned);
        (status, body.to_owned(), retry)
    })
}

async fn registered(live: &Live) -> Hub {
    let mut hub = Hub::connect(live, Some("acct-1")).await;
    assert_eq!(
        hub.ready().await,
        ToNode::Welcome {
            account_id: "acct-1".into(),
            public_host: HOST.into(),
            max_body_bytes: webhook::MAX_UPLINK_BODY_BYTES,
            offline: None,
        }
    );
    let registration = hub.registration(&token());
    let answer = hub.ask(1, Request::Register { registration }).await;
    assert_eq!(answer, Answer::Done);
    hub.ack_bytes().await;
    hub
}

fn stored() -> ToRelay {
    ToRelay::Ack {
        ack: EdgeAck::Stored,
        reason: None,
    }
}

#[tokio::test]
async fn a_delivery_is_200_only_after_the_hub_answers_and_the_next_waits_for_the_byte_ack() {
    let live = live().await;
    let mut hub = registered(&live).await;
    let first = post(&live, b"one".to_vec());
    let (first_id, delivery) = hub.delivery().await;
    assert_eq!(delivery.webhook_id, "hook-1");
    assert_eq!(delivery.path, "/v1/hooks/hook-1");
    let second = post(&live, b"two".to_vec());
    tokio::time::sleep(Duration::from_millis(100)).await; // discipline-allow: test-fixed-sleep proves that no answer comes yet; the answer itself is awaited
    assert!(!first.is_finished(), "no answer before the Hub's");
    assert!(hub.peer.msgs.try_recv().is_err(), "one frame at a time");
    hub.say(first_id, stored()).await;
    assert_eq!(first.await.unwrap().0, 200);
    // Small deliveries never reach the 64 KiB step, so the node acknowledges each one.
    hub.ack_bytes().await;
    let (second_id, _) = hub.delivery().await;
    assert_ne!(first_id, second_id);
    hub.say(second_id, stored()).await;
    assert_eq!(second.await.unwrap().0, 200);
}

#[tokio::test]
async fn a_silent_hub_is_504_and_a_lost_one_is_503() {
    let live = live().await;
    let mut hub = registered(&live).await;
    let silent = post(&live, b"{}".to_vec());
    let (late, _) = hub.delivery().await;
    hub.ack_bytes().await;
    let (status, body, _) = silent.await.unwrap();
    assert_eq!(status, 504);
    assert!(body.contains("hub_store_timeout"));
    // Its late answer reaches nobody, and the uplink stays.
    hub.say(late, stored()).await;
    let detached = post(&live, b"{}".to_vec());
    hub.delivery().await;
    hub.say(0, ToRelay::Ready { ready: false }).await;
    let (status, body, retry) = detached.await.unwrap();
    assert_eq!((status, retry.as_deref()), (503, Some("5")));
    assert!(body.contains("hub_offline"));
    // Attached again on the same uplink, then the uplink itself goes.
    hub.ack_bytes().await;
    hub.ready().await;
    hub.ack_bytes().await;
    let dropped = post(&live, b"{}".to_vec());
    hub.delivery().await;
    assert!(live.relay.relay.drop_uplink(&hub.node_id));
    assert_eq!(dropped.await.unwrap().0, 503);
    assert_eq!(post(&live, b"{}".to_vec()).await.unwrap().0, 503);
}

#[tokio::test]
async fn full_size_deliveries_leave_a_client_session_open() {
    let live = live().await;
    let mut hub = registered(&live).await;
    let mut client = client(&live.relay.target, &hub.node_id, true).await;
    let open = hub.peer.msg().await;
    assert_eq!(open[0], wire::FRAME_OPEN);
    let sid = u32::from_le_bytes(open[1..5].try_into().unwrap());
    let answer = |payload: &[u8]| {
        let mut b = vec![wire::FRAME_DATA];
        b.extend_from_slice(&sid.to_le_bytes());
        b.extend_from_slice(payload);
        b
    };
    hub.peer.send(&answer(b"hello")).await;
    client.msg().await;
    // The node acknowledges nothing: this session's own bytes nearly fill what one session may use.
    let chunk = vec![7; 64 << 10];
    for _ in 0..62 {
        client.send(&chunk).await;
        assert_eq!(hub.peer.msg().await.len(), wire::HEADER_LEN + chunk.len());
    }
    // One full-size delivery on top would pass the 4 MiB window if its bytes counted there.
    let body = vec![b'x'; webhook::MAX_UPLINK_BODY_BYTES as usize];
    let sent = post(&live, body.clone());
    let (id, delivery) = hub.delivery().await;
    assert!(delivery.body_b64.len() > body.len());
    client.send(&[7; 1000]).await;
    assert_eq!(hub.peer.msg().await.len(), wire::HEADER_LEN + 1000);
    hub.ack_bytes().await;
    hub.say(id, stored()).await;
    assert_eq!(sent.await.unwrap().0, 200);
    assert!(!client.has_ended() && !hub.peer.has_ended());
}

#[tokio::test]
async fn only_an_entitled_account_may_host_webhooks() {
    let live = live().await;
    let mut anonymous = Hub::connect(&live, None).await;
    assert_eq!(anonymous.ready().await, ToNode::NotEntitled);
    let registration = anonymous.registration(&token());
    assert_eq!(
        anonymous.ask(2, Request::Register { registration }).await,
        Answer::Refused {
            reason: Refusal::NotEntitled
        }
    );
    // A revoked entitlement stops an existing route at once.
    let mut hub = registered(&live).await;
    let relay = &live.relay.relay;
    relay.policy().revoke_account_entitlements_before(
        "acct-1",
        goat2_pen_relay::policy::gotime::GoTime::from_system(SystemTime::now()),
        goat2_pen_relay::policy::gotime::GoTime::from_system(
            SystemTime::now() + Duration::from_secs(600),
        ),
        &goat2_pen_relay::policy::NoSockets,
    );
    assert_eq!(post(&live, b"{}".to_vec()).await.unwrap().0, 503);
    assert!(hub.peer.msgs.try_recv().is_err());
}

#[tokio::test]
async fn a_malformed_or_oversized_frame_ends_the_uplink() {
    let live = live().await;
    for frame in [
        b"\x04\x01\x00\x00\x00{}".to_vec(),
        [&[4, 1, 0, 0, 0][..], &vec![b' '; 17 << 10][..]].concat(),
    ] {
        let mut hub = Hub::connect(&live, Some("acct-1")).await;
        hub.peer.send(&frame).await;
        within("the uplink's end", hub.peer.code()).await;
    }
}

#[tokio::test]
async fn a_relay_without_the_listener_never_speaks_of_webhooks() {
    let relay = start_rust(Config::default(), Wiring::default()).await;
    assert!(relay.relay.webhook_listener().unwrap().is_none());
    let mut n = node(&relay.target, NodeOpts::default()).await;
    // The first text an uplink gets is the answer to its own ping.
    n.wait_online().await;
    let ready = webhook::encode_frame(0, &ToRelay::Ready { ready: true }).unwrap();
    n.send(&ready).await;
    within("the uplink's end", n.code()).await;
}

/// The whole way over real sockets: kept while the Hub is away, delivered in order after it is back, once more with the
/// same id when the connection ended before the answer, and gone with the address.
#[tokio::test]
async fn deliveries_kept_for_an_offline_hub_arrive_in_order_after_it_reconnects() {
    let live = live_with(OfflineConfig {
        max_ttl_secs: 3600,
        ..OfflineConfig::default()
    })
    .await;
    let id = PenIdentity::generate().unwrap();
    let mut hub = Hub::connect_as(&live, Some("acct-1"), &id).await;
    // A host from before kept deliveries gets the welcome it knows.
    let ToNode::Welcome { offline: None, .. } = hub.ready().await else {
        panic!("a field an older host refuses");
    };
    hub.say(webhook::PROTOCOL_OFFLINE, ToRelay::Ready { ready: true })
        .await;
    let (_, ToNode::Welcome { offline, .. }) = hub.hear().await else {
        panic!("no welcome");
    };
    assert_eq!(offline.unwrap().max_ttl_secs, 3600);
    let mut registration = hub.registration(&token());
    registration.offline_ttl_secs = 7200;
    let register = Request::Register {
        registration: registration.clone(),
    };
    assert_eq!(hub.ask(1, register).await, Answer::Done);
    let node_id = hub.node_id.clone();
    assert!(live.relay.relay.drop_uplink(&node_id));

    for body in ["one", "two"] {
        let (status, body, _) = post(&live, body.into()).await.unwrap();
        assert_eq!((status, body.contains("buffered")), (200, true));
    }

    let offline = Request::Offline {
        webhook_id: "hook-1".into(),
    };
    let body_of = |d: &Delivery| {
        use base64::Engine as _;
        let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(&d.body_b64);
        String::from_utf8(raw.unwrap()).unwrap()
    };
    // The host is there and has not said that it knows kept deliveries: it gets none.
    let mut hub = Hub::connect_as(&live, Some("acct-1"), &id).await;
    hub.ready().await;
    let Answer::Offline {
        ttl_secs, items, ..
    } = hub.ask(2, offline.clone()).await
    else {
        panic!("no answer about the kept ones");
    };
    assert_eq!((ttl_secs, items), (3600, 2), "the relay's own limit counts");
    hub.say(webhook::PROTOCOL_OFFLINE, ToRelay::Ready { ready: true })
        .await;
    hub.hear().await;
    hub.ack_bytes().await;
    let (_, first, delivery) = hub.kept().await;
    assert_eq!(body_of(&delivery), "one");
    // Cut off before the answer.
    assert!(live.relay.relay.drop_uplink(&node_id));

    let mut hub = Hub::connect_as(&live, Some("acct-1"), &id).await;
    hub.say(webhook::PROTOCOL_OFFLINE, ToRelay::Ready { ready: true })
        .await;
    hub.hear().await;
    hub.ack_bytes().await;
    let (frame, again, delivery) = hub.kept().await;
    assert_eq!((again, body_of(&delivery)), (first.clone(), "one".into()));
    hub.ack_bytes().await;
    let ack = EdgeAck::Duplicate;
    hub.say(frame, ToRelay::Ack { ack, reason: None }).await;
    let (frame, second, delivery) = hub.kept().await;
    assert_ne!(second, first);
    assert_eq!(body_of(&delivery), "two");
    hub.ack_bytes().await;
    hub.say(frame, stored()).await;
    // Nothing is left, so the next one goes straight through.
    for id in 3.. {
        let answer = hub.ask(id, offline.clone()).await;
        hub.ack_bytes().await;
        if matches!(answer, Answer::Offline { items: 0, .. }) {
            break;
        }
    }
    let live_one = post(&live, b"three".to_vec());
    let (
        frame,
        ToNode::Deliver {
            relay_delivery_id, ..
        },
    ) = hub.hear().await
    else {
        panic!("no delivery");
    };
    assert_eq!(relay_delivery_id, None);
    hub.ack_bytes().await;
    hub.say(frame, stored()).await;
    assert_eq!(live_one.await.unwrap().1, r#"{"stored":true}"#);

    // Leaked: a new token in one step, and the old address is unknown.
    registration.opaque_token = format!("whpub_{}", "Z".repeat(43));
    registration.hub_epoch = 2;
    let rotate = Request::Rotate {
        registration,
        grace_secs: 0,
    };
    assert_eq!(hub.ask(9000, rotate).await, Answer::Done);
    assert_eq!(post(&live, b"leaked".to_vec()).await.unwrap().0, 404);
}
