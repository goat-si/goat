//! Fakes shared by the push service and handler tests, after `push_test.go`'s `fakeProvider`, `blockingProvider`, `newPushEnv`, `signedReg` and `signedNotify`: a stepped wall clock, recording and blocking providers, an entitlement gate over minted test tokens (Go's
//! `EntitlementVerifier` with `SignEntitlement`), and an environment that drives [`serve_push`] in process.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use futures_util::future::BoxFuture;
use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_proto::strictjson::{Value, encode};
use http_body_util::{BodyExt, Full};
use hyper::http::request::Parts;
use hyper::{HeaderMap, Method, Request};
use tokio::sync::{Semaphore, mpsc};

use super::{PushConfig, PushNotifyResult, PushService};
use crate::clock::Clock;
use crate::extensions::push::http::{
    PushNotifyRequest, push_register_message, push_unregister_message, serve_push,
};
use crate::extensions::push::provider::{
    PUSH_PLATFORM_ANDROID, PUSH_PLATFORM_IOS, PushMessage, PushOutcome, PushProvider,
    PushProviderError, PushTarget,
};
use crate::extensions::{EntitlementGate, EntitlementRefusal, Grant};
use crate::service::Peer;

/// How long a test waits for something that should happen (Go's `pushWait`).
pub(crate) const PUSH_WAIT: Duration = Duration::from_secs(10);
pub(crate) const ACCT: &str = "acct_push_1";
pub(crate) const IOS_TOKEN: &str =
    "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";

/// A wall clock that moves only when a test moves it.
pub(crate) struct ManualClock(Mutex<SystemTime>);

impl ManualClock {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(SystemTime::now())))
    }

    pub(crate) fn advance(&self, d: Duration) {
        let mut t = self.0.lock().unwrap();
        *t += d;
    }

    pub(crate) fn now_ms(&self) -> i64 {
        i64::try_from(self.now().duration_since(UNIX_EPOCH).unwrap().as_millis()).unwrap()
    }
}

impl Clock for ManualClock {
    fn now(&self) -> SystemTime {
        *self.0.lock().unwrap()
    }
}

/// One recorded provider call.
#[derive(Clone, Debug)]
pub(crate) struct Sent {
    pub(crate) target: PushTarget,
    pub(crate) msg: PushMessage,
}

/// Records every send and answers with a set outcome (Go's `fakeProvider`).
pub(crate) struct FakeProvider {
    outcome: Mutex<PushOutcome>,
    tx: mpsc::UnboundedSender<Sent>,
    rx: tokio::sync::Mutex<mpsc::UnboundedReceiver<Sent>>,
}

impl FakeProvider {
    pub(crate) fn new() -> Arc<Self> {
        let (tx, rx) = mpsc::unbounded_channel();
        Arc::new(Self {
            outcome: Mutex::new(PushOutcome::Delivered),
            tx,
            rx: tokio::sync::Mutex::new(rx),
        })
    }

    pub(crate) fn set_outcome(&self, o: PushOutcome) {
        *self.outcome.lock().unwrap() = o;
    }

    /// The next send, or a failure after [`PUSH_WAIT`].
    pub(crate) async fn next(&self) -> Sent {
        let mut rx = self.rx.lock().await;
        tokio::time::timeout(PUSH_WAIT, rx.recv())
            .await
            .expect("no push sent")
            .expect("provider channel open")
    }

    /// Fails when a send is waiting.
    pub(crate) fn none(&self) {
        let mut rx = self.rx.try_lock().expect("provider receiver free");
        if let Ok(s) = rx.try_recv() {
            panic!("unexpected push sent: kind={}", s.msg.kind);
        }
    }
}

impl PushProvider for FakeProvider {
    fn send<'a>(
        &'a self,
        target: &'a PushTarget,
        message: &'a PushMessage,
    ) -> BoxFuture<'a, Result<PushOutcome, PushProviderError>> {
        let out = *self.outcome.lock().unwrap();
        let _ = self.tx.send(Sent {
            target: target.clone(),
            msg: message.clone(),
        });
        Box::pin(async move { Ok(out) })
    }
}

/// Holds every send until the test releases it (Go's `blockingProvider`).
pub(crate) struct BlockingProvider {
    started_tx: mpsc::UnboundedSender<String>,
    started: tokio::sync::Mutex<mpsc::UnboundedReceiver<String>>,
    release: Semaphore,
}

impl BlockingProvider {
    pub(crate) fn new() -> Arc<Self> {
        let (started_tx, rx) = mpsc::unbounded_channel();
        Arc::new(Self {
            started_tx,
            started: tokio::sync::Mutex::new(rx),
            release: Semaphore::new(0),
        })
    }

    /// The event id of the next send that started.
    pub(crate) async fn started(&self) -> String {
        let mut rx = self.started.lock().await;
        tokio::time::timeout(PUSH_WAIT, rx.recv())
            .await
            .expect("worker did not start")
            .expect("open")
    }

    pub(crate) fn release_one(&self) {
        self.release.add_permits(1);
    }
}

impl PushProvider for BlockingProvider {
    fn send<'a>(
        &'a self,
        _target: &'a PushTarget,
        message: &'a PushMessage,
    ) -> BoxFuture<'a, Result<PushOutcome, PushProviderError>> {
        let _ = self.started_tx.send(message.event_id.clone());
        Box::pin(async move {
            if let Ok(p) = self.release.acquire().await {
                p.forget();
            }
            Ok(PushOutcome::Delivered)
        })
    }
}

/// A verified entitlement with Go's scope rules (`entitlement.go:144-221`).
pub(crate) struct FakeGrant {
    account: String,
    node: String,
    scopes: Vec<String>,
    relay: bool,
}

impl Grant for FakeGrant {
    fn account_id(&self) -> &str {
        &self.account
    }
    fn node_id(&self) -> &str {
        &self.node
    }
    fn expires_at(&self) -> i64 {
        0
    }
    fn can_relay(&self) -> bool {
        self.relay
    }
    fn has_scope(&self, scope: &str) -> bool {
        !scope.is_empty() && self.scopes.iter().any(|s| s == "*" || s == scope)
    }
    fn allows_scope(&self, scopes: &[&str]) -> bool {
        self.scopes.is_empty() || scopes.iter().any(|s| self.has_scope(s))
    }
    fn has_uplink_scope(&self) -> bool {
        self.has_scope("uplink") || self.has_scope("relay:uplink") || self.has_scope("*")
    }
    fn has_client_scope(&self) -> bool {
        [
            "client",
            "relay:client",
            "tunnel",
            "relay:tunnel",
            "uplink",
            "relay:uplink",
            "*",
        ]
        .iter()
        .any(|s| self.has_scope(s))
    }
    fn jti(&self) -> &str {
        ""
    }
    fn cap_bytes(&self) -> u64 {
        0
    }
    fn effective_rate_bytes_per_sec(&self) -> f64 {
        0.0
    }
    fn issued_at(&self) -> i64 {
        0
    }
    fn is_unmetered(&self) -> bool {
        false
    }
    fn control_rate(&self) -> f64 {
        0.0
    }
    fn control_burst(&self) -> f64 {
        0.0
    }
}

type AfterVerify = Box<dyn FnOnce(&FakeGate) + Send>;

/// An entitlement verifier over tokens the test mints.
pub(crate) struct FakeGate {
    pub(crate) configured: AtomicBool,
    multi_tenant: bool,
    grants: Mutex<HashMap<String, Arc<FakeGrant>>>,
    revoked: Mutex<HashSet<String>>,
    after_verify: Mutex<Option<AfterVerify>>,
    next: AtomicU64,
}

impl FakeGate {
    pub(crate) fn new(multi_tenant: bool) -> Self {
        Self {
            configured: AtomicBool::new(true),
            multi_tenant,
            grants: Mutex::new(HashMap::new()),
            revoked: Mutex::new(HashSet::new()),
            after_verify: Mutex::new(None),
            next: AtomicU64::new(1),
        }
    }

    /// Go's `e.ent(account, nodeID, scopes...)`: a pro entitlement that may relay.
    pub(crate) fn ent(&self, account: &str, node: &str, scopes: &[&str]) -> String {
        self.mint(account, node, scopes, true)
    }

    pub(crate) fn mint(&self, account: &str, node: &str, scopes: &[&str], relay: bool) -> String {
        let token = format!("ent-{}", self.next.fetch_add(1, Ordering::Relaxed));
        let grant = FakeGrant {
            account: account.into(),
            node: node.into(),
            scopes: scopes.iter().map(|s| (*s).to_string()).collect(),
            relay,
        };
        self.grants
            .lock()
            .unwrap()
            .insert(token.clone(), Arc::new(grant));
        token
    }

    /// Runs `f` once, right after the next token was accepted and before its request goes on.
    pub(crate) fn after_next_verify(&self, f: impl FnOnce(&FakeGate) + Send + 'static) {
        *self.after_verify.lock().unwrap() = Some(Box::new(f));
    }

    pub(crate) fn revoke(&self, token: &str) {
        self.grants.lock().unwrap().remove(token);
        self.revoked.lock().unwrap().insert(token.into());
    }
}

fn header<'a>(parts: &'a Parts, name: &str) -> &'a str {
    parts
        .headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

impl EntitlementGate for FakeGate {
    fn configured(&self) -> bool {
        self.configured.load(Ordering::Relaxed)
    }

    /// `extractEntitlementToken` (`entitlement.go:822-833`).
    fn token(&self, req: &Parts) -> String {
        let auth = header(req, "authorization").trim();
        if auth.len() > 7 && auth.is_char_boundary(7) && auth[..7].eq_ignore_ascii_case("bearer ") {
            let tok = auth[7..].trim();
            if !tok.is_empty() {
                return tok.into();
            }
        }
        header(req, "x-pen-entitlement").trim().into()
    }

    fn verify(
        &self,
        _req: &Parts,
        _peer: Peer,
        token: &str,
    ) -> Result<Arc<dyn Grant>, EntitlementRefusal> {
        let grant = self.grants.lock().unwrap().get(token).cloned();
        if let Some(g) = grant {
            let f = self.after_verify.lock().unwrap().take();
            if let Some(f) = f {
                f(self);
            }
            return Ok(g);
        }
        if self.revoked.lock().unwrap().contains(token) {
            return Err(EntitlementRefusal::Revoked);
        }
        Err(EntitlementRefusal::Invalid)
    }

    fn multi_tenant(&self) -> bool {
        self.multi_tenant
    }

    fn is_revoked(&self, _grant: &dyn Grant) -> bool {
        false
    }

    fn now(&self) -> SystemTime {
        SystemTime::now()
    }

    fn skew(&self) -> Duration {
        Duration::from_secs(300)
    }

    fn source_key(&self, _req: &Parts, peer: Peer) -> String {
        peer.remote.ip().to_string()
    }

    fn request_origin(&self, _req: &Parts, _peer: Peer) -> String {
        "ws://relay.test".into()
    }
}

pub(crate) fn ident() -> PenIdentity {
    PenIdentity::generate().unwrap()
}

pub(crate) fn b64(b: &[u8]) -> String {
    encode_b64url(b)
}

/// The register body a phone sends (Go's `regReq`).
#[derive(Clone, Debug)]
pub(crate) struct RegReq {
    pub(crate) device_id: String,
    pub(crate) account_id: String,
    pub(crate) platform: String,
    pub(crate) push_token: String,
    pub(crate) environment: String,
    pub(crate) sign_pub: String,
    pub(crate) noise_pub: String,
    pub(crate) ts: i64,
    pub(crate) proof: String,
}

impl RegReq {
    pub(crate) fn to_json(&self) -> Vec<u8> {
        encode(&Value::Object(vec![
            ("deviceId".into(), Value::str(&self.device_id)),
            ("accountId".into(), Value::str(&self.account_id)),
            ("platform".into(), Value::str(&self.platform)),
            ("pushToken".into(), Value::str(&self.push_token)),
            ("environment".into(), Value::str(&self.environment)),
            ("signPub".into(), Value::str(&self.sign_pub)),
            ("noisePub".into(), Value::str(&self.noise_pub)),
            ("ts".into(), Value::int(self.ts)),
            ("proof".into(), Value::str(&self.proof)),
        ]))
    }
}

pub(crate) fn signed_reg(
    id: &PenIdentity,
    account: &str,
    device: &str,
    platform: &str,
    token: &str,
    env: &str,
    ts: i64,
) -> RegReq {
    let sig = id
        .sign_ed25519(&push_register_message(
            device, account, platform, token, env, ts,
        ))
        .unwrap();
    RegReq {
        device_id: device.into(),
        account_id: account.into(),
        platform: platform.into(),
        push_token: token.into(),
        environment: env.into(),
        sign_pub: id.sign_pub_b64(),
        noise_pub: id.noise_pub_b64(),
        ts,
        proof: b64(&sig),
    }
}

#[allow(clippy::too_many_arguments)] // reason: Go's signedNotify takes the same eight fields
pub(crate) fn signed_notify(
    host: &PenIdentity,
    account: &str,
    event: &str,
    kind: &str,
    targets: Option<Vec<String>>,
    ttl: Option<i64>,
    badge: Option<i64>,
    ts: i64,
) -> PushNotifyRequest {
    let mut q = PushNotifyRequest {
        account_id: account.into(),
        event_id: event.into(),
        kind: kind.into(),
        target_device_ids: targets,
        ttl_sec: ttl,
        badge_hint: badge,
        ts_ms: ts,
        pub_key: host.sign_pub_b64(),
        ..PushNotifyRequest::default()
    };
    q.signature = b64(&host.sign_ed25519(&q.signed_message()).unwrap());
    q
}

/// Signs `q` as it stands (after a test filled its routing identifiers).
pub(crate) fn sign_notify(host: &PenIdentity, mut q: PushNotifyRequest) -> PushNotifyRequest {
    q.pub_key = host.sign_pub_b64();
    q.signature = b64(&host.sign_ed25519(&q.signed_message()).unwrap());
    q
}

/// A push service behind [`serve_push`] with recording iOS and Android providers (Go's `newPushEnv`).
pub(crate) struct Env {
    pub(crate) push: Arc<PushService>,
    pub(crate) gate: FakeGate,
    pub(crate) ios: Arc<FakeProvider>,
    pub(crate) android: Arc<FakeProvider>,
    pub(crate) clock: Arc<ManualClock>,
    pub(crate) peer: Peer,
}

impl Env {
    pub(crate) fn new(cfg: PushConfig, multi_tenant: bool) -> Self {
        let ios = FakeProvider::new();
        let android = FakeProvider::new();
        let clock = ManualClock::new();
        let mut cfg = cfg;
        if cfg.providers.is_empty() {
            cfg.providers.insert(
                PUSH_PLATFORM_IOS.into(),
                ios.clone() as Arc<dyn PushProvider>,
            );
            cfg.providers.insert(
                PUSH_PLATFORM_ANDROID.into(),
                android.clone() as Arc<dyn PushProvider>,
            );
        }
        cfg.clock = clock.clone();
        let push = Arc::new(PushService::new(cfg).expect("push service"));
        Self {
            push,
            gate: FakeGate::new(multi_tenant),
            ios,
            android,
            clock,
            peer: Peer {
                remote: SocketAddr::from(([192, 0, 2, 7], 40000)),
                tls: true,
            },
        }
    }

    /// Another service on this environment's clock, with only the iOS provider (Go's restarts).
    pub(crate) fn restart(&mut self, store: Option<&Path>) {
        let mut cfg = PushConfig {
            store_path: store.map(Path::to_path_buf),
            clock: self.clock.clone(),
            ..PushConfig::default()
        };
        cfg.providers.insert(
            PUSH_PLATFORM_IOS.into(),
            self.ios.clone() as Arc<dyn PushProvider>,
        );
        self.push = Arc::new(PushService::new(cfg).expect("restarted push service"));
    }

    pub(crate) fn now_ms(&self) -> i64 {
        self.clock.now_ms()
    }

    pub(crate) async fn request(
        &self,
        method: Method,
        path: &str,
        body: Vec<u8>,
        headers: &[(&str, String)],
    ) -> (u16, String, HeaderMap) {
        let mut b = Request::builder().method(method).uri(path);
        for (k, v) in headers {
            b = b.header(*k, v.as_str());
        }
        let req = b.body(Full::new(Bytes::from(body))).unwrap();
        let resp = serve_push(Some(&self.push), &self.gate, req, self.peer).await;
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&body).into_owned(), headers)
    }

    fn auth(ent: &str) -> Vec<(&'static str, String)> {
        let mut h = vec![("content-type", "application/json".to_string())];
        if !ent.is_empty() {
            h.push(("authorization", format!("Bearer {ent}")));
        }
        h
    }

    pub(crate) async fn put_raw(&self, device: &str, body: Vec<u8>, ent: &str) -> (u16, String) {
        let (c, b, _) = self
            .request(
                Method::PUT,
                &format!("/v1/push/devices/{device}"),
                body,
                &Self::auth(ent),
            )
            .await;
        (c, b)
    }

    pub(crate) async fn put(&self, r: &RegReq, ent: &str) -> (u16, String) {
        self.put_raw(&r.device_id, r.to_json(), ent).await
    }

    pub(crate) async fn del(
        &self,
        id: &PenIdentity,
        account: &str,
        device: &str,
        ts: i64,
        ent: &str,
    ) -> (u16, String) {
        let sig = id
            .sign_ed25519(&push_unregister_message(device, account, ts))
            .unwrap();
        let mut h = vec![
            ("x-pen-account-id", account.to_string()),
            ("x-pen-timestamp", ts.to_string()),
            ("x-pen-signature", b64(&sig)),
            ("x-pen-sign-pub", id.sign_pub_b64()),
        ];
        if !ent.is_empty() {
            h.push(("authorization", format!("Bearer {ent}")));
        }
        let (c, b, _) = self
            .request(
                Method::DELETE,
                &format!("/v1/push/devices/{device}"),
                Vec::new(),
                &h,
            )
            .await;
        (c, b)
    }

    pub(crate) async fn notify_raw(&self, body: Vec<u8>, ent: &str) -> (u16, String) {
        let (c, b, _) = self
            .request(Method::POST, "/v1/push/notify", body, &Self::auth(ent))
            .await;
        (c, b)
    }

    pub(crate) async fn notify(&self, q: &PushNotifyRequest, ent: &str) -> (u16, PushNotifyResult) {
        let (code, body) = self.notify_raw(q.to_json(), ent).await;
        let res = if code == 202 {
            PushNotifyResult::from_json(body.as_bytes()).expect("notify result")
        } else {
            PushNotifyResult::default()
        };
        (code, res)
    }

    /// Go's `registerDevice`.
    pub(crate) async fn register_device(
        &self,
        phone: &PenIdentity,
        device: &str,
        platform: &str,
        token: &str,
    ) {
        let ent = self.gate.ent(ACCT, "", &["client"]);
        let r = signed_reg(
            phone,
            ACCT,
            device,
            platform,
            token,
            "production",
            self.now_ms(),
        );
        let (code, body) = self.put(&r, &ent).await;
        assert_eq!(code, 200, "register {device}: {body}");
    }
}

/// Polls `cond` every millisecond until it holds, failing after [`PUSH_WAIT`].
pub(crate) async fn wait_for(what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + PUSH_WAIT;
    while !cond() {
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}
