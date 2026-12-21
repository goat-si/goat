//! B-02 Stage 1 relay edge tests: isolation, tenancy, hygiene, caps, 200/409/503/504 separation, fencing.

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

const HOST: &str = "hooks.example.com";
const FIXTURE: &str = include_str!("../../../goat2-contracts/src/public_webhook_v1.json");

fn token(c: char) -> String {
    format!("whpub_{}", c.to_string().repeat(43))
}

struct FixedClock;
impl Clock for FixedClock {
    fn now(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_millis(1_766_000_000_000)
    }
}

struct AllowAll;
impl WebhookEntitlements for AllowAll {
    fn hosted_webhooks_allowed(&self, account_id: &str) -> bool {
        account_id != "acct-unpaid"
    }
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
    fn state(&self, _: &str) -> UplinkState {
        if self.online {
            UplinkState::Online
        } else {
            UplinkState::Offline
        }
    }
    fn store(
        &self,
        _: &str,
        delivery: Delivery,
    ) -> BoxFuture<'static, Result<EdgeAck, UplinkClosed>> {
        self.seen.lock().unwrap().push(delivery);
        let behaviour = self.behaviour;
        Box::pin(async move {
            match behaviour {
                Behaviour::Ack(ack) => Ok(ack),
                Behaviour::Slow(d) => {
                    tokio::time::sleep(d).await;
                    Ok(EdgeAck::Stored)
                }
                Behaviour::Closed => Err(UplinkClosed),
            }
        })
    }
}

fn registration(tok: &str) -> Registration {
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
    }
}

fn edge(uplink: Arc<FakeUplink>, reg: Registration) -> WebhookIngress {
    let table = RegistrationTable::new();
    table.register(reg, &AllowAll).unwrap();
    WebhookIngress::new(
        table,
        uplink,
        Arc::new(FixedClock),
        IngressSettings::default(),
    )
}

fn peer() -> Peer {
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

async fn read(resp: hyper::Response<Body>) -> (StatusCode, Option<String>, String) {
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

    let e = edge(
        FakeUplink::new(true, Behaviour::Ack(EdgeAck::Stored)),
        registration(&tok),
    );
    e.table()
        .fence_expired_epoch("scheduled-task:hook", 7)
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

struct Keys(Vec<(String, SigningKey)>);
impl NodeKeys for Keys {
    fn ed25519_public(&self, node_id: &str) -> Option<[u8; 32]> {
        self.0
            .iter()
            .find(|(n, _)| n == node_id)
            .map(|(_, k)| k.verifying_key().to_bytes())
    }
}

fn sign(key: &SigningKey, msg: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(key.sign(msg).to_bytes())
}

#[test]
fn registration_is_fenced_by_epoch_entitlement_and_token() {
    let t = RegistrationTable::new();
    let tok = token('A');
    t.register(registration(&tok), &AllowAll).unwrap();
    assert_eq!(
        t.register(registration(&tok), &AllowAll),
        Err(RegisterError::StaleEpoch)
    );
    let mut lower = registration(&token('B'));
    lower.hub_epoch = 6;
    assert_eq!(t.register(lower, &AllowAll), Err(RegisterError::StaleEpoch));
    let mut unpaid = registration(&token('C'));
    unpaid.account_id = "acct-unpaid".into();
    unpaid.webhook_id = "other".into();
    assert_eq!(
        t.register(unpaid, &AllowAll),
        Err(RegisterError::NotEntitled)
    );
    let mut stolen = registration(&tok);
    stolen.webhook_id = "other".into();
    assert_eq!(
        t.register(stolen, &AllowAll),
        Err(RegisterError::TokenInUse)
    );
    let mut bad_host = registration(&token('D'));
    bad_host.webhook_id = "third".into();
    bad_host.verified_custom_domain_host = Some("evil.example.com".into());
    assert!(matches!(
        t.register(bad_host, &AllowAll),
        Err(RegisterError::Invalid(_))
    ));
    // Rotation at a higher epoch: the old token stops resolving.
    let mut rotated = registration(&token('E'));
    rotated.hub_epoch = 8;
    t.register(rotated, &AllowAll).unwrap();
    assert!(t.lookup(&tok).is_none());
    assert!(t.lookup(&token('E')).is_some());
    assert_eq!(t.binding("scheduled-task:hook").unwrap().hub_epoch, 8);
    // A re-registration never changes the account or the node, and never lifts an ingress hold.
    let mut other_account = registration(&token('F'));
    other_account.hub_epoch = 9;
    other_account.account_id = "acct-2".into();
    assert_eq!(
        t.register(other_account, &AllowAll),
        Err(RegisterError::WrongAccount)
    );
    let mut other_node = registration(&token('F'));
    other_node.hub_epoch = 9;
    other_node.hub_node_id = "node-z".into();
    assert_eq!(
        t.register(other_node, &AllowAll),
        Err(RegisterError::WrongNode)
    );
    t.fence_expired_epoch("scheduled-task:hook", 8).unwrap();
    let mut during_hold = registration(&token('F'));
    during_hold.hub_epoch = 9;
    assert_eq!(
        t.register(during_hold, &AllowAll),
        Err(RegisterError::Migrating)
    );
    assert_eq!(
        t.binding("scheduled-task:hook").unwrap().state,
        BindingState::Migrating
    );
    assert_eq!(t.binding("scheduled-task:hook").unwrap().hub_epoch, 8);
}

/// A hold that lands while the body is still streaming in stops the delivery: 503, nothing framed to the Hub.
#[tokio::test]
async fn hold_during_body_read_is_503_and_never_stored() {
    let tok = token('A');
    let up = FakeUplink::new(true, Behaviour::Ack(EdgeAck::Stored));
    let e = edge(up.clone(), registration(&tok));
    let table = e.table().clone();
    let chunk = futures_util::stream::once(async move {
        table.fence_expired_epoch("scheduled-task:hook", 7).unwrap();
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
fn signed_move_revoke_then_bind_at_epoch_plus_one() {
    let old = SigningKey::from_bytes(&[1; 32]);
    let new = SigningKey::from_bytes(&[2; 32]);
    let keys = Keys(vec![
        ("node-a".into(), old.clone()),
        ("node-b".into(), new.clone()),
    ]);
    let t = RegistrationTable::new();
    let mut reg = registration(&token('A'));
    reg.portable = true;
    t.register(reg, &AllowAll).unwrap();
    let id = "scheduled-task:hook";

    let mut update = BindUpdate {
        webhook_id: id.into(),
        hub_epoch: 8,
        hub_node_id: "node-b".into(),
        issued_at_ms: 10,
        sig: String::new(),
    };
    update.sig = sign(&new, &update.signing_bytes());
    assert_eq!(
        t.apply_bind_update(&update, &keys),
        Err(RegisterError::NotMigrating)
    );

    let mut proof = LeaseRevoked {
        hub_epoch: 7,
        node_id: "node-a".into(),
        revoked_at_ms: 5,
        sig: String::new(),
    };
    proof.sig = sign(&new, &proof.signing_bytes());
    assert_eq!(
        t.revoke_lease(id, &proof, &keys),
        Err(RegisterError::BadSignature)
    );
    proof.sig = sign(&old, &proof.signing_bytes());
    t.revoke_lease(id, &proof, &keys).unwrap();
    assert_eq!(t.binding(id).unwrap().state, BindingState::Migrating);

    let mut skip = update.clone();
    skip.hub_epoch = 9;
    skip.sig = sign(&new, &skip.signing_bytes());
    assert_eq!(
        t.apply_bind_update(&skip, &keys),
        Err(RegisterError::StaleEpoch)
    );
    let mut forged = update.clone();
    forged.sig = sign(&old, &forged.signing_bytes());
    assert_eq!(
        t.apply_bind_update(&forged, &keys),
        Err(RegisterError::BadSignature)
    );
    t.apply_bind_update(&update, &keys).unwrap();
    assert_eq!(
        t.binding(id).unwrap(),
        BindingView {
            hub_epoch: 8,
            hub_node_id: "node-b".into(),
            state: BindingState::Active
        }
    );
}

#[test]
fn pinned_webhook_never_rebinds_to_another_node() {
    let old = SigningKey::from_bytes(&[1; 32]);
    let new = SigningKey::from_bytes(&[2; 32]);
    let keys = Keys(vec![("node-a".into(), old), ("node-b".into(), new.clone())]);
    let t = RegistrationTable::new();
    t.register(registration(&token('A')), &AllowAll).unwrap();
    t.fence_expired_epoch("scheduled-task:hook", 7).unwrap();
    let mut update = BindUpdate {
        webhook_id: "scheduled-task:hook".into(),
        hub_epoch: 8,
        hub_node_id: "node-b".into(),
        issued_at_ms: 1,
        sig: String::new(),
    };
    update.sig = sign(&new, &update.signing_bytes());
    assert_eq!(
        t.apply_bind_update(&update, &keys),
        Err(RegisterError::WrongNode)
    );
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
