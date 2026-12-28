//! B-02 relay edge tests: isolation, tenancy, hygiene, caps, 200/409/503/504 separation, fencing.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use base64::Engine as _;
use bytes::Bytes;
use ed25519_dalek::{Signer as _, SigningKey};
use futures_util::future::BoxFuture;
use http_body_util::{BodyExt as _, Full, StreamBody};
use hyper::body::Frame;
use hyper::{Request, StatusCode};

use super::*;
use crate::clock::Clock;
use crate::service::{Body, Peer};

pub(super) const HOST: &str = "hooks.example.com";
pub(super) const ID: &str = "scheduled-task:hook";
const FIXTURE: &str = include_str!("../../../goat2-contracts/src/public_webhook_v1.json");

pub(super) fn token(c: char) -> String {
    format!("whpub_{}", c.to_string().repeat(43))
}

struct FixedClock;
impl Clock for FixedClock {
    fn now(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_millis(1_766_000_000_000)
    }
}

fn key(b: u8) -> SigningKey {
    SigningKey::from_bytes(&[b; 32])
}

pub(super) fn caller(node: &str, account: &str, b: u8) -> Caller {
    Caller {
        node_id: node.into(),
        account_id: account.into(),
        sign_pub: key(b).verifying_key().to_bytes(),
    }
}

/// node-a of acct-1, the Hub of every registration below.
pub(super) fn hub() -> Caller {
    caller("node-a", "acct-1", 1)
}

pub(super) fn proof(b: u8, node: &str, epoch: u64) -> LeaseRevoked {
    let mut p = LeaseRevoked {
        hub_epoch: epoch,
        node_id: node.into(),
        revoked_at_ms: 5,
        sig: String::new(),
    };
    p.sig = sign(&key(b), &p.signing_bytes());
    p
}

pub(super) fn update(b: u8, node: &str, epoch: u64) -> BindUpdate {
    let mut u = BindUpdate {
        webhook_id: ID.into(),
        hub_epoch: epoch,
        hub_node_id: node.into(),
        issued_at_ms: 10,
        sig: String::new(),
    };
    u.sig = sign(&key(b), &u.signing_bytes());
    u
}

#[derive(Clone, Copy)]
enum Behaviour {
    Ack(EdgeAck),
    Slow(Duration),
    Closed,
}

struct FakeUplink {
    online: bool,
    behaviour: Behaviour,
    seen: Mutex<Vec<Delivery>>,
}

impl FakeUplink {
    fn new(online: bool, behaviour: Behaviour) -> Arc<Self> {
        Arc::new(Self {
            online,
            behaviour,
            seen: Mutex::new(Vec::new()),
        })
    }
}

impl HubUplink for FakeUplink {
    fn state(&self, _: &Route) -> UplinkState {
        if self.online {
            UplinkState::Online
        } else {
            UplinkState::Offline
        }
    }
    fn takes_kept(&self, _: &Route) -> bool {
        false
    }
    fn store(
        &self,
        _: Arc<Route>,
        delivery: Delivery,
        _: Option<String>,
    ) -> BoxFuture<'static, Result<HubReply, UplinkClosed>> {
        self.seen.lock().unwrap().push(delivery);
        let behaviour = self.behaviour;
        Box::pin(async move {
            match behaviour {
                Behaviour::Ack(ack) => Ok(ack.into()),
                Behaviour::Slow(d) => {
                    tokio::time::sleep(d).await;
                    Ok(EdgeAck::Stored.into())
                }
                Behaviour::Closed => Err(UplinkClosed),
            }
        })
    }
}

pub(super) fn registration(tok: &str) -> Registration {
    Registration {
        account_id: "acct-1".into(),
        verified_custom_domain_host: Some(HOST.into()),
        normalized_host: HOST.into(),
        opaque_token: tok.into(),
        webhook_id: "scheduled-task:hook".into(),
        hub_node_id: "node-a".into(),
        hub_epoch: 7,
        max_body_bytes: 64,
        portable: false,
        hosted_relay_bearer_opt_in: false,
        offline_ttl_secs: 0,
    }
}

fn edge(uplink: Arc<FakeUplink>, reg: Registration) -> WebhookIngress {
    let table = RouteTable::in_memory();
    table.register(&hub(), &reg, HOST).unwrap();
    WebhookIngress::new(
        table,
        uplink,
        Arc::new(FixedClock),
        IngressSettings::default(),
    )
}

pub(super) fn peer() -> Peer {
    Peer {
        remote: "198.51.100.7:40000".parse::<SocketAddr>().unwrap(),
        tls: true,
    }
}

fn post(path: &str, host: &str, body: &'static [u8]) -> hyper::http::request::Builder {
    let _ = body;
    Request::post(path).header("host", host)
}

async fn send(
    edge: &WebhookIngress,
    req: Request<Full<Bytes>>,
) -> (StatusCode, Option<String>, String) {
    let resp = edge.handle(req, peer()).await;
    read(resp).await
}

pub(super) async fn read(resp: hyper::Response<Body>) -> (StatusCode, Option<String>, String) {
    let status = resp.status();
    let retry = resp
        .headers()
        .get("retry-after")
        .map(|v| v.to_str().unwrap().to_owned());
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    (status, retry, String::from_utf8(body.to_vec()).unwrap())
}

fn full(b: &'static [u8]) -> Full<Bytes> {
    Full::new(Bytes::from_static(b))
}

#[tokio::test]
async fn healthz_and_nothing_else_is_routed() {
    let tok = token('A');
    let e = edge(
        FakeUplink::new(true, Behaviour::Ack(EdgeAck::Stored)),
        registration(&tok),
    );
    let (s, _, b) = send(&e, Request::get("/healthz").body(full(b"")).unwrap()).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b, HEALTHZ_BODY);
    assert_eq!(b, r#"{"service":"goat2-webhook-ingress","ready":true}"#);
    for path in [
        "/api/gateway/webhooks",
        "/api/gateway/shares",
        "/s/sometoken",
        "/v1/node",
        "/v1/client",
        "/v2/tunnel",
        "/v1/account-room",
        "/admin/stats",
        "/v1/hooks",
        "/v1/hooks/",
        "/v1/hooks/whpub_short",
        "/v1/bots/b1/messages",
    ] {
        let (s, _, _) = send(
            &e,
            Request::post(path)
                .header("host", HOST)
                .body(full(b"{}"))
                .unwrap(),
        )
        .await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{path}");
    }
    let (s, _, _) = send(
        &e,
        Request::get(format!("/v1/hooks/{tok}"))
            .header("host", HOST)
            .body(full(b""))
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::METHOD_NOT_ALLOWED);
    // An unregistered well-formed token is a 404 too.
    let (s, _, _) = send(
        &e,
        post(&format!("/v1/hooks/{}", token('B')), HOST, b"")
            .body(full(b"{}"))
            .unwrap(),
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn stored_forwards_verified_peer_and_never_the_token() {
    let tok = token('A');
    let up = FakeUplink::new(true, Behaviour::Ack(EdgeAck::Stored));
    let e = edge(up.clone(), registration(&tok));
    let req = Request::post(format!("/v1/hooks/{tok}?x=1"))
        .header("host", "Hooks.Example.com:443")
        .header("content-type", "application/json")
        .header("x-hub-signature-256", "sha256=00")
        .header("x-forwarded-for", "10.9.9.9")
        .header("authorization", "Bearer canary-bearer")
        .body(full(br#"{"a":1}"#))
        .unwrap();
    let (s, retry, body) = send(&e, req).await;
    assert_eq!((s, retry), (StatusCode::OK, None));
    assert_eq!(body, r#"{"stored":true}"#);
    let seen = up.seen.lock().unwrap();
    let d = &seen[0];
    assert_eq!(d.peer_ip, "198.51.100.7");
    assert_eq!(d.hub_epoch, 7);
    assert_eq!(d.webhook_id, "scheduled-task:hook");
    assert_eq!(d.path, "/v1/hooks/scheduled-task:hook");
    assert_eq!(d.query, "x=1");
    assert!(!d.path.contains(&tok));
    assert!(!d.headers.contains_key("x-forwarded-for"));
    assert!(
        !d.headers.contains_key("authorization"),
        "bearer dropped without opt-in"
    );
    assert!(!d.headers.contains_key("host"));
    assert_eq!(d.headers["x-hub-signature-256"], "sha256=00");
    assert_eq!(
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(&d.body_b64)
            .unwrap(),
        br#"{"a":1}"#
    );
    assert!(
        !format!("{d:?}").contains("sha256=00"),
        "Debug hides header values"
    );
}

#[tokio::test]
async fn bearer_is_forwarded_only_on_opt_in() {
    let tok = token('A');
    let up = FakeUplink::new(true, Behaviour::Ack(EdgeAck::Stored));
    let mut reg = registration(&tok);
    reg.hosted_relay_bearer_opt_in = true;
    let e = edge(up.clone(), reg);
    let req = post(&format!("/v1/hooks/{tok}"), HOST, b"")
        .header("authorization", "Bearer x")
        .body(full(b"{}"))
        .unwrap();
    assert_eq!(send(&e, req).await.0, StatusCode::OK);
    assert_eq!(
        up.seen.lock().unwrap()[0].headers["authorization"],
        "Bearer x"
    );
}

#[tokio::test]
async fn cross_tenant_host_is_404() {
    let tok = token('A');
    let up = FakeUplink::new(true, Behaviour::Ack(EdgeAck::Stored));
    let e = edge(up.clone(), registration(&tok));
    for host in ["other.example.com", "hooks.example.com:8443", "10.0.0.1"] {
        let (s, _, _) = send(
            &e,
            post(&format!("/v1/hooks/{tok}"), host, b"")
                .body(full(b"{}"))
                .unwrap(),
        )
        .await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{host}");
    }
    let missing = Request::post(format!("/v1/hooks/{tok}"))
        .body(full(b"{}"))
        .unwrap();
    assert_eq!(send(&e, missing).await.0, StatusCode::NOT_FOUND);
    assert!(up.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn header_hygiene_matches_host_ingress() {
    let tok = token('A');
    let up = FakeUplink::new(true, Behaviour::Ack(EdgeAck::Stored));
    let e = edge(up.clone(), registration(&tok));
    let p = format!("/v1/hooks/{tok}");
    let internal = post(&p, HOST, b"")
        .header("x-goat-internal-path", "/x")
        .body(full(b"{}"))
        .unwrap();
    assert_eq!(send(&e, internal).await.0, StatusCode::BAD_REQUEST);
    let non_ascii = post(&p, HOST, b"")
        .header(
            "x-note",
            hyper::header::HeaderValue::from_bytes(&[0xC3, 0xA9]).unwrap(),
        )
        .body(full(b"{}"))
        .unwrap();
    assert_eq!(send(&e, non_ascii).await.0, StatusCode::BAD_REQUEST);
    let dup = post(&p, HOST, b"")
        .header("x-sig", "a")
        .header("x-sig", "b")
        .body(full(b"{}"))
        .unwrap();
    assert_eq!(send(&e, dup).await.0, StatusCode::BAD_REQUEST);
    let dup_host = Request::post(&p)
        .header("host", HOST)
        .header("host", HOST)
        .body(full(b"{}"))
        .unwrap();
    assert_eq!(send(&e, dup_host).await.0, StatusCode::BAD_REQUEST);
    assert!(up.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn body_cap_on_content_length_and_while_streaming() {
    let tok = token('A');
    let up = FakeUplink::new(true, Behaviour::Ack(EdgeAck::Stored));
    let e = edge(up.clone(), registration(&tok));
    let p = format!("/v1/hooks/{tok}");
    let declared = post(&p, HOST, b"")
        .header("content-length", "65")
        .body(full(b""))
        .unwrap();
    let (s, _, body) = send(&e, declared).await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(body.contains("payload_too_large"));
    // No Content-Length: 80 bytes in 8 chunks over a 64-byte cap.
    let chunks: Vec<Result<Frame<Bytes>, Infallible>> = (0..8)
        .map(|_| Ok(Frame::data(Bytes::from_static(b"0123456789"))))
        .collect();
    let streamed = Request::post(&p)
        .header("host", HOST)
        .body(StreamBody::new(futures_util::stream::iter(chunks)))
        .unwrap();
    let (s, _, _) = read(e.handle(streamed, peer()).await).await;
    assert_eq!(s, StatusCode::PAYLOAD_TOO_LARGE);
    let bad_len = post(&p, HOST, b"")
        .header("content-length", "lots")
        .body(full(b""))
        .unwrap();
    assert_eq!(send(&e, bad_len).await.0, StatusCode::BAD_REQUEST);
    assert!(up.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn offline_pinned_offline_and_migrating_are_503_with_retry_after() {
    let tok = token('A');
    let p = format!("/v1/hooks/{tok}");
    let pinned = edge(
        FakeUplink::new(false, Behaviour::Ack(EdgeAck::Stored)),
        registration(&tok),
    );
    let (s, retry, body) = send(&pinned, post(&p, HOST, b"").body(full(b"{}")).unwrap()).await;
    assert_eq!(
        (s, retry.as_deref()),
        (StatusCode::SERVICE_UNAVAILABLE, Some("5"))
    );
    assert_eq!(
        body,
        r#"{"error":"hub_webhook_pinned_offline","retryable":true}"#
    );

    let mut portable = registration(&tok);
    portable.portable = true;
    let e = edge(
        FakeUplink::new(false, Behaviour::Ack(EdgeAck::Stored)),
        portable,
    );
    let (s, retry, body) = send(&e, post(&p, HOST, b"").body(full(b"{}")).unwrap()).await;
    assert_eq!(
        (s, retry.as_deref()),
        (StatusCode::SERVICE_UNAVAILABLE, Some("5"))
    );
    assert!(body.contains("\"hub_offline\""));

    let mut moving = registration(&tok);
    moving.portable = true;
    let e = edge(
        FakeUplink::new(true, Behaviour::Ack(EdgeAck::Stored)),
        moving,
    );
    e.table()
        .hold(&hub(), ID, "node-b", &proof(1, "node-a", 7))
        .unwrap();
    let (s, retry, body) = send(&e, post(&p, HOST, b"").body(full(b"{}")).unwrap()).await;
    assert_eq!(
        (s, retry.as_deref()),
        (StatusCode::SERVICE_UNAVAILABLE, Some("5"))
    );
    assert!(body.contains("\"migrating\""));

    // The uplink dropping mid-store is offline (503), not a timeout.
    let e = edge(FakeUplink::new(true, Behaviour::Closed), registration(&tok));
    let (s, retry, _) = send(&e, post(&p, HOST, b"").body(full(b"{}")).unwrap()).await;
    assert_eq!(
        (s, retry.as_deref()),
        (StatusCode::SERVICE_UNAVAILABLE, Some("5"))
    );
}

#[tokio::test(start_paused = true)]
async fn live_uplink_past_store_deadline_is_504() {
    let tok = token('A');
    let p = format!("/v1/hooks/{tok}");
    let e = edge(
        FakeUplink::new(true, Behaviour::Slow(Duration::from_millis(5_001))),
        registration(&tok),
    );
    let (s, retry, body) = send(&e, post(&p, HOST, b"").body(full(b"{}")).unwrap()).await;
    assert_eq!((s, retry), (StatusCode::GATEWAY_TIMEOUT, None));
    assert_eq!(body, r#"{"error":"hub_store_timeout","retryable":true}"#);
    // Just inside the deadline the commit is a 200.
    let e = edge(
        FakeUplink::new(true, Behaviour::Slow(Duration::from_millis(4_999))),
        registration(&tok),
    );
    assert_eq!(
        send(&e, post(&p, HOST, b"").body(full(b"{}")).unwrap())
            .await
            .0,
        StatusCode::OK
    );
}

#[test]
fn store_deadline_setting_is_bounded() {
    assert_eq!(
        IngressSettings::default().store_deadline,
        Duration::from_millis(5_000)
    );
    assert!(IngressSettings::with_store_deadline_ms(2_000).is_ok());
    assert!(IngressSettings::with_store_deadline_ms(10_000).is_ok());
    assert!(IngressSettings::with_store_deadline_ms(1_999).is_err());
    assert!(IngressSettings::with_store_deadline_ms(10_001).is_err());
}

#[tokio::test]
async fn hub_acks_pass_through() {
    let tok = token('A');
    let p = format!("/v1/hooks/{tok}");
    for (ack, code) in [
        (EdgeAck::Duplicate, 409),
        (EdgeAck::Rejected(401), 401),
        (EdgeAck::Rejected(404), 404),
        (EdgeAck::Rejected(429), 429),
        (EdgeAck::Rejected(503), 503),
        // A status a Hub has no reason to send never reaches the sender.
        (EdgeAck::Rejected(302), 503),
    ] {
        let e = edge(
            FakeUplink::new(true, Behaviour::Ack(ack)),
            registration(&tok),
        );
        let (s, retry, _) = send(&e, post(&p, HOST, b"").body(full(b"{}")).unwrap()).await;
        assert_eq!(s.as_u16(), code);
        assert_eq!(retry.is_some(), code == 503);
    }
    // Optional URL secret segment routes; a malformed one does not.
    let up = FakeUplink::new(true, Behaviour::Ack(EdgeAck::Stored));
    let e = edge(up.clone(), registration(&tok));
    let with_secret = format!("{p}/abcdefghijklmnop-1");
    assert_eq!(
        send(&e, post(&with_secret, HOST, b"").body(full(b"{}")).unwrap())
            .await
            .0,
        StatusCode::OK
    );
    let first = up.seen.lock().unwrap()[0].clone();
    assert_eq!(first.url_secret.as_deref(), Some("abcdefghijklmnop-1"));
    assert!(!first.path.contains("abcdefghijklmnop"));
    assert_eq!(
        send(
            &e,
            post(&format!("{p}/short"), HOST, b"")
                .body(full(b"{}"))
                .unwrap()
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(
            &e,
            post(&format!("{p}/abcdefghijklmnop/x"), HOST, b"")
                .body(full(b"{}"))
                .unwrap()
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
}

fn sign(key: &SigningKey, msg: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(key.sign(msg).to_bytes())
}

/// A hold that lands while the body is still streaming in stops the delivery: 503, nothing framed to the Hub.
#[tokio::test]
async fn hold_during_body_read_is_503_and_never_stored() {
    let tok = token('A');
    let up = FakeUplink::new(true, Behaviour::Ack(EdgeAck::Stored));
    let mut moving = registration(&tok);
    moving.portable = true;
    let e = edge(up.clone(), moving);
    let table = e.table().clone();
    let chunk = futures_util::stream::once(async move {
        table
            .hold(&hub(), ID, "node-b", &proof(1, "node-a", 7))
            .unwrap();
        Ok::<_, Infallible>(Frame::data(Bytes::from_static(b"{}")))
    });
    let req = Request::post(format!("/v1/hooks/{tok}"))
        .header("host", HOST)
        .body(StreamBody::new(chunk))
        .unwrap();
    let (s, retry, body) = read(e.handle(req, peer()).await).await;
    assert_eq!(
        (s, retry.as_deref()),
        (StatusCode::SERVICE_UNAVAILABLE, Some("5"))
    );
    assert!(body.contains("\"migrating\""));
    assert!(up.seen.lock().unwrap().is_empty());
}

#[test]
fn wire_mirror_matches_the_contracts_fixture() {
    let v: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
    let reg: Registration = serde_json::from_value(v["registration"].clone()).unwrap();
    reg.validate().unwrap();
    assert_eq!(serde_json::to_value(&reg).unwrap(), v["registration"]);
    let d: Delivery = serde_json::from_value(v["delivery"].clone()).unwrap();
    assert_eq!(serde_json::to_value(&d).unwrap(), v["delivery"]);
    let acks: Vec<EdgeAck> = serde_json::from_value(v["acks"].clone()).unwrap();
    assert_eq!(
        acks,
        vec![
            EdgeAck::Stored,
            EdgeAck::Duplicate,
            EdgeAck::Rejected(401),
            EdgeAck::HubOffline,
            EdgeAck::HubStoreTimeout
        ]
    );
    assert_eq!(serde_json::to_value(&acks).unwrap(), v["acks"]);
    assert!(is_valid_token(&reg.opaque_token));
    assert_eq!(reg.opaque_token.len(), TOKEN_LEN);
}

#[tokio::test]
async fn load_past_a_limit_is_a_retryable_503() {
    let tok = token('A');
    let p = format!("/v1/hooks/{tok}");
    let limits = |in_flight, in_flight_per_source, body_memory| IngressLimits {
        in_flight,
        in_flight_per_source,
        body_memory,
    };
    // One request waits for its Hub; the next one of the same source, and then of any source, is refused.
    for (limits, second_peer) in [
        (limits(8, 1, 1 << 20), "198.51.100.7:1"),
        (limits(1, 8, 1 << 20), "203.0.113.9:1"),
    ] {
        let up = FakeUplink::new(true, Behaviour::Slow(Duration::from_secs(60)));
        let e = Arc::new(edge(up.clone(), registration(&tok)).with_limits(limits));
        let (first, path) = (Arc::clone(&e), p.clone());
        let first = tokio::spawn(async move {
            let req = post(&path, HOST, b"").body(full(b"{}")).unwrap();
            first.handle(req, peer()).await.status()
        });
        while up.seen.lock().unwrap().is_empty() {
            tokio::task::yield_now().await;
        }
        let from = Peer {
            remote: second_peer.parse().unwrap(),
            tls: true,
        };
        let req = || post(&p, HOST, b"").body(full(b"{}")).unwrap();
        let (s, retry, body) = read(e.handle(req(), from).await).await;
        assert_eq!((s.as_u16(), retry.as_deref()), (503, Some("5")));
        assert!(body.contains("relay_busy"));
        // Its place is free again once the first ends.
        first.abort();
        let _ = first.await;
        let after = tokio::time::timeout(Duration::from_millis(50), e.handle(req(), from)).await;
        assert!(after.is_err(), "admitted, and waiting for the Hub");
    }
    let up = FakeUplink::new(true, Behaviour::Ack(EdgeAck::Stored));
    let e = edge(up.clone(), registration(&tok)).with_limits(limits(8, 8, 0));
    let (s, _, _) = send(&e, post(&p, HOST, b"").body(full(b"{}")).unwrap()).await;
    assert_eq!(s.as_u16(), 503);
    assert!(up.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn only_a_trusted_proxy_may_name_the_sender() {
    let tok = token('A');
    let up = FakeUplink::new(true, Behaviour::Ack(EdgeAck::Stored));
    let e = edge(up.clone(), registration(&tok)).with_proxies(crate::policy::PolicyConfig {
        trust_proxy_cidrs: vec!["127.0.0.0/8".parse().unwrap()],
        ..Default::default()
    });
    for (remote, seen) in [
        ("127.0.0.1:9", "203.0.113.5"),
        ("198.51.100.7:9", "198.51.100.7"),
    ] {
        let req = post(&format!("/v1/hooks/{tok}"), HOST, b"")
            .header("x-forwarded-for", "10.0.0.1, 203.0.113.5")
            .body(full(b"{}"))
            .unwrap();
        let from = Peer {
            remote: remote.parse().unwrap(),
            tls: false,
        };
        assert_eq!(e.handle(req, from).await.status(), StatusCode::OK);
        assert_eq!(up.seen.lock().unwrap().last().unwrap().peer_ip, seen);
    }
}

mod routes {
    use super::*;

    fn portable(epoch: u64) -> Registration {
        Registration {
            portable: true,
            hub_epoch: epoch,
            ..registration(&token('A'))
        }
    }

    fn view(epoch: u64, node: &str, migrating: bool) -> Option<BindingView> {
        Some(BindingView {
            hub_epoch: epoch,
            hub_node_id: node.into(),
            migrating,
        })
    }

    #[test]
    fn registration_is_fenced_by_caller_epoch_and_token() {
        let t = RouteTable::in_memory();
        let reg = registration(&token('A'));
        t.register(&hub(), &reg, HOST).unwrap();
        // The same record again: a Hub that reconnected.
        t.register(&hub(), &reg, HOST).unwrap();
        let try_with = |change: &dyn Fn(&mut Registration)| {
            let mut next = reg.clone();
            change(&mut next);
            t.register(&hub(), &next, HOST)
        };
        assert_eq!(
            try_with(&|r| r.max_body_bytes = 65),
            Err(Refusal::StaleEpoch)
        );
        assert_eq!(try_with(&|r| r.hub_epoch = 6), Err(Refusal::StaleEpoch));
        assert_eq!(
            try_with(&|r| r.webhook_id = "other".into()),
            Err(Refusal::TokenInUse)
        );
        assert_eq!(
            try_with(&|r| r.account_id = "acct-2".into()),
            Err(Refusal::WrongAccount)
        );
        assert_eq!(
            try_with(&|r| r.hub_node_id = "node-b".into()),
            Err(Refusal::WrongNode)
        );
        assert_eq!(
            try_with(&|r| r.max_body_bytes = 640 * 1024 + 1),
            Err(Refusal::BodyCap)
        );
        assert_eq!(
            try_with(&|r| {
                r.verified_custom_domain_host = None;
                r.normalized_host = "evil.example.org".into();
            }),
            Err(Refusal::Invalid)
        );
        // Another node of the account can not take the route by registering it.
        let mut taken = reg.clone();
        taken.hub_node_id = "node-b".into();
        taken.hub_epoch = 9;
        assert_eq!(
            t.register(&caller("node-b", "acct-1", 2), &taken, HOST),
            Err(Refusal::WrongNode)
        );
        // A rotated token at a higher epoch: the old one stops at once.
        let mut rotated = registration(&token('E'));
        rotated.hub_epoch = 8;
        t.register(&hub(), &rotated, HOST).unwrap();
        assert!(t.lookup(&token('A'), 0).is_none());
        assert_eq!(t.lookup(&token('E'), 0).unwrap().hub_epoch, 8);
    }

    #[test]
    fn an_account_can_not_touch_or_squat_another_accounts_route() {
        let t = RouteTable::in_memory();
        t.register(&hub(), &portable(7), HOST).unwrap();
        // Same node name and key, other account.
        let foreign = caller("node-a", "acct-2", 1);
        assert_eq!(t.binding(&foreign, ID), None);
        let refused = Err(Refusal::WrongNode);
        assert_eq!(
            t.hold(&foreign, ID, "node-b", &proof(1, "node-a", 7)),
            refused
        );
        assert_eq!(t.release(&foreign, ID, 7), refused);
        assert_eq!(t.revoke(&foreign, ID, 7), refused);
        // The same webhook id is free in the other account.
        let mut own = registration(&token('B'));
        own.account_id = "acct-2".into();
        t.register(&foreign, &own, HOST).unwrap();
        assert_eq!(t.binding(&hub(), ID), view(7, "node-a", false));
        // A target of another account can not bind a held route.
        t.hold(&hub(), ID, "node-b", &proof(1, "node-a", 7))
            .unwrap();
        let thief = caller("node-b", "acct-3", 2);
        assert_eq!(
            t.publish_bind_update(&thief, &update(2, "node-b", 8)),
            refused
        );
    }

    #[test]
    fn a_move_binds_only_its_target_at_the_next_epoch() {
        let t = RouteTable::in_memory();
        t.register(&hub(), &portable(7), HOST).unwrap();
        let target = caller("node-b", "acct-1", 2);
        let bind = |c: &Caller, u: &BindUpdate| t.publish_bind_update(c, u);
        assert_eq!(
            bind(&target, &update(2, "node-b", 8)),
            Err(Refusal::NotMigrating)
        );
        // A proof signed by another key, or for another epoch.
        let hold = |p: &LeaseRevoked| t.hold(&hub(), ID, "node-b", p);
        assert_eq!(hold(&proof(2, "node-a", 7)), Err(Refusal::BadSignature));
        assert_eq!(hold(&proof(1, "node-a", 6)), Err(Refusal::StaleEpoch));
        hold(&proof(1, "node-a", 7)).unwrap();
        hold(&proof(1, "node-a", 7)).unwrap();
        assert_eq!(t.binding(&hub(), ID), view(7, "node-a", true));
        assert_eq!(
            t.hold(&hub(), ID, "node-c", &proof(1, "node-a", 7)),
            Err(Refusal::Migrating)
        );
        // Held: neither a new registration nor a revocation gets through.
        assert_eq!(
            t.register(&hub(), &portable(8), HOST),
            Err(Refusal::Migrating)
        );
        assert_eq!(t.revoke(&hub(), ID, 7), Err(Refusal::Migrating));
        let other = caller("node-c", "acct-1", 3);
        assert_eq!(
            bind(&other, &update(3, "node-c", 8)),
            Err(Refusal::WrongNode)
        );
        assert_eq!(
            bind(&target, &update(2, "node-b", 9)),
            Err(Refusal::StaleEpoch)
        );
        assert_eq!(
            bind(&target, &update(1, "node-b", 8)),
            Err(Refusal::BadSignature)
        );
        bind(&target, &update(2, "node-b", 8)).unwrap();
        // The answer was lost and the target asks again.
        bind(&target, &update(2, "node-b", 8)).unwrap();
        assert_eq!(t.binding(&hub(), ID), view(8, "node-b", false));
        assert_eq!(t.release(&hub(), ID, 7), Err(Refusal::WrongNode));
    }

    #[test]
    fn a_released_hold_refuses_the_late_bind_and_a_pinned_route_never_moves() {
        let t = RouteTable::in_memory();
        t.register(&hub(), &portable(7), HOST).unwrap();
        t.hold(&hub(), ID, "node-b", &proof(1, "node-a", 7))
            .unwrap();
        t.release(&hub(), ID, 7).unwrap();
        t.release(&hub(), ID, 7).unwrap();
        assert_eq!(t.binding(&hub(), ID), view(7, "node-a", false));
        assert_eq!(
            t.publish_bind_update(&caller("node-b", "acct-1", 2), &update(2, "node-b", 8)),
            Err(Refusal::NotMigrating)
        );
        t.revoke(&hub(), ID, 7).unwrap();
        assert!(t.lookup(&token('A'), 0).is_none());

        t.register(&hub(), &registration(&token('A')), HOST)
            .unwrap();
        assert_eq!(
            t.hold(&hub(), ID, "node-b", &proof(1, "node-a", 7)),
            Err(Refusal::WrongNode)
        );
    }

    #[test]
    fn routes_survive_a_restart_and_the_file_holds_no_token() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("webhooks.json");
        let t = RouteTable::open(&file, &OfflineConfig::default()).unwrap();
        t.register(&hub(), &portable(7), HOST).unwrap();
        t.hold(&hub(), ID, "node-b", &proof(1, "node-a", 7))
            .unwrap();
        let saved = std::fs::read_to_string(&file).unwrap();
        assert!(!saved.contains(TOKEN_PREFIX), "{saved}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        drop(t);
        let t = RouteTable::open(&file, &OfflineConfig::default()).unwrap();
        assert_eq!(t.binding(&hub(), ID), view(7, "node-a", true));
        assert!(t.lookup(&token('A'), 0).is_some());
        assert_eq!(
            t.register(&hub(), &portable(8), HOST),
            Err(Refusal::Migrating)
        );

        // A change that can not be saved does not take effect.
        std::fs::create_dir(dir.path().join("webhooks.json.new")).unwrap();
        assert_eq!(t.release(&hub(), ID, 7), Err(Refusal::Storage));
        assert_eq!(t.binding(&hub(), ID), view(7, "node-a", true));

        std::fs::write(&file, b"{}").unwrap();
        assert!(RouteTable::open(&file, &OfflineConfig::default()).is_err());
    }

    /// The rename is durable only once its folder is synced, and a folder that can not be read can not be synced. A
    /// change that may be lost with the power is not acknowledged.
    #[cfg(unix)]
    #[test]
    fn a_change_whose_folder_can_not_be_synced_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("state");
        std::fs::create_dir(&folder).unwrap();
        let t = RouteTable::open(&folder.join("webhooks.json"), &OfflineConfig::default()).unwrap();
        let mode = |mode| {
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        // Files can still be created and renamed in it.
        mode(0o300);
        if std::fs::File::open(&folder).is_ok() {
            return; // root reads every folder
        }
        let refused = t.register(&hub(), &portable(7), HOST);
        mode(0o700);
        assert_eq!(refused, Err(Refusal::Storage));
        t.register(&hub(), &portable(7), HOST).unwrap();
    }

    #[test]
    fn an_account_has_a_route_limit() {
        let t = RouteTable::in_memory();
        for n in 0..registry::MAX_ROUTES_PER_ACCOUNT {
            let mut reg = registration(&format!("whpub_{n:0>43}"));
            reg.webhook_id = format!("hook-{n}");
            t.register(&hub(), &reg, HOST).unwrap();
        }
        assert_eq!(
            t.register(&hub(), &registration(&token('A')), HOST),
            Err(Refusal::TooManyRoutes)
        );
    }

    #[tokio::test]
    async fn malformed_percent_encoding_in_path_or_query_returns_bad_request() {
        let tok = token('A');
        let up = FakeUplink::new(true, Behaviour::Ack(EdgeAck::Stored));
        let e = edge(up.clone(), registration(&tok));
        for bad_uri in [
            format!("/v1/hooks/{tok}%ZZ"),
            format!("/v1/hooks/{tok}/%2"),
            format!("/v1/hooks/{tok}?a=%ZZ"),
            format!("/v1/hooks/{tok}?%G0=1"),
            format!("/v1/hooks/{tok}?x=1%"),
        ] {
            let req = Request::post(&bad_uri)
                .header("host", HOST)
                .body(full(b"{}"))
                .unwrap();
            let (status, _, _) = send(&e, req).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "uri={bad_uri}");
        }
        assert!(up.seen.lock().unwrap().is_empty());

        // Valid percent-encoding continues to succeed normally.
        let ok_req = Request::post(format!("/v1/hooks/{tok}?msg=hello%20world&tag=a%2Fb"))
            .header("host", HOST)
            .body(full(b"{}"))
            .unwrap();
        let (status, _, _) = send(&e, ok_req).await;
        assert_eq!(status, StatusCode::OK);
    }
}
