//! Shared harness for the account-room integration tests (lane P3-D): a loopback hyper server that routes
//! `/v1/account-room/<id>` to [`serve_account_room`], fake entitlement gate and host ports, and tokio-tungstenite
//! clients that answer the `pen-account-room-v1` challenge.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use ed25519_dalek::{Signer, SigningKey};
use futures_util::{SinkExt, StreamExt};
use goat2_pen_proto::identity::node_id;
use goat2_pen_relay::Limits;
use goat2_pen_relay::Peer;
use goat2_pen_relay::extensions::account_room::{
    self, AccountRoomHost, AccountRooms, QueueBudget, RoomMeter, RoomQuota, SocketSlot,
};
use goat2_pen_relay::extensions::{EntitlementGate, EntitlementRefusal, Grant};
use http_body_util::{BodyExt, Empty, Full};
use hyper::http::request::Parts;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use rand::RngCore;
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

/// The bound on any single wait in these tests; a pass never comes near it.
pub const FAILSAFE: Duration = Duration::from_secs(5);
/// The fake entitlement clock: a fixed wall time.
pub const NOW_SECS: u64 = 1_900_000_000;

pub type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

// ---- the entitlement port ----

#[derive(Clone, Debug)]
pub struct FakeGrant {
    pub account: String,
    pub node: String,
    pub expires_at: i64,
    pub can_relay: bool,
    pub scopes: Vec<String>,
    /// The policy fields the core's ports read (`JTI`, `CapBytes`, `IssuedAt`, `IsUnmetered`, `ControlRate`,
    /// `ControlBurst`, the effective rate), passed through untouched.
    pub policy: GrantPolicy,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GrantPolicy {
    pub jti: String,
    pub cap_bytes: u64,
    pub rate: f64,
    pub issued_at: i64,
    pub unmetered: bool,
    pub control_rate: f64,
    pub control_burst: f64,
}

impl GrantPolicy {
    pub fn of(g: &dyn Grant) -> GrantPolicy {
        GrantPolicy {
            jti: g.jti().to_owned(),
            cap_bytes: g.cap_bytes(),
            rate: g.effective_rate_bytes_per_sec(),
            issued_at: g.issued_at(),
            unmetered: g.is_unmetered(),
            control_rate: g.control_rate(),
            control_burst: g.control_burst(),
        }
    }
}

impl FakeGrant {
    pub fn account(account: &str) -> FakeGrant {
        FakeGrant {
            account: account.to_owned(),
            node: String::new(),
            expires_at: (NOW_SECS + 3600) as i64,
            can_relay: true,
            scopes: Vec::new(),
            policy: GrantPolicy::default(),
        }
    }
}

impl Grant for FakeGrant {
    fn account_id(&self) -> &str {
        &self.account
    }
    fn node_id(&self) -> &str {
        &self.node
    }
    fn expires_at(&self) -> i64 {
        self.expires_at
    }
    fn can_relay(&self) -> bool {
        self.can_relay
    }
    fn has_scope(&self, scope: &str) -> bool {
        self.scopes.iter().any(|s| s == scope)
    }
    fn allows_scope(&self, scopes: &[&str]) -> bool {
        self.scopes.is_empty() || scopes.iter().any(|s| self.has_scope(s))
    }
    fn has_uplink_scope(&self) -> bool {
        self.has_scope("uplink")
    }
    fn has_client_scope(&self) -> bool {
        self.has_scope("client")
    }
    fn jti(&self) -> &str {
        &self.policy.jti
    }
    fn cap_bytes(&self) -> u64 {
        self.policy.cap_bytes
    }
    fn effective_rate_bytes_per_sec(&self) -> f64 {
        self.policy.rate
    }
    fn issued_at(&self) -> i64 {
        self.policy.issued_at
    }
    fn is_unmetered(&self) -> bool {
        self.policy.unmetered
    }
    fn control_rate(&self) -> f64 {
        self.policy.control_rate
    }
    fn control_burst(&self) -> f64 {
        self.policy.control_burst
    }
}

/// Go's `EntitlementVerifier` reduced to a token table: each token maps to a grant or a refusal.
pub struct FakeGate {
    pub configured: bool,
    pub tokens: Mutex<HashMap<String, Result<FakeGrant, EntitlementRefusal>>>,
    /// Accounts `is_revoked` reports (verify ignores it, as a revocation landing between verify and join).
    pub revoked: Mutex<HashSet<String>>,
    pub now: SystemTime,
    pub skew: Duration,
    pub verified: AtomicUsize,
}

impl FakeGate {
    pub fn new() -> FakeGate {
        FakeGate {
            configured: true,
            tokens: Mutex::new(HashMap::new()),
            revoked: Mutex::new(HashSet::new()),
            now: UNIX_EPOCH + Duration::from_secs(NOW_SECS),
            skew: Duration::from_secs(300),
            verified: AtomicUsize::new(0),
        }
    }
    pub fn unconfigured() -> FakeGate {
        FakeGate {
            configured: false,
            ..FakeGate::new()
        }
    }
    pub fn grant(&self, token: &str, g: FakeGrant) {
        self.tokens.lock().unwrap().insert(token.to_owned(), Ok(g));
    }
    pub fn refuse(&self, token: &str, why: EntitlementRefusal) {
        self.tokens
            .lock()
            .unwrap()
            .insert(token.to_owned(), Err(why));
    }
    pub fn revoke(&self, account: &str) {
        self.revoked.lock().unwrap().insert(account.to_owned());
    }
}

impl EntitlementGate for FakeGate {
    fn configured(&self) -> bool {
        self.configured
    }
    fn token(&self, req: &Parts) -> String {
        if let Some(v) = req
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            && let Some(t) = v.strip_prefix("Bearer ")
        {
            return t.trim().to_owned();
        }
        req.headers
            .get("x-pen-entitlement")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .trim()
            .to_owned()
    }
    fn verify(
        &self,
        _req: &Parts,
        _peer: Peer,
        token: &str,
    ) -> Result<Arc<dyn Grant>, EntitlementRefusal> {
        self.verified.fetch_add(1, Ordering::SeqCst);
        match self.tokens.lock().unwrap().get(token) {
            Some(Ok(g)) => Ok(Arc::new(g.clone())),
            Some(Err(e)) => Err(*e),
            None => Err(EntitlementRefusal::Invalid),
        }
    }
    fn multi_tenant(&self) -> bool {
        false
    }
    fn is_revoked(&self, grant: &dyn Grant) -> bool {
        self.revoked.lock().unwrap().contains(grant.account_id())
    }
    fn now(&self) -> SystemTime {
        self.now
    }
    fn skew(&self) -> Duration {
        self.skew
    }
    fn source_key(&self, _req: &Parts, peer: Peer) -> String {
        peer.remote.ip().to_string()
    }
    fn request_origin(&self, req: &Parts, peer: Peer) -> String {
        let host = req
            .headers
            .get("host")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        format!("{}://{host}", if peer.tls { "wss" } else { "ws" })
    }
}

// ---- the host port ----

pub struct FakeBudget {
    pub queued: AtomicI64,
    pub max: i64,
    pub refused: AtomicUsize,
}

impl QueueBudget for FakeBudget {
    fn try_charge(&self, n: usize) -> bool {
        let n = n as i64;
        let mut cur = self.queued.load(Ordering::SeqCst);
        loop {
            if cur + n > self.max {
                self.refused.fetch_add(1, Ordering::SeqCst);
                return false;
            }
            match self
                .queued
                .compare_exchange(cur, cur + n, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => return true,
                Err(now) => cur = now,
            }
        }
    }
    fn release(&self, n: usize) {
        self.queued.fetch_sub(n as i64, Ordering::SeqCst);
    }
}

pub struct FakeSlot {
    sockets: Arc<AtomicUsize>,
    budget: Arc<FakeBudget>,
}

impl SocketSlot for FakeSlot {
    fn budget(&self) -> Arc<dyn QueueBudget> {
        self.budget.clone()
    }
}

impl Drop for FakeSlot {
    fn drop(&mut self) {
        self.sockets.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Go's account meter reduced to a byte cap: `charge` refuses what would pass it.
pub struct FakeMeter {
    pub cap: u64,
    pub used: AtomicU64,
    pub attached: AtomicUsize,
    pub refused: AtomicUsize,
}

pub struct MeterHandle(Arc<FakeMeter>);

impl RoomMeter for MeterHandle {
    fn charge(&self, n: u64) -> bool {
        let used = self.0.used.load(Ordering::SeqCst);
        if used + n > self.0.cap {
            self.0.refused.fetch_add(1, Ordering::SeqCst);
            return false;
        }
        self.0.used.fetch_add(n, Ordering::SeqCst);
        true
    }
}

impl Drop for MeterHandle {
    fn drop(&mut self) {
        self.0.attached.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Go's quota account reduced to a frame burst with no refill.
pub struct FakeQuota {
    pub frames: usize,
    pub rejects: Arc<AtomicUsize>,
    pub attached: Arc<AtomicUsize>,
}

pub struct QuotaHandle {
    left: AtomicUsize,
    rejects: Arc<AtomicUsize>,
    attached: Arc<AtomicUsize>,
}

impl RoomQuota for QuotaHandle {
    fn allow_frame(&self, _len: usize) -> bool {
        let ok = self
            .left
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |l| l.checked_sub(1))
            .is_ok();
        if !ok {
            self.rejects.fetch_add(1, Ordering::SeqCst);
        }
        ok
    }
}

impl Drop for QuotaHandle {
    fn drop(&mut self) {
        self.attached.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A port the room attached ("meter" or "quota"), the account and the grant's policy fields.
pub type Attached = (&'static str, String, GrantPolicy);

pub struct FakeHost {
    pub limits: Limits,
    pub max_per_source: usize,
    pub sockets: Arc<AtomicUsize>,
    pub budget: Arc<FakeBudget>,
    pub meter: Option<Arc<FakeMeter>>,
    pub quota: Option<FakeQuota>,
    /// What the room asked to attach a meter and a quota for: the account and the grant's policy fields.
    pub attached: Arc<Mutex<Vec<Attached>>>,
}

impl FakeHost {
    pub fn new() -> FakeHost {
        FakeHost {
            limits: Limits::DEFAULT,
            max_per_source: 1000,
            sockets: Arc::new(AtomicUsize::new(0)),
            attached: Arc::default(),
            budget: Arc::new(FakeBudget {
                queued: AtomicI64::new(0),
                max: 64 << 20,
                refused: AtomicUsize::new(0),
            }),
            meter: None,
            quota: None,
        }
    }
    pub fn with_meter(mut self, cap: u64) -> FakeHost {
        self.meter = Some(Arc::new(FakeMeter {
            cap,
            used: AtomicU64::new(0),
            attached: AtomicUsize::new(0),
            refused: AtomicUsize::new(0),
        }));
        self
    }
    pub fn with_quota(mut self, frames: usize) -> FakeHost {
        self.quota = Some(FakeQuota {
            frames,
            rejects: Arc::new(AtomicUsize::new(0)),
            attached: Arc::new(AtomicUsize::new(0)),
        });
        self
    }
}

impl AccountRoomHost for FakeHost {
    fn limits(&self) -> Limits {
        self.limits
    }
    fn reserve(&self, _source_key: &str) -> Option<Box<dyn SocketSlot>> {
        let ok = self
            .sockets
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                (n < self.max_per_source).then_some(n + 1)
            })
            .is_ok();
        ok.then(|| {
            Box::new(FakeSlot {
                sockets: self.sockets.clone(),
                budget: self.budget.clone(),
            }) as Box<dyn SocketSlot>
        })
    }
    fn attach_meter(&self, account_id: &str, grant: &dyn Grant) -> Option<Box<dyn RoomMeter>> {
        self.attached.lock().unwrap().push((
            "meter",
            account_id.to_owned(),
            GrantPolicy::of(grant),
        ));
        self.meter.as_ref().map(|m| {
            m.attached.fetch_add(1, Ordering::SeqCst);
            Box::new(MeterHandle(m.clone())) as Box<dyn RoomMeter>
        })
    }
    fn attach_quota(&self, account_id: &str, grant: &dyn Grant) -> Option<Box<dyn RoomQuota>> {
        self.attached.lock().unwrap().push((
            "quota",
            account_id.to_owned(),
            GrantPolicy::of(grant),
        ));
        self.quota.as_ref().map(|q| {
            q.attached.fetch_add(1, Ordering::SeqCst);
            Box::new(QuotaHandle {
                left: AtomicUsize::new(q.frames),
                rejects: q.rejects.clone(),
                attached: q.attached.clone(),
            }) as Box<dyn RoomQuota>
        })
    }
}

// ---- the loopback relay ----

pub struct Relay {
    pub addr: SocketAddr,
    pub rooms: Arc<AccountRooms>,
    pub gate: Arc<FakeGate>,
    pub host: Arc<FakeHost>,
    accept: tokio::task::JoinHandle<()>,
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.accept.abort();
        self.rooms.close();
    }
}

pub async fn start(gate: FakeGate, host: FakeHost) -> Relay {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let rooms = Arc::new(AccountRooms::new());
    let gate = Arc::new(gate);
    let host = Arc::new(host);
    let (r, g, h) = (rooms.clone(), gate.clone(), host.clone());
    let accept = tokio::spawn(async move {
        loop {
            let Ok((stream, remote)) = listener.accept().await else {
                return;
            };
            let (r, g, h) = (r.clone(), g.clone(), h.clone());
            tokio::spawn(async move {
                let svc = service_fn(move |req: Request<hyper::body::Incoming>| {
                    let (r, g, h) = (r.clone(), g.clone(), h.clone());
                    async move {
                        let peer = Peer { remote, tls: false };
                        let resp = match account_room::match_route(req.uri().path()) {
                            Some(id) => {
                                let id = id.to_owned();
                                let gate: Arc<dyn EntitlementGate> = g;
                                let host: Arc<dyn AccountRoomHost> = h;
                                account_room::serve_account_room(&r, host, gate, req, peer, &id)
                                    .await
                            }
                            None => Response::builder()
                                .status(StatusCode::NOT_FOUND)
                                .body(Full::new(Bytes::from_static(b"not found\n")).boxed())
                                .unwrap(),
                        };
                        Ok::<_, Infallible>(resp)
                    }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), svc)
                    .with_upgrades()
                    .await;
            });
        }
    });
    Relay {
        addr,
        rooms,
        gate,
        host,
        accept,
    }
}

impl Relay {
    pub fn origin(&self) -> String {
        goat2_pen_proto::wire::relay_origin(&format!("http://{}", self.addr)).unwrap()
    }

    /// Waits until every socket the relay reserved is released and every queued byte is given back.
    pub async fn settled(&self) {
        let deadline = tokio::time::Instant::now() + FAILSAFE;
        loop {
            let sockets = self.host.sockets.load(Ordering::SeqCst);
            let queued = self.host.budget.queued.load(Ordering::SeqCst);
            if sockets == 0 && queued == 0 && self.rooms.room_count() == 0 {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "relay did not settle: sockets={sockets} queued={queued} rooms={}",
                self.rooms.room_count()
            );
            // discipline-allow: test-fixed-sleep poll interval inside a bounded deadline loop
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// Waits until `f` holds.
    pub async fn eventually(&self, what: &str, f: impl Fn(&Relay) -> bool) {
        let deadline = tokio::time::Instant::now() + FAILSAFE;
        while !f(self) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for {what}"
            );
            // discipline-allow: test-fixed-sleep poll interval inside a bounded deadline loop
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

// ---- clients ----

pub fn new_key() -> SigningKey {
    let mut seed = [0u8; 32];
    rand::rng().fill_bytes(&mut seed);
    SigningKey::from_bytes(&seed)
}

pub fn key_node_id(key: &SigningKey) -> String {
    node_id(&key.verifying_key().to_bytes())
}

pub fn tag(b: u8) -> [u8; 32] {
    let mut t = [0u8; 32];
    t[0] = b;
    t
}

/// Dials the account room with an optional bearer token; a refused upgrade is the tungstenite error.
pub async fn dial(relay: &Relay, account: &str, token: Option<&str>) -> Result<Ws, WsError> {
    let url = format!("ws://{}/v1/account-room/{account}", relay.addr);
    let mut req = url.into_client_request()?;
    if let Some(t) = token {
        req.headers_mut()
            .insert("authorization", format!("Bearer {t}").parse().unwrap());
    }
    let cfg = WebSocketConfig::default()
        .max_message_size(Some(1 << 20))
        .max_frame_size(Some(1 << 20));
    let (ws, _) = tokio::time::timeout(
        FAILSAFE,
        tokio_tungstenite::connect_async_with_config(req, Some(cfg), false),
    )
    .await
    .expect("dial timed out")?;
    Ok(ws)
}

/// The HTTP status of a refused upgrade.
pub async fn dial_status(relay: &Relay, account: &str, token: Option<&str>) -> u16 {
    match dial(relay, account, token).await {
        Ok(_) => 101,
        Err(WsError::Http(resp)) => resp.status().as_u16(),
        Err(e) => panic!("dial failed without an HTTP answer: {e}"),
    }
}

pub async fn read_challenge(ws: &mut Ws) -> Vec<u8> {
    match next(ws).await {
        Some(Message::Binary(b)) => b.to_vec(),
        other => panic!("want a binary challenge, got {other:?}"),
    }
}

pub fn answer(
    key: &SigningKey,
    origin: &str,
    account: &str,
    challenge: &[u8],
    tag: &[u8],
) -> Vec<u8> {
    let msg = account_room::account_room_challenge_message(origin, account, challenge);
    let sig = key.sign(&msg);
    let mut ans = key.verifying_key().to_bytes().to_vec();
    ans.extend_from_slice(&sig.to_bytes());
    ans.extend_from_slice(tag);
    ans
}

/// Dials, answers the challenge with `key` and `tag`, and returns the socket (joined unless the relay refuses).
pub async fn join_with(
    relay: &Relay,
    account: &str,
    token: &str,
    key: &SigningKey,
    tag: &[u8],
) -> Ws {
    let mut ws = dial(relay, account, Some(token)).await.expect("dial");
    let ch = read_challenge(&mut ws).await;
    assert_eq!(ch.len(), 32, "challenge length");
    let ans = answer(key, &relay.origin(), account, &ch, tag);
    ws.send(Message::Binary(Bytes::from(ans)))
        .await
        .expect("send answer");
    ws
}

/// Joins and proves the join with a ping/pong round trip.
pub async fn join(relay: &Relay, account: &str, token: &str, tag: &[u8]) -> Ws {
    let mut ws = join_with(relay, account, token, &new_key(), tag).await;
    ping(&mut ws).await;
    ws
}

pub async fn ping(ws: &mut Ws) {
    ws.send(Message::text("ping")).await.expect("send ping");
    match next(ws).await {
        Some(Message::Text(t)) if t.as_str() == "pong" => {}
        other => panic!("want pong, got {other:?}"),
    }
}

/// The next data or close message, skipping WebSocket pings and pongs; None when the socket ends without one.
pub async fn next(ws: &mut Ws) -> Option<Message> {
    let deadline = tokio::time::Instant::now() + FAILSAFE;
    loop {
        let m = tokio::time::timeout_at(deadline, ws.next())
            .await
            .expect("read timed out");
        match m {
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            Some(Ok(m)) => return Some(m),
            Some(Err(_)) | None => return None,
        }
    }
}

/// How the relay ended the socket.
#[derive(Debug, PartialEq, Eq)]
pub enum Ended {
    /// A close frame with this code and reason.
    Close(u16, String),
    /// The connection dropped without a close frame (Go's `CloseNow`).
    Dropped,
}

/// Reads until the socket ends, skipping data, and reports how. After a close frame it keeps reading until the end,
/// so tungstenite sends the client's close answer, as a real client does.
pub async fn ended(ws: &mut Ws) -> Ended {
    loop {
        let how = match next(ws).await {
            Some(Message::Close(Some(f))) => Ended::Close(u16::from(f.code), f.reason.to_string()),
            Some(Message::Close(None)) => Ended::Close(1005, String::new()),
            Some(_) => continue,
            None => return Ended::Dropped,
        };
        while next(ws).await.is_some() {}
        return how;
    }
}

/// A raw HTTP/1.1 request to the relay: status, headers and body.
pub async fn http(
    relay: &Relay,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> (StatusCode, hyper::HeaderMap, String) {
    let stream = TcpStream::connect(relay.addr).await.unwrap();
    let (mut send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .unwrap();
    tokio::spawn(conn);
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("host", relay.addr.to_string());
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let resp = send
        .send_request(req.body(Empty::<Bytes>::new()).unwrap())
        .await
        .unwrap();
    let (parts, body) = resp.into_parts();
    let body = body.collect().await.unwrap().to_bytes();
    (
        parts.status,
        parts.headers,
        String::from_utf8_lossy(&body).into_owned(),
    )
}

/// The handshake headers of a valid upgrade, for raw requests.
pub const UPGRADE_HEADERS: [(&str, &str); 4] = [
    ("connection", "Upgrade"),
    ("upgrade", "websocket"),
    ("sec-websocket-version", "13"),
    ("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
];
