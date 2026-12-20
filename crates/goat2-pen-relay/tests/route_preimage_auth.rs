//! Integration tests for stateless `rt-*` publisher route preimage authentication in `goat2-pen-relay`.
//!
//! Mirrors `pen/internal/relayserver/route_auth_test.go`:
//! - Spoofed, missing, or duplicate-header preimages cannot evict an active publisher (Stage 1: 403 pre-upgrade).
//! - Concurrent handshake-window races are rejected atomically under the room lock (Stage 2: 4403) before `drop_uplink`.
//! - Valid matching `rt-*` preimage cleanly takes over ownership (4409 to replaced uplink).
//! - Stateless `Entitlement.route_token_hash` works on empty rooms and enforces Stage 3 in-band renewal parity.
//! - Legacy publishers and clients remain fully backward compatible during rollout.

mod p3a_support;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use futures_util::{SinkExt as _, StreamExt as _};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::renewal;
use goat2_pen_proto::wire;
use goat2_pen_relay::clock::Clock;
use goat2_pen_relay::policy::entitlement::{Entitlement, sign_entitlement};
use goat2_pen_relay::policy::route_auth::{ROUTE_TOKEN_HEADER, route_token_hash};
use goat2_pen_relay::policy::verifier::EntitlementVerifier;
use goat2_pen_relay::transport::{Relay, Wiring};
use goat2_pen_relay::{Config, Hooks};
use p3a_support::{serve_with, within};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::http::header::{HeaderName, HeaderValue};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type WsClient = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

struct UplinkNotify {
    tx: mpsc::UnboundedSender<String>,
}

impl Hooks for UplinkNotify {
    fn on_uplink(&self, node_id: &str) {
        let _ = self.tx.send(node_id.to_owned());
    }
}

struct FixedClock(std::sync::Mutex<SystemTime>);

impl FixedClock {
    fn new(secs: u64) -> Arc<Self> {
        Arc::new(Self(std::sync::Mutex::new(
            UNIX_EPOCH + Duration::from_secs(secs),
        )))
    }
    fn advance(&self, d: Duration) {
        *self.0.lock().unwrap() += d;
    }
}

impl Clock for FixedClock {
    fn now(&self) -> SystemTime {
        *self.0.lock().unwrap()
    }
}

async fn dial_uplink_raw(
    url: &str,
    node_id: &str,
    headers: &[(&str, &str)],
) -> Result<WsClient, u16> {
    let ws_url = format!("{}/v1/node/{node_id}", url.replacen("http://", "ws://", 1));
    let mut req = ws_url.into_client_request().expect("client request");
    for (k, v) in headers {
        let name = HeaderName::from_bytes(k.as_bytes()).expect("header name");
        let val = HeaderValue::from_str(v).expect("header val");
        req.headers_mut().append(name, val);
    }
    match tokio_tungstenite::connect_async(req).await {
        Ok((ws, _)) => Ok(ws),
        Err(WsError::Http(resp)) => Err(resp.status().as_u16()),
        Err(other) => panic!("unexpected ws dial error: {other:?}"),
    }
}

async fn auth_uplink(ws: &mut WsClient, url: &str, id: &PenIdentity) {
    let challenge = match within("challenge", ws.next()).await {
        Some(Ok(Message::Binary(b))) => b,
        other => panic!("expected 32-byte binary challenge, got {other:?}"),
    };
    assert_eq!(challenge.len(), 32);
    let origin = wire::relay_origin(url).expect("origin");
    let msg = wire::challenge_message(&origin, &id.node_id(), &challenge);
    let sig = id.sign_ed25519(&msg).expect("sign");
    let mut answer = id.sign_pub().to_vec();
    answer.extend_from_slice(&sig);
    ws.send(Message::binary(answer)).await.expect("send answer");
}

async fn expect_close_code(ws: &mut WsClient, want: u16) {
    let frame = within("close frame", async {
        loop {
            match ws.next().await {
                Some(Ok(Message::Close(f))) => return f,
                Some(Ok(_)) => continue,
                other => panic!("expected Close({want}), got {other:?}"),
            }
        }
    })
    .await;
    let code = frame.map(|f| u16::from(f.code)).unwrap_or(1005);
    assert_eq!(code, want, "unexpected close code");
}

async fn assert_ping_pong(ws: &mut WsClient) {
    ws.send(Message::text("ping")).await.expect("send ping");
    let reply = within("pong", ws.next()).await;
    match reply {
        Some(Ok(Message::Text(t))) if t.as_str() == "pong" => {}
        other => panic!("expected pong, got {other:?}"),
    }
}

#[tokio::test]
async fn spoofed_or_stale_preimage_cannot_evict_active_publisher_and_valid_preimage_succeeds() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let relay = Relay::new(
        Config::default(),
        Wiring {
            hooks: Arc::new(UplinkNotify { tx }),
            ..Wiring::default()
        },
    )
    .expect("relay");
    let r = serve_with(relay, false, None).await;
    let id = PenIdentity::from_seeds([11; 32], [12; 32]).expect("id");
    let good = "rt-livePublisherSecret0123456789";
    let wrong = "rt-spoofedPublisherSecret9876543";

    // 1. Active publisher binds good preimage.
    let mut ws1 = dial_uplink_raw(&r.target.url, &id.node_id(), &[(ROUTE_TOKEN_HEADER, good)])
        .await
        .expect("active publisher dial");
    auth_uplink(&mut ws1, &r.target.url, &id).await;
    assert_eq!(within("on_uplink", rx.recv()).await, Some(id.node_id()));
    assert!(r.relay.online(&id.node_id()));

    // 2. Spoofed wrong preimage -> 403 pre-upgrade, active publisher untouched.
    assert_eq!(
        dial_uplink_raw(&r.target.url, &id.node_id(), &[(ROUTE_TOKEN_HEADER, wrong)])
            .await
            .unwrap_err(),
        403
    );

    // 3. Stale/missing header -> 403 pre-upgrade, active publisher untouched.
    assert_eq!(
        dial_uplink_raw(&r.target.url, &id.node_id(), &[])
            .await
            .unwrap_err(),
        403
    );

    // 4. Duplicate header smuggling (valid + wrong) -> 403 pre-upgrade, active publisher untouched.
    assert_eq!(
        dial_uplink_raw(
            &r.target.url,
            &id.node_id(),
            &[(ROUTE_TOKEN_HEADER, good), (ROUTE_TOKEN_HEADER, wrong)],
        )
        .await
        .unwrap_err(),
        403
    );

    // Active publisher is still alive and responsive.
    assert_ping_pong(&mut ws1).await;

    // 5. Valid matching preimage succeeds and cleanly takes over (old uplink gets 4409).
    let mut ws2 = dial_uplink_raw(&r.target.url, &id.node_id(), &[(ROUTE_TOKEN_HEADER, good)])
        .await
        .expect("valid takeover dial");
    auth_uplink(&mut ws2, &r.target.url, &id).await;
    assert_eq!(within("takeover", rx.recv()).await, Some(id.node_id()));
    expect_close_code(&mut ws1, wire::close_code::REPLACED).await;
    assert!(r.relay.online(&id.node_id()));
    assert_ping_pong(&mut ws2).await;
}

#[tokio::test]
async fn concurrent_handshake_race_is_rejected_atomically_under_room_lock() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let relay = Relay::new(
        Config::default(),
        Wiring {
            hooks: Arc::new(UplinkNotify { tx }),
            ..Wiring::default()
        },
    )
    .expect("relay");
    let r = serve_with(relay, false, None).await;
    let id = PenIdentity::from_seeds([21; 32], [22; 32]).expect("id");
    let good = "rt-raceWinnerPublisherSecret1234";
    let wrong = "rt-raceLoserSpoofedSecret5678901";

    // Both sockets upgrade while room is offline (Stage 1 passes both).
    let mut attacker =
        dial_uplink_raw(&r.target.url, &id.node_id(), &[(ROUTE_TOKEN_HEADER, wrong)])
            .await
            .expect("attacker upgrade");
    let mut owner = dial_uplink_raw(&r.target.url, &id.node_id(), &[(ROUTE_TOKEN_HEADER, good)])
        .await
        .expect("owner upgrade");

    // Legitimate owner authenticates first.
    auth_uplink(&mut owner, &r.target.url, &id).await;
    assert_eq!(within("owner authed", rx.recv()).await, Some(id.node_id()));

    // Attacker now answers its challenge: Stage 2 under room lock MUST close attacker 4403
    // BEFORE drop_uplink, keeping owner live!
    auth_uplink(&mut attacker, &r.target.url, &id).await;
    expect_close_code(&mut attacker, wire::close_code::RELAY_AUTH).await;
    assert_ping_pong(&mut owner).await;
}

#[tokio::test]
async fn entitlement_stateless_route_token_hash_and_renewal_guards() {
    let seed = [33u8; 32];
    let signing_key = SigningKey::from_bytes(&seed);
    let pub_bytes = signing_key.verifying_key().to_bytes().to_vec();
    let id = PenIdentity::from_seeds([31; 32], [32; 32]).expect("id");
    let good = "rt-entitlementBoundSecret0123456";
    let wrong = "rt-entitlementWrongSecret0123456";
    let good_hash = route_token_hash(good).expect("good hash");
    let other_hash = route_token_hash(wrong).expect("other hash");

    let base_ts: i64 = 1_766_232_000;
    let clock = FixedClock::new(base_ts as u64);
    let mut keys = HashMap::new();
    keys.insert("k1".to_owned(), pub_bytes);
    let verifier = Arc::new(EntitlementVerifier {
        keys,
        now: Some(clock.clone()),
        ..EntitlementVerifier::default()
    });

    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut cfg = Config::default();
    cfg.policy.require_entitlement = true;
    let relay = Relay::new(
        cfg,
        Wiring {
            hooks: Arc::new(UplinkNotify { tx }),
            clock: Some(clock.clone()),
            entitlements: Some(verifier),
            ..Wiring::default()
        },
    )
    .expect("relay");
    let r = serve_with(relay, false, None).await;

    let sign = |exp: i64, rth: &str| {
        sign_entitlement(
            &seed,
            "k1",
            &Entitlement {
                account_id: "acct-1".into(),
                node_id: id.node_id(),
                scopes: vec!["uplink".into()],
                relay_allowed: true,
                route_token_hash: rth.into(),
                issued_at: base_ts,
                expires_at: exp,
                ..Entitlement::default()
            },
        )
        .expect("sign entitlement")
    };

    let ent_good = sign(base_ts + 600, &good_hash);
    let bearer = format!("Bearer {ent_good}");

    // Wrong preimage against stateless entitlement routeTokenHash -> 403 even on empty room!
    assert_eq!(
        dial_uplink_raw(
            &r.target.url,
            &id.node_id(),
            &[("Authorization", &bearer), (ROUTE_TOKEN_HEADER, wrong)],
        )
        .await
        .unwrap_err(),
        403
    );
    // Missing preimage against entitlement routeTokenHash -> 403!
    assert_eq!(
        dial_uplink_raw(&r.target.url, &id.node_id(), &[("Authorization", &bearer)])
            .await
            .unwrap_err(),
        403
    );

    // Matching preimage succeeds!
    let mut ws = dial_uplink_raw(
        &r.target.url,
        &id.node_id(),
        &[("Authorization", &bearer), (ROUTE_TOKEN_HEADER, good)],
    )
    .await
    .expect("valid entitlement + preimage");
    auth_uplink(&mut ws, &r.target.url, &id).await;
    assert_eq!(within("authed", rx.recv()).await, Some(id.node_id()));

    // Read AuthRefreshCap.
    match within("cap", ws.next()).await {
        Some(Ok(Message::Text(t))) if t.as_str() == renewal::CAP => {}
        other => panic!("expected renewal cap, got {other:?}"),
    }

    // Stage 3 renewal with mismatched routeTokenHash -> refused!
    let ent_wrong = sign(base_ts + 1200, &other_hash);
    ws.send(Message::text(format!("{}1:{ent_wrong}", renewal::PREFIX)))
        .await
        .expect("send renew 1");
    match within("renew 1 reply", ws.next()).await {
        Some(Ok(Message::Text(t))) => {
            assert_eq!(
                t.as_str(),
                format!("{}1:entitlement route token mismatch", renewal::NO_PREFIX)
            );
        }
        other => panic!("unexpected renew 1 reply: {other:?}"),
    }

    // Advance virtual clock > 1 s (RELAY_MIN_INTERVAL) before next renewal.
    clock.advance(Duration::from_secs(2));
    let ent_stripped = sign(base_ts + 1200, "");
    ws.send(Message::text(format!(
        "{}2:{ent_stripped}",
        renewal::PREFIX
    )))
    .await
    .expect("send renew 2");
    match within("renew 2 reply", ws.next()).await {
        Some(Ok(Message::Text(t))) => {
            assert_eq!(
                t.as_str(),
                format!("{}2:entitlement route token mismatch", renewal::NO_PREFIX)
            );
        }
        other => panic!("unexpected renew 2 reply: {other:?}"),
    }

    // Matching routeTokenHash renewal -> accepted!
    clock.advance(Duration::from_secs(2));
    let ent_renewed = sign(base_ts + 1800, &good_hash);
    ws.send(Message::text(format!("{}3:{ent_renewed}", renewal::PREFIX)))
        .await
        .expect("send renew 3");
    match within("renew 3 reply", ws.next()).await {
        Some(Ok(Message::Text(t))) => {
            assert!(
                t.as_str().starts_with(&format!("{}3:", renewal::OK_PREFIX)),
                "unexpected renew 3 reply: {t}"
            );
        }
        other => panic!("unexpected renew 3 reply: {other:?}"),
    }

    // Unbound uplink (joined without X-GOAT-Route-Token) MUST NOT adopt a routeTokenHash via renewal!
    let id2 = PenIdentity::from_seeds([34; 32], [35; 32]).expect("id2");
    let sign_id2 = |exp: i64, rth: &str| {
        sign_entitlement(
            &seed,
            "k1",
            &Entitlement {
                account_id: "acct-1".into(),
                node_id: id2.node_id(),
                scopes: vec!["uplink".into()],
                relay_allowed: true,
                route_token_hash: rth.into(),
                issued_at: base_ts,
                expires_at: exp,
                ..Entitlement::default()
            },
        )
        .expect("sign id2")
    };
    let bearer2 = format!("Bearer {}", sign_id2(base_ts + 600, ""));
    let mut ws_unbound = dial_uplink_raw(
        &r.target.url,
        &id2.node_id(),
        &[("Authorization", &bearer2)],
    )
    .await
    .expect("unbound dial");
    auth_uplink(&mut ws_unbound, &r.target.url, &id2).await;
    assert_eq!(
        within("unbound authed", rx.recv()).await,
        Some(id2.node_id())
    );
    match within("unbound cap", ws_unbound.next()).await {
        Some(Ok(Message::Text(t))) if t.as_str() == renewal::CAP => {}
        other => panic!("expected renewal cap on unbound, got {other:?}"),
    }
    let ent_adopt = sign_id2(base_ts + 1200, &good_hash);
    ws_unbound
        .send(Message::text(format!("{}1:{ent_adopt}", renewal::PREFIX)))
        .await
        .expect("send adopt renew");
    match within("adopt reply", ws_unbound.next()).await {
        Some(Ok(Message::Text(t))) => {
            assert_eq!(
                t.as_str(),
                format!("{}1:entitlement route token mismatch", renewal::NO_PREFIX)
            );
        }
        other => panic!("unexpected adopt reply: {other:?}"),
    }
}

#[tokio::test]
async fn rollout_backward_compatibility_and_strict_mode() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let relay = Relay::new(
        Config::default(),
        Wiring {
            hooks: Arc::new(UplinkNotify { tx }),
            ..Wiring::default()
        },
    )
    .expect("relay");
    let r = serve_with(relay, false, None).await;
    let id = PenIdentity::from_seeds([41; 32], [42; 32]).expect("id");

    // Legacy publisher without route token works unchanged.
    let mut legacy = dial_uplink_raw(&r.target.url, &id.node_id(), &[])
        .await
        .expect("legacy dial");
    auth_uplink(&mut legacy, &r.target.url, &id).await;
    assert_eq!(within("legacy", rx.recv()).await, Some(id.node_id()));

    // Rolling upgrade from legacy publisher to rt-* publisher succeeds!
    let good = "rt-upgradedPublisherSecret012345";
    let mut upgraded = dial_uplink_raw(&r.target.url, &id.node_id(), &[(ROUTE_TOKEN_HEADER, good)])
        .await
        .expect("upgrade dial");
    auth_uplink(&mut upgraded, &r.target.url, &id).await;
    assert_eq!(within("upgraded", rx.recv()).await, Some(id.node_id()));
    expect_close_code(&mut legacy, wire::close_code::REPLACED).await;

    // Client socket on /v1/client/<nodeId> needs no route token and connects normally.
    let client_url = format!(
        "{}/v1/client/{}",
        r.target.url.replacen("http://", "ws://", 1),
        id.node_id()
    );
    let (mut client, _) = tokio_tungstenite::connect_async(client_url)
        .await
        .expect("client connect");
    let _ = client.close(None).await;

    // Strict require_route_token = true rejects tokenless publishers with 403.
    let mut strict_cfg = Config::default();
    strict_cfg.policy.require_route_token = true;
    let strict_relay = Relay::new(strict_cfg, Wiring::default()).expect("strict relay");
    let sr = serve_with(strict_relay, false, None).await;
    assert_eq!(
        dial_uplink_raw(&sr.target.url, &id.node_id(), &[])
            .await
            .unwrap_err(),
        403
    );
}
