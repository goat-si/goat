//! P3-D push over a real loopback HTTP/1 connection: `serve_push` with hyper's `Incoming` bodies, the public
//! `PushService` API (new, stats, enabled, close) and a restart from its store. The provider and the entitlement
//! verifier are fakes; nothing leaves 127.0.0.1.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use bytes::Bytes;
use futures_util::future::BoxFuture;
use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_relay::extensions::push::http::{
    PushNotifyRequest, push_register_message, push_unregister_message, serve_push,
};
use goat2_pen_relay::extensions::push::service::{PushConfig, PushNotifyResult, PushService};
use goat2_pen_relay::extensions::push::{
    PushMessage, PushOutcome, PushProvider, PushProviderError, PushTarget,
};
use goat2_pen_relay::extensions::{EntitlementGate, EntitlementRefusal, Grant};
use goat2_pen_relay::{Peer, SystemClock};
use http_body_util::{BodyExt, Full};
use hyper::http::request::Parts;
use hyper::{Method, Request};
use hyper_util::rt::TokioIo;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

struct Recorder(mpsc::UnboundedSender<(PushTarget, PushMessage)>);

impl PushProvider for Recorder {
    fn send<'a>(
        &'a self,
        target: &'a PushTarget,
        message: &'a PushMessage,
    ) -> BoxFuture<'a, Result<PushOutcome, PushProviderError>> {
        let _ = self.0.send((target.clone(), message.clone()));
        Box::pin(async { Ok(PushOutcome::Delivered) })
    }
}

struct TestGrant {
    account: String,
    node: String,
    scope: String,
}

impl Grant for TestGrant {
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
        true
    }
    fn has_scope(&self, scope: &str) -> bool {
        scope == self.scope
    }
    fn allows_scope(&self, scopes: &[&str]) -> bool {
        scopes.contains(&self.scope.as_str())
    }
    fn has_uplink_scope(&self) -> bool {
        self.scope == "uplink"
    }
    fn has_client_scope(&self) -> bool {
        self.scope == "client" || self.scope == "uplink"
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

#[derive(Default)]
struct TestGate {
    grants: Mutex<HashMap<String, Arc<TestGrant>>>,
}

impl TestGate {
    fn ent(&self, account: &str, node: &str, scope: &str) -> String {
        let mut g = self.grants.lock().unwrap();
        let token = format!("tok-{}", g.len());
        g.insert(
            token.clone(),
            Arc::new(TestGrant {
                account: account.into(),
                node: node.into(),
                scope: scope.into(),
            }),
        );
        token
    }
}

impl EntitlementGate for TestGate {
    fn configured(&self) -> bool {
        true
    }
    fn token(&self, req: &Parts) -> String {
        req.headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .unwrap_or("")
            .to_string()
    }
    fn verify(
        &self,
        _req: &Parts,
        _peer: Peer,
        token: &str,
    ) -> Result<Arc<dyn Grant>, EntitlementRefusal> {
        match self.grants.lock().unwrap().get(token) {
            Some(g) => Ok(g.clone()),
            None => Err(EntitlementRefusal::Invalid),
        }
    }
    fn multi_tenant(&self) -> bool {
        false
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
        "ws://127.0.0.1".into()
    }
}

type Shared = Arc<Mutex<Option<Arc<PushService>>>>;

/// Serves `serve_push` on a loopback listener; the push service can be swapped (a restart) between requests.
async fn serve(push: Shared, gate: Arc<TestGate>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((stream, remote)) = listener.accept().await else {
                return;
            };
            let (push, gate) = (push.clone(), gate.clone());
            tokio::spawn(async move {
                let svc = hyper::service::service_fn(move |req| {
                    let (push, gate) = (push.lock().unwrap().clone(), gate.clone());
                    async move {
                        let peer = Peer { remote, tls: false };
                        Ok::<_, Infallible>(serve_push(push.as_ref(), &*gate, req, peer).await)
                    }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), svc)
                    .await;
            });
        }
    });
    addr
}

async fn call(
    addr: SocketAddr,
    method: Method,
    path: &str,
    body: Vec<u8>,
    headers: &[(&str, String)],
) -> (u16, String) {
    let stream = TcpStream::connect(addr).await.unwrap();
    let (mut send, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .unwrap();
    tokio::spawn(conn);
    let mut b = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "127.0.0.1");
    for (k, v) in headers {
        b = b.header(*k, v.as_str());
    }
    let resp = send
        .send_request(b.body(Full::new(Bytes::from(body))).unwrap())
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8_lossy(&body).into_owned())
}

fn now_ms() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

fn register_body(phone: &PenIdentity, account: &str, device: &str, ts: i64) -> Vec<u8> {
    let token = "a1b2c3d4";
    let sig = phone
        .sign_ed25519(&push_register_message(
            device,
            account,
            "ios",
            token,
            "production",
            ts,
        ))
        .unwrap();
    format!(
        r#"{{"deviceId":"{device}","accountId":"{account}","platform":"ios","pushToken":"{token}","environment":"production","signPub":"{}","noisePub":"{}","ts":{ts},"proof":"{}"}}"#,
        phone.sign_pub_b64(),
        phone.noise_pub_b64(),
        encode_b64url(&sig)
    )
    .into_bytes()
}

fn service(
    store: &std::path::Path,
    tx: mpsc::UnboundedSender<(PushTarget, PushMessage)>,
) -> Arc<PushService> {
    let mut providers: HashMap<String, Arc<dyn PushProvider>> = HashMap::new();
    providers.insert("ios".into(), Arc::new(Recorder(tx)));
    Arc::new(
        PushService::new(PushConfig {
            providers,
            store_path: Some(store.to_path_buf()),
            clock: Arc::new(SystemClock),
            ..PushConfig::default()
        })
        .unwrap(),
    )
}

#[tokio::test]
async fn p3d_push_over_loopback_http() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("push.json");
    let (tx, mut rx) = mpsc::unbounded_channel();
    let push: Shared = Arc::new(Mutex::new(Some(service(&store, tx.clone()))));
    let gate = Arc::new(TestGate::default());
    let addr = serve(push.clone(), gate.clone()).await;
    let (phone, host) = (
        PenIdentity::generate().unwrap(),
        PenIdentity::generate().unwrap(),
    );
    let account = "acct_loopback";
    let auth = |t: String| vec![("authorization", format!("Bearer {t}"))];

    let ts = now_ms();
    let (code, body) = call(
        addr,
        Method::PUT,
        "/v1/push/devices/dev-1",
        register_body(&phone, account, "dev-1", ts),
        &auth(gate.ent(account, "", "client")),
    )
    .await;
    assert_eq!(code, 200, "{body}");
    assert!(
        body.starts_with(r#"{"registered":true,"registeredAtMs":"#),
        "{body}"
    );

    let mut q = PushNotifyRequest {
        account_id: account.into(),
        event_id: "ev-1".into(),
        kind: "needs_you".into(),
        ts_ms: now_ms(),
        pub_key: host.sign_pub_b64(),
        ..PushNotifyRequest::default()
    };
    q.signature = encode_b64url(&host.sign_ed25519(&q.signed_message()).unwrap());
    let host_ent = gate.ent(account, &host.node_id(), "uplink");
    let (code, body) = call(
        addr,
        Method::POST,
        "/v1/push/notify",
        q.to_json(),
        &auth(host_ent.clone()),
    )
    .await;
    assert_eq!(code, 202, "{body}");
    assert_eq!(
        PushNotifyResult::from_json(body.as_bytes())
            .unwrap()
            .accepted,
        1
    );
    let (target, msg) = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (
            target.token.as_str(),
            msg.body.as_str(),
            msg.event_id.as_str()
        ),
        ("a1b2c3d4", "Needs your attention", "ev-1")
    );

    // Body limits hold on a streamed connection too.
    let (code, body) = call(
        addr,
        Method::POST,
        "/v1/push/notify",
        vec![b' '; 65 << 10],
        &auth(host_ent.clone()),
    )
    .await;
    assert_eq!((code, body.as_str()), (413, "body too large\n"));

    // Close writes the store; a restarted service still knows the device and the event.
    let old = push.lock().unwrap().take().unwrap();
    assert!(old.enabled("ios") && !old.enabled("android"));
    old.close().await.unwrap();
    assert_eq!(
        call(
            addr,
            Method::POST,
            "/v1/push/notify",
            q.to_json(),
            &auth(host_ent.clone())
        )
        .await
        .0,
        404,
        "no service"
    );
    let restarted = service(&store, tx);
    assert_eq!(restarted.stats().registered, 1);
    *push.lock().unwrap() = Some(restarted.clone());
    let (code, body) = call(
        addr,
        Method::POST,
        "/v1/push/notify",
        q.to_json(),
        &auth(host_ent),
    )
    .await;
    assert_eq!(code, 202);
    assert_eq!(
        PushNotifyResult::from_json(body.as_bytes())
            .unwrap()
            .duplicate,
        1
    );

    let ts = now_ms().max(ts + 1);
    let sig = encode_b64url(
        &phone
            .sign_ed25519(&push_unregister_message("dev-1", account, ts))
            .unwrap(),
    );
    let mut h = auth(gate.ent(account, "", "client"));
    h.extend([
        ("x-pen-account-id", account.to_string()),
        ("x-pen-timestamp", ts.to_string()),
        ("x-pen-signature", sig),
        ("x-pen-sign-pub", phone.sign_pub_b64()),
    ]);
    assert_eq!(
        call(
            addr,
            Method::DELETE,
            "/v1/push/devices/dev-1",
            Vec::new(),
            &h
        )
        .await,
        (204, String::new())
    );
    assert_eq!(restarted.stats().registered, 0);
    restarted.close().await.unwrap();
}
