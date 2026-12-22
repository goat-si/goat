use std::collections::HashMap;
use std::convert::Infallible;
use std::io::Write;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use bytes::Bytes;
use futures_util::future::BoxFuture;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::{Request, Response};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::oneshot;

use super::*;
use crate::hooks::NoHooks;
use crate::service::{Body, Peer};

fn body(s: String) -> Body {
    Full::new(Bytes::from(s))
        .map_err(|e: Infallible| match e {})
        .boxed()
}

/// What the fake core saw of its parts: the settings, whether push and a traffic log came, the verifier settings.
type Seen = (
    crate::Config,
    bool,
    bool,
    Option<EntitlementVerifierSettings>,
);

#[derive(Default)]
struct Core {
    closed: AtomicBool,
    /// Set when a /hang request reached the core.
    hung: Arc<AtomicBool>,
    parts: Mutex<Option<Seen>>,
}

impl RelayService for Core {
    fn serve(&self, req: Request<Incoming>, peer: Peer) -> BoxFuture<'static, Response<Body>> {
        let path = req.uri().path().to_owned();
        let hung = Arc::clone(&self.hung);
        Box::pin(async move {
            match path.as_str() {
                // Answers 101 and echoes the upgraded stream until the client closes it.
                "/upgrade" => {
                    tokio::spawn(async move {
                        if let Ok(up) = hyper::upgrade::on(req).await {
                            let mut io = hyper_util::rt::TokioIo::new(up);
                            let mut buf = [0u8; 64];
                            while let Ok(n) = io.read(&mut buf).await {
                                if n == 0 || io.write_all(&buf[..n]).await.is_err() {
                                    break;
                                }
                            }
                        }
                    });
                    Response::builder()
                        .status(101)
                        .header("connection", "upgrade")
                        .header("upgrade", "echo")
                        .body(body(String::new()))
                        .unwrap()
                }
                // Never answers.
                "/hang" => {
                    hung.store(true, Ordering::SeqCst);
                    std::future::pending().await
                }
                _ => Response::new(body(format!("public {path} tls={}", peer.tls))),
            }
        })
    }
    fn serve_admin(
        &self,
        req: Request<Incoming>,
        _peer: Peer,
    ) -> BoxFuture<'static, Response<Body>> {
        let path = req.uri().path().to_owned();
        let hung = Arc::clone(&self.hung);
        Box::pin(async move {
            if path == "/hang" {
                hung.store(true, Ordering::SeqCst);
                return std::future::pending().await;
            }
            Response::new(body(format!("admin {path}")))
        })
    }
    fn close(&self) -> BoxFuture<'static, ()> {
        self.closed.store(true, Ordering::SeqCst);
        Box::pin(async {})
    }
}

/// listen.go's caps reduced to a per-IP count.
struct PerIp {
    max: usize,
    held: Arc<Mutex<HashMap<std::net::IpAddr, usize>>>,
}

struct Held(
    std::net::IpAddr,
    Arc<Mutex<HashMap<std::net::IpAddr, usize>>>,
);

impl Drop for Held {
    fn drop(&mut self) {
        *self.1.lock().unwrap().entry(self.0).or_default() -= 1;
    }
}

impl Admission for PerIp {
    fn admit(&self, _stream: &TcpStream, remote: SocketAddr) -> Option<Box<dyn Send>> {
        let mut m = self.held.lock().unwrap();
        let n = m.entry(remote.ip()).or_default();
        if *n >= self.max {
            return None;
        }
        *n += 1;
        Some(Box::new(Held(remote.ip(), Arc::clone(&self.held))))
    }
}

#[derive(Default)]
struct Meter {
    changed: AtomicBool,
    writes: AtomicUsize,
    fail: AtomicBool,
}

impl MeterState for Meter {
    fn restore(&self, _saved: &[u8]) -> Result<(), String> {
        Ok(())
    }
    fn take_change(&self) -> bool {
        self.changed.swap(false, Ordering::SeqCst)
    }
    fn mark_changed(&self) {
        self.changed.store(true, Ordering::SeqCst);
    }
    fn write(&self, out: &mut dyn Write) -> std::io::Result<()> {
        if self.fail.load(Ordering::SeqCst) {
            return Err(std::io::Error::other("disk full"));
        }
        self.writes.fetch_add(1, Ordering::SeqCst);
        out.write_all(b"{}")
    }
}

struct Factory {
    core: Arc<Core>,
    max_per_ip: usize,
    meter: Option<Arc<Meter>>,
}

impl Factory {
    fn new() -> Self {
        Factory {
            core: Arc::new(Core::default()),
            max_per_ip: 100,
            meter: None,
        }
    }
}

impl RelayFactory for Factory {
    fn build(&self, parts: RelayParts) -> Result<BuiltRelay, Error> {
        *self.core.parts.lock().unwrap() = Some((
            parts.config.clone(),
            parts.push.is_some(),
            parts.traffic_log.is_some(),
            parts.entitlements.clone(),
        ));
        Ok(BuiltRelay {
            webhooks: None,
            service: self.core.clone(),
            admission: Arc::new(PerIp {
                max: self.max_per_ip,
                held: Arc::default(),
            }),
            meter: self.meter.clone().map(|m| m as Arc<dyn MeterState>),
        })
    }
}

fn logs() -> (LogSink, Arc<Mutex<Vec<String>>>) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&lines);
    (
        Arc::new(move |l: &str| sink.lock().unwrap().push(l.to_owned())),
        lines,
    )
}

fn no_env() -> Option<EnvReader> {
    Some(Arc::new(|_: &str| String::new()))
}

struct Running {
    addr: SocketAddr,
    stop: oneshot::Sender<()>,
    done: tokio::task::JoinHandle<Result<(), Error>>,
}

async fn start(mut opts: ServeOptions, factory: Arc<Factory>) -> Running {
    if opts.getenv.is_none() {
        opts.getenv = no_env();
    }
    let ln = listen("127.0.0.1:0").await.unwrap();
    let (stop, rx) = oneshot::channel::<()>();
    let (ready_tx, ready_rx) = oneshot::channel();
    let done = tokio::spawn(async move {
        serve_on(
            opts,
            ln,
            async move {
                let _ = rx.await;
            },
            move |a| {
                let _ = ready_tx.send(a);
            },
            Arc::new(NoHooks),
            factory.as_ref(),
        )
        .await
    });
    let addr = tokio::time::timeout(Duration::from_secs(10), ready_rx)
        .await
        .unwrap()
        .unwrap();
    Running { addr, stop, done }
}

async fn get(addr: SocketAddr, path: &str) -> String {
    let mut s = TcpStream::connect(addr).await.unwrap();
    s.write_all(format!("GET {path} HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut out = Vec::new();
    // A refused connection is closed at once (possibly reset); a served one answers. Either way the read ends.
    let ended = tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut out))
        .await
        .unwrap_or_else(|_| panic!("GET {path}: neither answered nor closed within 5 s"));
    // A connection refused at accept is closed at once, which the peer may see as a reset; any other read error is
    // a failure.
    if let Err(e) = ended {
        assert_eq!(
            e.kind(),
            std::io::ErrorKind::ConnectionReset,
            "GET {path}: {e}"
        );
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[tokio::test]
async fn p3d_a_plain_relay_serves_its_core_and_closes_it_at_shutdown() {
    let f = Arc::new(Factory::new());
    let (log, lines) = logs();
    let mut opts = ServeOptions::new("127.0.0.1:0", TlsMode::Plain);
    opts.traffic_log = Some(log);
    let r = start(opts, f.clone()).await;
    assert!(
        get(r.addr, "/healthz")
            .await
            .ends_with("public /healthz tls=false")
    );
    let (config, push, traffic_log, ents) = f.core.parts.lock().unwrap().clone().unwrap();
    assert!(!config.serve.disable_public_admin && !push && traffic_log && ents.is_none());
    r.stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), r.done)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(f.core.closed.load(Ordering::SeqCst));
    assert!(
        lines.lock().unwrap().is_empty(),
        "{:?}",
        lines.lock().unwrap()
    );
}

/// relaycmd_test.go TestConnectionsCountTowardTheCapsBeforeTheirRequestArrives, with the core's caps faked.
#[tokio::test]
async fn p3d_connections_count_toward_the_caps_before_their_request_arrives() {
    let mut f = Factory::new();
    f.max_per_ip = 1;
    let f = Arc::new(f);
    let r = start(ServeOptions::new("127.0.0.1:0", TlsMode::Plain), f.clone()).await;
    let silent = TcpStream::connect(r.addr).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        get(r.addr, "/x").await,
        "",
        "a second connection was served while the first had sent nothing"
    );
    drop(silent);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if get(r.addr, "/x").await.ends_with("public /x tls=false") {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the closed connection kept its place"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    r.stop.send(()).unwrap();
    r.done.await.unwrap().unwrap();
}

/// relaycmd_test.go TestRelayServeObserveMode (the serve half): the admin listener, the mode line, the key store.
#[tokio::test]
async fn p3d_admin_listener_entitlements_and_mode_line() {
    let f = Arc::new(Factory::new());
    let (log, lines) = logs();
    let dir = tempfile::tempdir().unwrap();
    let keys_file = dir.path().join("keys");
    let k = |n: u8| goat2_pen_proto::identity::encode_b64url(&[n; 32]);
    std::fs::write(&keys_file, format!("a={}\n", k(1))).unwrap();
    let (initial, digest) =
        super::super::keys::read_entitlement_keys(&[], Some(&keys_file)).unwrap();
    let mut opts = ServeOptions::new("127.0.0.1:0", TlsMode::Plain);
    opts.traffic_log = Some(log);
    opts.admin_listen = "127.0.0.1:0".into();
    let (admin_tx, admin_rx) = oneshot::channel();
    opts.admin_ready = Some(Box::new(move |a| {
        let _ = admin_tx.send(a);
    }));
    opts.entitlement = Some(EntitlementOptions {
        keys: initial,
        keys_digest: digest,
        key_flags: vec![],
        keys_file: Some(keys_file.clone()),
        issuer: "iss".into(),
        audience: "aud".into(),
        room: String::new(),
    });
    opts.key_reload_every = Duration::from_millis(20);
    let r = start(opts, f.clone()).await;
    let admin = admin_rx.await.unwrap();
    assert!(
        get(admin, "/revocations/push")
            .await
            .ends_with("admin /revocations/push")
    );
    let (config, _, _, ents) = f.core.parts.lock().unwrap().clone().unwrap();
    assert!(
        config.serve.disable_public_admin,
        "an admin listener takes the admin routes off the public one"
    );
    let ents = ents.unwrap();
    assert_eq!(
        (ents.issuer.as_str(), ents.expected_audience.as_str()),
        ("iss", "aud")
    );
    assert_eq!(ents.keys.lookup("a"), Some([1; 32]));
    std::fs::write(&keys_file, format!("b={}\n", k(2))).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while ents.keys.kids() != ["b"] {
        assert!(
            tokio::time::Instant::now() < deadline,
            "key rotation not picked up"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        lines.lock().unwrap().as_slice(),
        ["goat2-pen relay: entitlement mode observe (--allow-anonymous-uplink)"]
    );
    r.stop.send(()).unwrap();
    r.done.await.unwrap().unwrap();
}

#[tokio::test]
async fn p3d_the_meter_state_is_saved_at_start_while_running_and_at_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("meter.json");
    let meter = Arc::new(Meter::default());
    let mut f = Factory::new();
    f.meter = Some(meter.clone());
    let f = Arc::new(f);
    let (log, lines) = logs();
    let mut opts = ServeOptions::new("127.0.0.1:0", TlsMode::Plain);
    opts.config.accounting.meter.cap = 1 << 20;
    opts.meter_state = Some(state.clone());
    opts.meter_save_every = Duration::from_millis(30);
    opts.traffic_log = Some(log);
    let r = start(opts, f.clone()).await;
    assert_eq!(
        meter.writes.load(Ordering::SeqCst),
        1,
        "saved once at start"
    );
    meter.mark_changed();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while meter.writes.load(Ordering::SeqCst) < 2 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "a changed meter was not saved"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    meter.fail.store(true, Ordering::SeqCst);
    meter.mark_changed();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while lines.lock().unwrap().is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "a failed save was not logged"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        lines.lock().unwrap()[0],
        "goat2-pen relay: meter state not saved (kept in memory, tried again in 30ms): disk full"
    );
    r.stop.send(()).unwrap();
    let e = r.done.await.unwrap().unwrap_err();
    assert_eq!(
        e.to_string(),
        "meter state not saved at shutdown: disk full"
    );
    assert!(f.core.closed.load(Ordering::SeqCst));
}

#[tokio::test]
async fn p3d_start_up_failures_stop_before_ready_with_go_messages() {
    // A taken admin address.
    let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let busy_addr = busy.local_addr().unwrap().to_string();
    let run = |opts: ServeOptions| async move {
        let ln = listen("127.0.0.1:0").await.unwrap();
        let f = Factory::new();
        serve_on(
            opts,
            ln,
            async {},
            |_| panic!("ready after a failed start"),
            Arc::new(NoHooks),
            &f,
        )
        .await
        .unwrap_err()
        .to_string()
    };
    let mut o = ServeOptions::new("127.0.0.1:0", TlsMode::Plain);
    o.getenv = no_env();
    o.admin_listen = busy_addr.clone();
    let e = run(o).await;
    assert!(
        e.starts_with(&format!(
            "--admin-listen {busy_addr}: listen tcp {busy_addr}: bind: "
        )),
        "{e}"
    );
    // Static TLS files that do not exist.
    let mut o = ServeOptions::new(
        "127.0.0.1:0",
        TlsMode::Files {
            cert: "/nonexistent/c.pem".into(),
            key: "/nonexistent/k.pem".into(),
        },
    );
    o.getenv = no_env();
    assert!(run(o).await.starts_with("open /nonexistent/c.pem: "));
    // Half-configured push.
    let mut o = ServeOptions::new("127.0.0.1:0", TlsMode::Plain);
    o.getenv = Some(Arc::new(|k: &str| {
        if k == "PEN_FCM_PROJECT_ID" {
            "p".into()
        } else {
            String::new()
        }
    }));
    assert_eq!(
        run(o).await,
        "push: FCM push: PEN_FCM_PROJECT_ID needs PEN_FCM_CREDENTIALS_PATH"
    );
    // A state file the core cannot keep.
    let mut o = ServeOptions::new("127.0.0.1:0", TlsMode::Plain);
    o.getenv = no_env();
    o.meter_state = Some("/nonexistent/dir/meter.json".into());
    assert_eq!(
        run(o).await,
        "--meter-state: the relay core keeps no meter state"
    );
    // A taken public address.
    let e = listen(&busy_addr).await.unwrap_err().to_string();
    assert!(
        e.starts_with(&format!("listen tcp {busy_addr}: bind: ")),
        "{e}"
    );
    assert!(
        listen("nohost")
            .await
            .unwrap_err()
            .to_string()
            .starts_with("listen tcp nohost: address nohost: missing port in address")
    );
}

#[tokio::test]
async fn p3d_push_from_the_environment_reaches_the_core_and_warns_without_keys() {
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("push.json");
    let f = Arc::new(Factory::new());
    let (log, lines) = logs();
    let mut opts = ServeOptions::new("127.0.0.1:0", TlsMode::Plain);
    let store_s = store.to_str().unwrap().to_owned();
    opts.getenv = Some(Arc::new(move |k: &str| {
        if k == "PEN_PUSH_STORE_PATH" {
            store_s.clone()
        } else {
            String::new()
        }
    }));
    opts.traffic_log = Some(log);
    let r = start(opts, f.clone()).await;
    assert!(
        f.core.parts.lock().unwrap().as_ref().unwrap().1,
        "the push service did not reach the core"
    );
    r.stop.send(()).unwrap();
    r.done.await.unwrap().unwrap();
    assert_eq!(
        lines.lock().unwrap().as_slice(),
        [
            "goat2-pen relay: push on (apns=false fcm=false persistent=true)",
            "goat2-pen relay: push needs entitlement keys; without them every /v1/push request is refused",
        ]
    );
    assert!(store.exists());
}

#[tokio::test]
async fn p3d_static_tls_serves_through_the_core() {
    let ck = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (cf, kf) = (dir.path().join("c.pem"), dir.path().join("k.pem"));
    std::fs::write(&cf, ck.cert.pem()).unwrap();
    std::fs::write(&kf, ck.signing_key.serialize_pem()).unwrap();
    let f = Arc::new(Factory::new());
    let r = start(
        ServeOptions::new("127.0.0.1:0", TlsMode::Files { cert: cf, key: kf }),
        f,
    )
    .await;
    let mut roots = rustls::RootCertStore::empty();
    roots.add(ck.cert.der().clone()).unwrap();
    let client = rustls::ClientConfig::builder_with_provider(super::super::tls::provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let tcp = TcpStream::connect(r.addr).await.unwrap();
    let mut tls = tokio_rustls::TlsConnector::from(Arc::new(client))
        .connect(
            rustls_pki_types::ServerName::try_from("127.0.0.1").unwrap(),
            tcp,
        )
        .await
        .unwrap();
    tls.write_all(b"GET /x HTTP/1.1\r\nHost: h\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut out = Vec::new();
    let _ = tls.read_to_end(&mut out).await;
    assert!(String::from_utf8_lossy(&out).ends_with("public /x tls=true"));
    r.stop.send(()).unwrap();
    r.done.await.unwrap().unwrap();
}

#[tokio::test]
async fn p3d_a_wildcard_listen_takes_ipv4() {
    let ln = listen(":0").await.unwrap();
    let port = ln.local_addr().unwrap().port();
    let accept = tokio::spawn(async move { ln.accept().await.map(|_| ()) });
    TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    accept.await.unwrap().unwrap();
}

#[test]
fn p3d_durations_print_as_go() {
    for (d, want) in [
        (Duration::from_secs(60), "1m0s"),
        (Duration::from_secs(2), "2s"),
        (Duration::from_secs(3600), "1h0m0s"),
        (Duration::from_millis(250), "250ms"),
        (Duration::from_millis(1500), "1.5s"),
        (Duration::from_secs(90), "1m30s"),
        (Duration::ZERO, "0s"),
    ] {
        assert_eq!(go_duration(d), want);
    }
}

async fn upgrade(addr: SocketAddr) -> TcpStream {
    let mut c = TcpStream::connect(addr).await.unwrap();
    c.write_all(
        b"GET /upgrade HTTP/1.1\r\nHost: h\r\nConnection: upgrade\r\nUpgrade: echo\r\n\r\n",
    )
    .await
    .unwrap();
    let mut head = vec![0u8; 512];
    let n = tokio::time::timeout(Duration::from_secs(5), c.read(&mut head))
        .await
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&head[..n]).starts_with("HTTP/1.1 101"));
    c
}

/// listen.go's `capConn`: an upgraded socket keeps its place in the caps until it closes.
#[tokio::test]
async fn p3d_an_upgraded_socket_holds_its_place_in_the_caps() {
    let mut f = Factory::new();
    f.max_per_ip = 1;
    let f = Arc::new(f);
    let r = start(ServeOptions::new("127.0.0.1:0", TlsMode::Plain), f.clone()).await;
    let mut up = upgrade(r.addr).await;
    assert_eq!(
        get(r.addr, "/x").await,
        "",
        "a second connection was served while the upgraded one was open"
    );
    up.write_all(b"ping").await.unwrap();
    let mut buf = [0u8; 4];
    tokio::time::timeout(Duration::from_secs(5), up.read_exact(&mut buf))
        .await
        .expect("the upgraded socket did not echo")
        .unwrap();
    assert_eq!(&buf, b"ping");
    drop(up);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if get(r.addr, "/x").await.ends_with("public /x tls=false") {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the closed socket kept its place"
        );
        // discipline-allow: test-fixed-sleep poll interval inside a bounded deadline loop
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    r.stop.send(()).unwrap();
    r.done.await.unwrap().unwrap();
}

/// Go's `Shutdown` context: a request that never ends is dropped when the grace period runs out, and serving
/// returns.
#[tokio::test]
async fn p3d_shutdown_drops_what_is_still_open_after_the_grace_period() {
    let f = Arc::new(Factory::new());
    let mut opts = ServeOptions::new("127.0.0.1:0", TlsMode::Plain);
    opts.shutdown_grace = Duration::from_millis(200);
    let r = start(opts, f.clone()).await;
    let mut hung = TcpStream::connect(r.addr).await.unwrap();
    hung.write_all(b"GET /hang HTTP/1.1\r\nHost: h\r\n\r\n")
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !f.core.hung.load(Ordering::SeqCst) {
        assert!(tokio::time::Instant::now() < deadline);
        // discipline-allow: test-fixed-sleep poll interval inside a bounded deadline loop
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let stopped = tokio::time::Instant::now();
    r.stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), r.done)
        .await
        .expect("serving did not return after the grace period")
        .unwrap()
        .unwrap();
    let mut out = Vec::new();
    let read = tokio::time::timeout(Duration::from_secs(5), hung.read_to_end(&mut out)).await;
    assert!(read.is_ok(), "the hung connection was left open");
    assert!(
        stopped.elapsed() >= Duration::from_millis(150),
        "the request in flight got no grace period"
    );
    assert!(out.is_empty());
}

#[test]
fn p3d_accept_errors_split_as_go_temporary() {
    use std::io::{Error as IoError, ErrorKind};
    assert!(temporary_accept_error(&IoError::from(
        ErrorKind::ConnectionAborted
    )));
    assert!(temporary_accept_error(&IoError::from_raw_os_error(24)));
    assert!(!temporary_accept_error(&IoError::from(
        ErrorKind::InvalidInput
    )));
    assert!(!temporary_accept_error(&IoError::from_raw_os_error(9)));
}

/// Review round 2: the admin listener still busy past the grace period while the public loop already ended must not
/// await the public loop twice.
#[tokio::test]
async fn p3d_a_busy_admin_listener_past_the_grace_period_ends_serving_cleanly() {
    let f = Arc::new(Factory::new());
    let mut opts = ServeOptions::new("127.0.0.1:0", TlsMode::Plain);
    opts.shutdown_grace = Duration::from_millis(200);
    opts.admin_listen = "127.0.0.1:0".into();
    let (admin_tx, admin_rx) = oneshot::channel();
    opts.admin_ready = Some(Box::new(move |a| {
        let _ = admin_tx.send(a);
    }));
    let r = start(opts, f.clone()).await;
    let admin = admin_rx.await.unwrap();
    // A request the admin handler never answers keeps the admin listener busy past the grace period.
    let mut hung = TcpStream::connect(admin).await.unwrap();
    hung.write_all(b"GET /hang HTTP/1.1\r\nHost: h\r\n\r\n")
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !f.core.hung.load(Ordering::SeqCst) {
        assert!(tokio::time::Instant::now() < deadline);
        // discipline-allow: test-fixed-sleep poll interval inside a bounded deadline loop
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    r.stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), r.done)
        .await
        .expect("serving did not return")
        .expect("serving panicked")
        .unwrap();
}
