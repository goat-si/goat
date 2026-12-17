//! Real-server gate for the svc core (L2-B): a real `goat2-pen relay serve` with `--enable-v2-tunnel` ON and OFF, a
//! Rust test node holding a real uplink (Ed25519 challenge, mux frames, acks) that serves HTTP/1.1 with Range on every
//! relay session, and the phone side under test: [Tunnels] (v2 tunnel and the 404 fallback to v1), [HttpPool] over
//! relay sessions (2 live / 1 idle / idle age and sleep), owner generations, and the [MediaProxy] streaming Range
//! requests.
//!
//! The sessions carry raw HTTP (no Noise): Noise over relay sessions is proven by the Rust-to-Go harnesses; this gate
//! proves tunnel, fallback, pool and proxy against the real relay.
#![cfg(unix)]

use futures_util::{SinkExt, StreamExt};
use goat2_mobile_transport::pen::identity::PenIdentity;
use goat2_mobile_transport::pen::wire::{
    FRAME_CLOSE, FRAME_DATA, FRAME_OPEN, MuxFrame, RelayAckTracker, challenge_message, close_code,
    relay_origin,
};
use goat2_mobile_transport::svc::http_pool::{
    DialFence, HttpPool, PoolConfig, PoolDialer, PoolError, PoolIo, PoolRequest, PoolTarget,
    PooledResponse, RequestBody,
};
use goat2_mobile_transport::svc::media_proxy::{MediaProxy, MediaProxyConfig, PoolUpstream};
use goat2_mobile_transport::svc::owner_gen::OwnerRegistry;
use goat2_mobile_transport::svc::tunnel_v2::{
    ProbeOutcome, RelayConn, TunnelConfig, Tunnels, relay_io,
};
use goat2_mobile_transport::svc::{BoxFuture, Cancel, ClockReading, SvcClock, SystemSvcClock};
use http_body_util::{BodyExt, Empty, Full};
use hyper::body::{Bytes, Incoming};
use hyper::header::{self, HeaderValue};
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use std::collections::HashMap;
use std::convert::Infallible;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

const FILE_LEN: usize = 300_000;

fn file_bytes() -> Vec<u8> {
    (0..FILE_LEN).map(|i| (i * 31 % 251) as u8).collect()
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

/// Builds `goat2-pen` from this checkout once per test binary.
fn goat2_pen() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("goat2-pen-l2b");
        let status = Command::new("go")
            .current_dir(repo_root().join("pen"))
            .args(["build", "-o", out.to_str().expect("utf8 path"), "."])
            .status()
            .expect("invoke go build for goat2-pen");
        assert!(status.success(), "go build goat2-pen failed");
        out
    })
    .clone()
}

/// One `goat2-pen relay serve --plain` process, killed on drop.
struct Relay {
    child: Child,
    addr: String,
}

impl Relay {
    fn spawn(v2: bool) -> Self {
        Self::spawn_at("127.0.0.1:0", v2)
    }

    fn spawn_at(listen: &str, v2: bool) -> Self {
        let home = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("l2b-relay-home");
        std::fs::create_dir_all(&home).expect("relay scratch home");
        let mut args = vec!["relay", "serve", "--plain", "--listen", listen];
        if v2 {
            args.push("--enable-v2-tunnel");
        }
        // A scrubbed environment: the relay never sees this process's host identity.
        let mut child = Command::new(goat2_pen())
            .args(&args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", &home)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn goat2-pen relay serve");
        let stdout = child.stdout.take().expect("relay stdout");
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok() {
                let _ = tx.send(line);
            }
            let mut rest = String::new();
            while matches!(reader.read_line(&mut rest), Ok(n) if n > 0) {
                rest.clear();
            }
        });
        // The relay proves it started (its listening line) before any scenario deadline is armed.
        let line = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("relay did not report its address within 10 s");
        let addr = line
            .strip_prefix("goat2-pen relay listening on ")
            .and_then(|r| r.split_whitespace().next())
            .unwrap_or_else(|| panic!("unexpected relay line {line:?}"))
            .to_owned();
        Self { child, addr }
    }

    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
struct NodeLog {
    opens: AtomicUsize,
    closes: AtomicUsize,
    requests: Mutex<Vec<(String, Option<String>)>>,
}

/// A node with a real uplink: it answers the relay's challenge and serves HTTP on each session.
struct TestNode {
    node_id: String,
    noise_pub: String,
    log: Arc<NodeLog>,
}

impl TestNode {
    async fn start(relay: &Relay) -> TestNode {
        Self::start_as(
            relay,
            Arc::new(PenIdentity::generate().expect("node identity")),
        )
        .await
    }

    async fn start_as(relay: &Relay, id: Arc<PenIdentity>) -> TestNode {
        let node_id = id.node_id();
        let ws_url = format!("ws://{}/v1/node/{node_id}", relay.addr);
        let (ws, _) = tokio_tungstenite::connect_async(ws_url.as_str())
            .await
            .expect("uplink upgrade");
        let (mut sink, mut stream) = ws.split();
        let challenge = loop {
            match stream
                .next()
                .await
                .expect("challenge")
                .expect("challenge read")
            {
                Message::Binary(b) => break b.to_vec(),
                Message::Close(f) => panic!("uplink closed before the challenge: {f:?}"),
                _ => continue,
            }
        };
        assert_eq!(challenge.len(), 32, "relay challenge is 32 bytes");
        let origin = relay_origin(&ws_url).expect("relay origin");
        let msg = challenge_message(&origin, &node_id, &challenge);
        let sig = id.sign_ed25519(&msg).expect("sign challenge");
        let mut answer = id.sign_pub().to_vec();
        answer.extend_from_slice(&sig);
        sink.send(Message::Binary(answer.into()))
            .await
            .expect("send auth");
        // The relay reads in order: its pong to a ping sent after the answer proves the answer was taken.
        sink.send(Message::Text("ping".into())).await.expect("ping");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let m = tokio::time::timeout_at(deadline, stream.next())
                .await
                .expect("uplink ready within 10 s")
                .expect("uplink open")
                .expect("uplink read");
            match m {
                Message::Text(t) if t.as_str() == "pong" => break,
                Message::Close(f) => panic!("uplink refused: {f:?}"),
                _ => {}
            }
        }

        let log = Arc::new(NodeLog::default());
        let (out_tx, mut out_rx) = mpsc::unbounded_channel::<Message>();
        tokio::spawn(async move {
            let mut ping = tokio::time::interval(Duration::from_secs(20));
            loop {
                let m = tokio::select! {
                    m = out_rx.recv() => match m { Some(m) => m, None => return },
                    _ = ping.tick() => Message::Text("ping".into()),
                };
                if sink.send(m).await.is_err() {
                    return;
                }
            }
        });
        let log2 = Arc::clone(&log);
        tokio::spawn(async move {
            let mut sessions: HashMap<u32, mpsc::UnboundedSender<Vec<u8>>> = HashMap::new();
            let mut acks = RelayAckTracker::default();
            while let Some(Ok(m)) = stream.next().await {
                match m {
                    Message::Text(t) if t.as_str() == "ping" => {
                        let _ = out_tx.send(Message::Text("pong".into()));
                    }
                    Message::Binary(b) => {
                        if let Some(a) = acks.on_binary_received(b.len() as u64) {
                            let _ = out_tx.send(Message::Text(a.into()));
                        }
                        let f = MuxFrame::decode(&b).expect("relay frame");
                        match f.frame_type {
                            FRAME_OPEN => {
                                log2.opens.fetch_add(1, Ordering::SeqCst);
                                let tx = serve_session(f.sid, out_tx.clone(), Arc::clone(&log2));
                                sessions.insert(f.sid, tx);
                            }
                            FRAME_DATA => {
                                if let Some(tx) = sessions.get(&f.sid) {
                                    let _ = tx.send(f.payload);
                                }
                            }
                            FRAME_CLOSE => {
                                log2.closes.fetch_add(1, Ordering::SeqCst);
                                sessions.remove(&f.sid);
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        });
        TestNode {
            node_id,
            noise_pub: id.noise_pub_b64(),
            log,
        }
    }

    fn target(&self) -> PoolTarget {
        PoolTarget {
            phone_key: "phone-key".into(),
            node_id: self.node_id.clone(),
            node_noise_pub: self.noise_pub.clone(),
            service: "goat2".into(),
        }
    }

    fn opens(&self) -> usize {
        self.log.opens.load(Ordering::SeqCst)
    }

    fn closes(&self) -> usize {
        self.log.closes.load(Ordering::SeqCst)
    }

    fn saw_request(&self, path: &str, range: Option<&str>) -> bool {
        lock(&self.log.requests)
            .iter()
            .any(|(p, r)| p == path && r.as_deref() == range)
    }
}

/// Bridges one relay session to an HTTP/1.1 server; returns the sender of the session's incoming messages.
fn serve_session(
    sid: u32,
    out: mpsc::UnboundedSender<Message>,
    log: Arc<NodeLog>,
) -> mpsc::UnboundedSender<Vec<u8>> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let (mut ours, theirs) = tokio::io::duplex(256 * 1024);
    tokio::spawn(async move {
        let svc = hyper::service::service_fn(move |req| app(req, Arc::clone(&log)));
        let _ = hyper::server::conn::http1::Builder::new()
            .serve_connection(TokioIo::new(theirs), svc)
            .await;
    });
    tokio::spawn(async move {
        let mut buf = vec![0u8; 60 * 1024];
        loop {
            tokio::select! {
                m = rx.recv() => match m {
                    Some(bytes) => {
                        if ours.write_all(&bytes).await.is_err() {
                            break;
                        }
                    }
                    // The client closed the session.
                    None => return,
                },
                n = ours.read(&mut buf) => match n {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let f = MuxFrame::data(sid, buf[..n].to_vec());
                        let _ = out.send(Message::Binary(f.encode().into()));
                    }
                },
            }
        }
        let _ = out.send(Message::Binary(
            MuxFrame::close(sid, close_code::NORMAL).encode().into(),
        ));
    });
    tx
}

fn full(status: StatusCode, body: impl Into<Bytes>) -> Response<Full<Bytes>> {
    let mut r = Response::new(Full::new(body.into()));
    *r.status_mut() = status;
    r
}

async fn app(
    req: Request<Incoming>,
    log: Arc<NodeLog>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let range = req
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    lock(&log.requests).push((req.uri().path().to_owned(), range.clone()));
    let resp = match req.uri().path() {
        "/hello" => full(StatusCode::OK, "hello"),
        "/slow" => {
            // discipline-allow: test-fixed-sleep the node's response delay that keeps a session busy; nothing waits on it
            tokio::time::sleep(Duration::from_millis(400)).await;
            full(StatusCode::OK, "slow")
        }
        "/file.bin" => {
            let data = file_bytes();
            let (status, body, content_range) = match range.as_deref().and_then(parse_range) {
                Some((a, b)) => {
                    let b = b.min(FILE_LEN - 1);
                    (
                        StatusCode::PARTIAL_CONTENT,
                        data[a..=b].to_vec(),
                        Some(format!("bytes {a}-{b}/{FILE_LEN}")),
                    )
                }
                None => (StatusCode::OK, data, None),
            };
            let mut r = full(status, body);
            let h = r.headers_mut();
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static("video/mp4"));
            h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            h.insert(header::ETAG, HeaderValue::from_static("\"v1\""));
            h.insert(
                header::SET_COOKIE,
                HeaderValue::from_static("node-secret=1"),
            );
            if let Some(cr) = content_range {
                h.insert(header::CONTENT_RANGE, HeaderValue::from_str(&cr).unwrap());
            }
            r
        }
        _ => full(StatusCode::NOT_FOUND, "missing"),
    };
    Ok(resp)
}

fn parse_range(v: &str) -> Option<(usize, usize)> {
    let (a, b) = v.strip_prefix("bytes=")?.split_once('-')?;
    let a: usize = a.parse().ok()?;
    let b: usize = if b.is_empty() {
        FILE_LEN - 1
    } else {
        b.parse().ok()?
    };
    (a <= b && a < FILE_LEN).then_some((a, b))
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// One GET over a relay session.
async fn get_over(conn: RelayConn, node_id: &str, path: &str) -> (StatusCode, Bytes) {
    let io = relay_io(conn);
    let (mut sender, conn) =
        hyper::client::conn::http1::handshake::<_, Empty<Bytes>>(TokioIo::new(io))
            .await
            .expect("client handshake");
    tokio::spawn(conn);
    let req = Request::get(path)
        .header(header::HOST, node_id)
        .body(Empty::new())
        .unwrap();
    let resp = tokio::time::timeout(Duration::from_secs(10), sender.send_request(req))
        .await
        .expect("response within 10 s")
        .expect("response");
    let status = resp.status();
    let body = resp.into_body().collect().await.expect("body").to_bytes();
    (status, body)
}

async fn eventually(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ok() {
        // discipline-allow: test-wall-clock bounded poll of a condition (10 s deadline), the pattern the rule asks for
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        // discipline-allow: test-fixed-sleep poll interval of the bounded condition wait above
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The pool's dialer for this gate: a relay session through [Tunnels], fenced like the production dialer (checked
/// right before the network and right before the session is confirmed).
struct RelayDialer {
    tunnels: Tunnels,
    relay: String,
}

impl PoolDialer for RelayDialer {
    fn dial(
        &self,
        target: PoolTarget,
        fence: DialFence,
    ) -> BoxFuture<'static, Result<Box<dyn PoolIo>, PoolError>> {
        let tunnels = self.tunnels.clone();
        let relay = self.relay.clone();
        Box::pin(async move {
            let stop = |f: &DialFence| {
                if f.is_retired() {
                    PoolError::Retired
                } else {
                    PoolError::Canceled
                }
            };
            if fence.is_canceled() {
                return Err(stop(&fence));
            }
            let conn = tunnels
                .dial(&relay, &target.node_id, false, &Cancel::new())
                .await
                .map_err(|e| PoolError::Dial {
                    code: e.close_code(),
                    message: e.to_string(),
                })?;
            if fence.is_canceled() {
                conn.close(close_code::NORMAL).await;
                return Err(stop(&fence));
            }
            Ok(Box::new(relay_io(conn)) as Box<dyn PoolIo>)
        })
    }
}

fn get_req(path: &str) -> PoolRequest {
    PoolRequest {
        method: Method::GET,
        path: path.into(),
        headers: Default::default(),
        body: RequestBody::Empty,
    }
}

async fn read_all(resp: &mut PooledResponse) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(c) = resp.body.chunk().await {
        out.extend_from_slice(&c.expect("body chunk"));
    }
    out
}

/// Both clocks, shifted by the test (idle age and device sleep).
struct ShiftClock {
    base: SystemSvcClock,
    shift: Mutex<(Duration, Duration)>,
}

impl ShiftClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            base: SystemSvcClock::new(),
            shift: Mutex::new((Duration::ZERO, Duration::ZERO)),
        })
    }

    fn advance(&self, mono: Duration, wall: Duration) {
        let mut s = lock(&self.shift);
        s.0 += mono;
        s.1 += wall;
    }
}

impl SvcClock for ShiftClock {
    fn now(&self) -> ClockReading {
        let now = self.base.now();
        let s = *lock(&self.shift);
        ClockReading {
            mono: now.mono + s.0,
            wall: now.wall + s.1,
        }
    }
}

fn pool_over(
    relay: &Relay,
    tunnels: &Tunnels,
    clock: Arc<dyn SvcClock>,
    owners: Option<&OwnerRegistry>,
) -> HttpPool {
    let dialer = Arc::new(RelayDialer {
        tunnels: tunnels.clone(),
        relay: relay.url(),
    });
    HttpPool::new(
        dialer,
        PoolConfig {
            clock,
            ..PoolConfig::default()
        },
        owners,
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v2_on_sessions_share_one_tunnel_and_a_background_probe_switches_from_v1() {
    let relay = Relay::spawn(true);
    let node = TestNode::start(&relay).await;
    let url = relay.url();

    let tunnels = Tunnels::default();
    assert_eq!(
        tunnels.probe(&url, &node.node_id, false).await,
        ProbeOutcome::Supported
    );
    assert!(tunnels.supported(&url));
    let mut conns = Vec::new();
    for _ in 0..3 {
        let c = tunnels
            .dial(&url, &node.node_id, false, &Cancel::new())
            .await
            .expect("dial");
        assert!(
            c.is_tunnel(),
            "a supported relay carries the session on its tunnel"
        );
        conns.push(c);
    }
    for c in conns {
        let (status, body) = get_over(c, &node.node_id, "/hello").await;
        assert_eq!((status, &body[..]), (StatusCode::OK, &b"hello"[..]));
    }
    let stats = tunnels.stats();
    assert_eq!(
        stats.tunnel_upgrades, 1,
        "three sessions, one tunnel socket: {stats:?}"
    );
    assert_eq!(stats.socket_upgrades, 0, "{stats:?}");
    assert_eq!(stats.tunnel_sessions, 3, "{stats:?}");
    assert_eq!(node.opens(), 3, "the node saw one OPEN per session");

    // Without an explicit probe: the first dial takes a v1 socket at once and probes in the background; once the probe
    // passed, the next dial rides a tunnel.
    let auto = Tunnels::default();
    let first = auto
        .dial(&url, &node.node_id, false, &Cancel::new())
        .await
        .expect("first dial");
    assert!(
        !first.is_tunnel(),
        "an unknown relay never slows a dial: v1 socket"
    );
    let (status, _) = get_over(first, &node.node_id, "/hello").await;
    assert_eq!(status, StatusCode::OK);
    eventually("the background probe to find the tunnel", || {
        auto.supported(&url)
    })
    .await;
    let second = auto
        .dial(&url, &node.node_id, false, &Cancel::new())
        .await
        .expect("second dial");
    assert!(
        second.is_tunnel(),
        "after the probe the dial rides the tunnel"
    );
    let (status, _) = get_over(second, &node.node_id, "/hello").await;
    assert_eq!(status, StatusCode::OK);
    let stats = auto.stats();
    assert_eq!(
        (stats.socket_upgrades, stats.tunnel_upgrades),
        (1, 1),
        "{stats:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v2_off_answers_404_and_every_dial_falls_back_to_v1() {
    let relay = Relay::spawn(false);
    let node = TestNode::start(&relay).await;
    let url = relay.url();

    let tunnels = Tunnels::default();
    assert_eq!(
        tunnels.probe(&url, &node.node_id, false).await,
        ProbeOutcome::Unsupported,
        "the relay's switch is off: 404"
    );
    assert!(!tunnels.supported(&url));
    for _ in 0..2 {
        let c = tunnels
            .dial(&url, &node.node_id, false, &Cancel::new())
            .await
            .expect("dial");
        assert!(!c.is_tunnel(), "an unsupported relay gets a v1 socket");
        let (status, body) = get_over(c, &node.node_id, "/hello").await;
        assert_eq!((status, &body[..]), (StatusCode::OK, &b"hello"[..]));
    }
    let stats = tunnels.stats();
    assert_eq!(stats.tunnel_upgrades, 0, "{stats:?}");
    assert_eq!(stats.socket_upgrades, 2, "{stats:?}");
    assert_eq!(stats.tunnel_sessions, 0, "{stats:?}");
    assert_eq!(node.opens(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_relay_that_turned_its_tunnel_off_answers_404_and_the_dial_falls_back() {
    // Learn support on a relay with tunnels on, then restart it on the same address with tunnels off.
    let id = Arc::new(PenIdentity::generate().expect("node identity"));
    let relay_on = Relay::spawn(true);
    let addr = relay_on.addr.clone();
    let url = relay_on.url();
    let _node_on = TestNode::start_as(&relay_on, Arc::clone(&id)).await;
    let tunnels = Tunnels::default();
    assert_eq!(
        tunnels.probe(&url, &id.node_id(), false).await,
        ProbeOutcome::Supported
    );
    drop(relay_on);
    // The old tunnel died with the relay; a new one must be upgraded at the restarted relay.
    eventually("the dead tunnel to leave the set", || {
        tunnels.open_tunnels() == 0
    })
    .await;
    let relay_off = Relay::spawn_at(&addr, false);
    let node = TestNode::start_as(&relay_off, Arc::clone(&id)).await;
    let c = tunnels
        .dial(&url, &node.node_id, false, &Cancel::new())
        .await
        .expect("dial");
    assert!(
        !c.is_tunnel(),
        "a 404 after cached support falls back to v1"
    );
    assert!(!tunnels.supported(&url), "and marks the relay unsupported");
    let (status, _) = get_over(c, &node.node_id, "/hello").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_pool_over_a_real_relay_keeps_two_live_one_idle_and_drops_old_or_slept_sessions() {
    let relay = Relay::spawn(true);
    let node = TestNode::start(&relay).await;
    let tunnels = Tunnels::default();
    assert_eq!(
        tunnels.probe(&relay.url(), &node.node_id, false).await,
        ProbeOutcome::Supported
    );
    let clock = ShiftClock::new();
    let pool = pool_over(&relay, &tunnels, clock.clone(), None);
    let target = node.target();

    // Three concurrent slow requests: the first dials, the second dials after the busy grace, the third waits for a
    // session to come back. Never more than 2 live.
    let max_live = Arc::new(AtomicUsize::new(0));
    let sampler = {
        let (pool, target, max_live) = (pool.clone(), target.clone(), Arc::clone(&max_live));
        tokio::spawn(async move {
            loop {
                let live = pool.node_stats(&target, None).live;
                max_live.fetch_max(live, Ordering::SeqCst);
                // discipline-allow: test-fixed-sleep sampling interval of a live-count sampler; no result depends on it
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
    };
    let mut tasks = Vec::new();
    for _ in 0..3 {
        let (pool, target) = (pool.clone(), target.clone());
        tasks.push(tokio::spawn(async move {
            let mut r = pool
                .request(&target, None, &get_req("/slow"), &Cancel::new())
                .await
                .expect("slow request");
            assert_eq!(r.status, StatusCode::OK);
            read_all(&mut r).await
        }));
    }
    for t in tasks {
        assert_eq!(t.await.unwrap(), b"slow");
    }
    sampler.abort();
    assert_eq!(
        pool.dials(),
        2,
        "the third request waited for a released session"
    );
    assert_eq!(node.opens(), 2, "the node saw two sessions");
    assert!(
        max_live.load(Ordering::SeqCst) <= 2,
        "never more than 2 live"
    );
    eventually("one idle session kept, the other closed", || {
        let s = pool.node_stats(&target, None);
        s.live == 1 && s.idle == 1
    })
    .await;
    eventually("the node to see the extra session closed", || {
        node.closes() == 1
    })
    .await;

    // A burst after that reuses the idle session.
    let mut r = pool
        .request(&target, None, &get_req("/hello"), &Cancel::new())
        .await
        .unwrap();
    assert_eq!(read_all(&mut r).await, b"hello");
    assert_eq!(pool.dials(), 2, "reused");

    // 31 s later by both clocks: the idle session is too old and a fresh one is dialed.
    eventually("the session to go idle", || {
        pool.node_stats(&target, None).idle == 1
    })
    .await;
    clock.advance(Duration::from_secs(31), Duration::from_secs(31));
    let mut r = pool
        .request(&target, None, &get_req("/hello"), &Cancel::new())
        .await
        .unwrap();
    assert_eq!(read_all(&mut r).await, b"hello");
    assert_eq!(
        pool.dials(),
        3,
        "an idle session past its TTL is not reused"
    );

    // A device suspend (wall clock 5 s ahead of the monotonic clock) also retires the idle session.
    eventually("the session to go idle", || {
        pool.node_stats(&target, None).idle == 1
    })
    .await;
    clock.advance(Duration::ZERO, Duration::from_secs(5));
    let mut r = pool
        .request(&target, None, &get_req("/hello"), &Cancel::new())
        .await
        .unwrap();
    assert_eq!(read_all(&mut r).await, b"hello");
    assert_eq!(
        pool.dials(),
        4,
        "an idle session across a sleep is not reused"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retired_owner_generation_cannot_use_or_keep_sessions_over_a_real_relay() {
    let relay = Relay::spawn(true);
    let node = TestNode::start(&relay).await;
    let tunnels = Tunnels::default();
    tunnels.probe(&relay.url(), &node.node_id, false).await;
    let owners = OwnerRegistry::new();
    let pool = pool_over(
        &relay,
        &tunnels,
        Arc::new(SystemSvcClock::new()),
        Some(&owners),
    );
    let target = node.target();

    let g1 = owners.generation("acct");
    let tag1 = owners.tag("acct", g1).unwrap();
    let fence1 = tag1.fence().clone();
    let mut r = pool
        .request(
            &target,
            Some(tag1.clone()),
            &get_req("/hello"),
            &Cancel::new(),
        )
        .await
        .unwrap();
    assert_eq!(read_all(&mut r).await, b"hello");
    drop(r);
    eventually("the generation-1 session to go idle", || {
        pool.node_stats(&target, Some(&fence1)).idle == 1
    })
    .await;
    let dials = pool.dials();

    // Sign-out: commit the retirement. A request still holding the old tag never gets a session.
    let g2 = owners.commit_retirement("acct");
    assert_eq!(
        pool.request(&target, Some(tag1), &get_req("/hello"), &Cancel::new())
            .await
            .unwrap_err(),
        PoolError::Retired
    );
    assert_eq!(pool.dials(), dials, "no dial for a retired generation");
    assert!(owners.tag("acct", g1).is_err(), "no new tag for it either");

    // The sweep closes the old generation's idle session at the node.
    let closes = node.closes();
    assert!(owners.sweep("acct", g2) >= 1);
    eventually("the old generation's session to close", || {
        pool.node_stats(&target, Some(&fence1)).live == 0 && node.closes() == closes + 1
    })
    .await;

    // The new generation works on a session of its own.
    let tag2 = owners.tag("acct", g2).unwrap();
    let mut r = pool
        .request(&target, Some(tag2), &get_req("/hello"), &Cancel::new())
        .await
        .unwrap();
    assert_eq!(read_all(&mut r).await, b"hello");
    assert_eq!(pool.dials(), dials + 1);
}

/// One request to the media proxy over loopback TCP.
async fn proxy_get(
    port: u16,
    path: &str,
    range: Option<&str>,
) -> (StatusCode, hyper::HeaderMap, Bytes) {
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect proxy");
    let (mut sender, conn) =
        hyper::client::conn::http1::handshake::<_, Empty<Bytes>>(TokioIo::new(tcp))
            .await
            .expect("proxy handshake");
    tokio::spawn(conn);
    let mut req = Request::get(path).header(header::HOST, format!("127.0.0.1:{port}"));
    if let Some(r) = range {
        req = req.header(header::RANGE, r);
    }
    let resp = tokio::time::timeout(
        Duration::from_secs(10),
        sender.send_request(req.body(Empty::new()).unwrap()),
    )
    .await
    .expect("proxy answer within 10 s")
    .expect("proxy answer");
    let (parts, body) = resp.into_parts();
    let body = body.collect().await.expect("proxy body").to_bytes();
    (parts.status, parts.headers, body)
}

fn url_path(url: &str) -> String {
    let rest = url.strip_prefix("http://").expect("http url");
    rest[rest.find('/').expect("path")..].to_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_media_proxy_streams_ranges_over_a_real_relay_and_refuses_bad_secrets() {
    // Tunnels off: the proxy's upstream rides v1 sockets.
    let relay = Relay::spawn(false);
    let node = TestNode::start(&relay).await;
    let tunnels = Tunnels::default();
    let owners = OwnerRegistry::new();
    let pool = pool_over(
        &relay,
        &tunnels,
        Arc::new(SystemSvcClock::new()),
        Some(&owners),
    );
    let proxy = MediaProxy::start(
        Arc::new(PoolUpstream(pool.clone())),
        Arc::clone(&owners),
        MediaProxyConfig::default(),
    )
    .await
    .expect("start proxy");
    let port = proxy.port();
    let url = proxy
        .register_route(node.target(), "/file.bin", None)
        .expect("register");
    let path = url_path(&url);
    assert!(!format!("{proxy:?}").contains(path.split('/').nth(2).unwrap()));

    // A wrong token is refused before anything reaches the node.
    let mut bad = path.clone().into_bytes();
    let i = 3; // inside the token
    bad[i] = if bad[i] == b'A' { b'B' } else { b'A' };
    let (status, _, _) = proxy_get(port, std::str::from_utf8(&bad).unwrap(), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(proxy.upstream_calls(), 0);
    assert_eq!(node.opens(), 0);

    // A Range request streams exactly those bytes; only allowlisted headers come back.
    let (status, headers, body) = proxy_get(port, &path, Some("bytes=1000-1999")).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(&body[..], &file_bytes()[1000..2000]);
    assert_eq!(
        headers.get(header::CONTENT_RANGE).unwrap(),
        &format!("bytes 1000-1999/{FILE_LEN}")
    );
    assert_eq!(headers.get(header::ETAG).unwrap(), "\"v1\"");
    assert!(
        headers.get(header::SET_COOKIE).is_none(),
        "a header off the allowlist is dropped"
    );
    assert!(
        node.saw_request("/file.bin", Some("bytes=1000-1999")),
        "Range reached the node"
    );

    // The whole file (larger than one relay message and the duplex buffers).
    let (status, _, body) = proxy_get(port, &path, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.len(), FILE_LEN);
    assert!(body[..] == file_bytes()[..]);
    assert_eq!(proxy.upstream_calls(), 2);

    // An owned route answers 410 once its generation is retired, without reaching the node.
    let g = owners.generation("acct");
    let owned = proxy
        .register_route(node.target(), "/file.bin", Some(("acct", g)))
        .expect("register owned");
    assert_ne!(*owned, *url, "an owned route never shares the untagged URL");
    let opens = node.opens();
    owners.commit_retirement("acct");
    let (status, _, _) = proxy_get(port, &url_path(&owned), Some("bytes=0-9")).await;
    assert_eq!(status, StatusCode::GONE);
    assert_eq!(node.opens(), opens);
    proxy.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tunnel_across_a_device_sleep_or_retire_takes_no_new_session() {
    let relay = Relay::spawn(true);
    let node = TestNode::start(&relay).await;
    let url = relay.url();
    let clock = ShiftClock::new();
    let tunnels = Tunnels::new(TunnelConfig::default(), clock.clone());
    assert_eq!(
        tunnels.probe(&url, &node.node_id, false).await,
        ProbeOutcome::Supported
    );
    let held = tunnels
        .dial(&url, &node.node_id, false, &Cancel::new())
        .await
        .expect("dial");
    assert!(held.is_tunnel());
    assert_eq!(tunnels.stats().tunnel_upgrades, 1);

    // The wall clock jumps 5 s past the monotonic clock: the phone slept. The old tunnel takes no new session; a fresh
    // tunnel is upgraded, and the session already open on the old one keeps working.
    clock.advance(Duration::ZERO, Duration::from_secs(5));
    let fresh = tunnels
        .dial(&url, &node.node_id, false, &Cancel::new())
        .await
        .expect("dial after sleep");
    assert!(fresh.is_tunnel());
    assert_eq!(
        tunnels.stats().tunnel_upgrades,
        2,
        "a fresh tunnel after the sleep"
    );
    let (status, _) = get_over(fresh, &node.node_id, "/hello").await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = get_over(held, &node.node_id, "/hello").await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the session open across the sleep still works"
    );

    // Retire (network change, return from background): the next dial upgrades another tunnel.
    tunnels.retire();
    let after = tunnels
        .dial(&url, &node.node_id, false, &Cancel::new())
        .await
        .expect("dial after retire");
    assert!(after.is_tunnel());
    assert_eq!(
        tunnels.stats().tunnel_upgrades,
        3,
        "retire sends the next session to a new tunnel"
    );
    let (status, _) = get_over(after, &node.node_id, "/hello").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sessions_dropped_right_after_open_are_closed_at_the_node() {
    let relay = Relay::spawn(true);
    let node = TestNode::start(&relay).await;
    let url = relay.url();
    let tunnels = Tunnels::default();
    assert_eq!(
        tunnels.probe(&url, &node.node_id, false).await,
        ProbeOutcome::Supported
    );
    // Each session's CLOSE must follow its OPEN on the tunnel: a CLOSE that overtook it would be ignored by the
    // relay and leave the session open at the node.
    for _ in 0..20 {
        let c = tunnels
            .dial(&url, &node.node_id, false, &Cancel::new())
            .await
            .expect("dial");
        assert!(c.is_tunnel());
        drop(c);
    }
    eventually("every dropped session to close at the node", || {
        node.opens() == 20 && node.closes() == 20
    })
    .await;
}
