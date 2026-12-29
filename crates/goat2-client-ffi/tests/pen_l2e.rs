//! L2-E against a real `goat2-pen` relay and daemon: relay legs over the multiplexed tunnel (switch on and off), the error
//! precedence and wording for 4429, the phone slot a socket frees from the key's idle HTTP sessions, and Z1 frames on a
//! Rust Pen socket. Unix only (the daemon's control socket is AF_UNIX).
//!
//! These tests call the process-wide path functions (`pen_retire_tunnels`); no test in this binary depends on another's
//! relay winners or tunnels surviving.
#![cfg(unix)]

mod pen_support;

use goat2_client_ffi::pen_http_media_ffi::{
    PenHttpCompletion, PenHttpFailure, PenHttpMedia, PenHttpMediaConfig,
};
use goat2_client_ffi::zstd_bridge::{
    ClientWsZstdMode, Z1_TAG_ZSTD_DICT, Z1_TAG_ZSTD_RAW, encode_z1_envelope,
};
use goat2_client_ffi::{
    PenChannel, PenCloseEvent, PenIdentityKeys, PenListenerError, PenOpenOptions, PenPathKind,
    PenPqMode, PenSocketListener, PenTransportConfig, PenTransportManager, pen_forget_paths,
    pen_new_identity, pen_retire_tunnels,
};
use pen_support::{
    EchoService, GatedProxy, Node, NodeOptions, Registration, Relay, Root, greet, poll_until,
};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const WAIT: Duration = Duration::from_secs(20);

/// Held by the tests that retire the process's tunnels or count them, so they never see each other's retirements.
static PROCESS_TUNNELS: Mutex<()> = Mutex::new(());

fn process_tunnels() -> std::sync::MutexGuard<'static, ()> {
    PROCESS_TUNNELS.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug)]
enum Ev {
    Open(PenPathKind),
    Text(String),
    Binary,
    Close(PenCloseEvent),
}

struct Listener(Mutex<mpsc::Sender<Ev>>);

impl PenSocketListener for Listener {
    fn on_open(&self, _: String, _: u64, path: PenPathKind) -> Result<(), PenListenerError> {
        let _ = self.0.lock().unwrap().send(Ev::Open(path));
        Ok(())
    }
    fn on_text_frame(&self, _: String, _: u64, text: String) -> Result<(), PenListenerError> {
        let _ = self.0.lock().unwrap().send(Ev::Text(text));
        Ok(())
    }
    fn on_binary_frame(&self, _: String, _: u64, data: Vec<u8>) -> Result<(), PenListenerError> {
        let _ = (data, self.0.lock().unwrap().send(Ev::Binary));
        Ok(())
    }
    fn on_close(&self, event: PenCloseEvent) -> Result<(), PenListenerError> {
        let _ = self.0.lock().unwrap().send(Ev::Close(event));
        Ok(())
    }
}

fn ws_config() -> PenTransportConfig {
    PenTransportConfig {
        channel: PenChannel::Release,
        pq_mode: PenPqMode::Prefer,
        allow_loopback_direct: true,
        enforce_relay_allowlist: false,
        ..PenTransportConfig::default()
    }
}

fn http_config() -> PenHttpMediaConfig {
    PenHttpMediaConfig {
        channel: PenChannel::Release,
        pq_mode: PenPqMode::Prefer,
        allow_loopback_direct: true,
        enforce_relay_allowlist: false,
    }
}

struct Sock {
    id: String,
    rx: mpsc::Receiver<Ev>,
}

static NEXT: AtomicU64 = AtomicU64::new(1);

fn open(
    mgr: &PenTransportManager,
    phone: &PenIdentityKeys,
    node: &Node,
    relays: Vec<String>,
    direct: Vec<String>,
) -> Sock {
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let id = format!("s{n}");
    let (tx, rx) = mpsc::channel();
    mgr.open_socket(
        PenOpenOptions {
            socket_id: id.clone(),
            generation: n,
            node_id: node.node_id.clone(),
            remote_noise_pub_b64: node.noise_pub_b64.clone(),
            local_noise_key_b64: phone.noise_key_b64.clone(),
            local_sign_key_b64: phone.sign_key_b64.clone(),
            relays,
            fallback_relays: Vec::new(),
            direct,
            service: "goat2".into(),
            ws_path: "/ws".into(),
            timeout_ms: 15_000,
        },
        Arc::new(Listener(Mutex::new(tx))),
    )
    .expect("open_socket accepted");
    Sock { id, rx }
}

impl Sock {
    fn next(&self) -> Ev {
        self.rx
            .recv_timeout(WAIT)
            .expect("a socket event within 20 s")
    }
    fn opened(&self) -> PenPathKind {
        match self.next() {
            Ev::Open(path) => path,
            other => panic!("socket {} did not open: {other:?}", self.id),
        }
    }
    fn closed(&self) -> PenCloseEvent {
        loop {
            match self.next() {
                Ev::Close(ev) => return ev,
                Ev::Open(_) => panic!("socket {} opened where it must not", self.id),
                _ => {}
            }
        }
    }
    fn text(&self) -> String {
        match self.next() {
            Ev::Text(t) => t,
            other => panic!("no text: {other:?}"),
        }
    }
    fn echo(&self, mgr: &PenTransportManager, text: &str) {
        mgr.send_text(self.id.clone(), text.to_owned())
            .expect("send");
        assert_eq!(self.text().len(), text.len(), "echo");
    }
}

fn phone() -> PenIdentityKeys {
    pen_new_identity().expect("phone identity")
}

fn list(reg: &mut Registration, phones: &[&PenIdentityKeys]) {
    let clients: Vec<(String, String)> = phones
        .iter()
        .map(|p| (p.node_id.clone(), p.noise_pub_b64.clone()))
        .collect();
    reg.set_clients(&clients);
    reg.vouch();
}

struct World {
    _root: Root,
    relay: Relay,
    node: Node,
    _service: EchoService,
    reg: Registration,
}

fn world(tunnel: bool) -> World {
    let root = Root::new();
    let relay = Relay::start_with(&root, tunnel);
    let node = Node::start(
        &root,
        "n",
        &NodeOptions {
            relays: vec![relay.url()],
            ..NodeOptions::default()
        },
    );
    node.wait_uplinks(&[relay.url()]);
    let service = EchoService::start();
    let reg = node.register_goat2(&service);
    World {
        _root: root,
        relay,
        node,
        _service: service,
        reg,
    }
}

// ---- tunnel_v2 in PathRace ----

#[test]
fn relay_legs_ride_one_tunnel_once_the_relay_offers_it() {
    let _tunnels = process_tunnels();
    let mut w = world(true);
    let p = phone();
    list(&mut w.reg, &[&p]);
    let mgr = PenTransportManager::new(ws_config()).unwrap();
    // The first dial does not wait for the relay's answer: a socket of its own, and a probe in the background.
    let first = open(&mgr, &p, &w.node, vec![w.relay.url()], Vec::new());
    assert_eq!(first.opened(), PenPathKind::Relay);
    first.echo(&mgr, "over a v1 socket");
    poll_until("the probe to find the relay's tunnel", || {
        mgr.relay_tunnel_supported(&w.relay.url()).then_some(())
    });
    // Two more sessions, then one after the retirement: four in all, the key's phone slots (contract "Phone slots").
    let socks: Vec<Sock> = (0..2)
        .map(|_| open(&mgr, &p, &w.node, vec![w.relay.url()], Vec::new()))
        .collect();
    for s in &socks {
        assert_eq!(s.opened(), PenPathKind::Relay);
    }
    // 1 MiB each way per session: past the 64 KiB relay acknowledgements and the 1 MiB pre-confirmation queue.
    let big = "y".repeat(1 << 20);
    for s in &socks {
        s.echo(&mgr, &big);
    }
    let st = mgr.tunnel_stats();
    assert_eq!(
        (st.socket_upgrades, st.tunnel_upgrades, st.tunnel_sessions),
        (1, 1, 2),
        "two sessions on the one tunnel the probe opened, one socket for the first dial: {st:?}"
    );
    // A network change retires the tunnel: open sessions keep working, the next dial opens a fresh tunnel.
    assert!(pen_retire_tunnels() >= 1);
    socks[0].echo(&mgr, "still on the retired tunnel");
    let after = open(&mgr, &p, &w.node, vec![w.relay.url()], Vec::new());
    assert_eq!(after.opened(), PenPathKind::Relay);
    after.echo(&mgr, "on a fresh tunnel");
    let st = mgr.tunnel_stats();
    assert_eq!((st.tunnel_upgrades, st.tunnel_sessions), (2, 3), "{st:?}");
    first.echo(&mgr, "the v1 socket is untouched");
    mgr.shutdown();
}

#[test]
fn a_relay_without_tunnels_keeps_a_v1_socket_per_session() {
    let _tunnels = process_tunnels();
    let mut w = world(false);
    let p = phone();
    list(&mut w.reg, &[&p]);
    let mgr = PenTransportManager::new(ws_config()).unwrap();
    let socks: Vec<Sock> = (0..3)
        .map(|_| {
            let s = open(&mgr, &p, &w.node, vec![w.relay.url()], Vec::new());
            assert_eq!(s.opened(), PenPathKind::Relay);
            s
        })
        .collect();
    for s in &socks {
        s.echo(&mgr, "v1");
    }
    let st = mgr.tunnel_stats();
    assert_eq!(
        (st.socket_upgrades, st.tunnel_upgrades, st.tunnel_sessions),
        (3, 0, 0),
        "the relay answered 404: {st:?}"
    );
    mgr.shutdown();
}

// ---- 4429 ----

/// A loopback port nothing listens on: a direct candidate that fails at once.
fn dead_direct() -> String {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let a = l.local_addr().unwrap().to_string();
    drop(l);
    a
}

#[test]
fn a_race_that_ends_after_a_path_change_records_no_relay_winner() {
    let mut w = world(false);
    let p = phone();
    list(&mut w.reg, &[&p]);
    let mgr = PenTransportManager::new(ws_config()).unwrap();
    for forget_meanwhile in [false, true] {
        mgr.forget_node_relay_winner(w.node.node_id.clone());
        // The relay is reached through a proxy that holds the connection until the test opens it.
        let gate = GatedProxy::start(&w.relay.addr);
        let s = open(&mgr, &p, &w.node, vec![gate.url()], vec![dead_direct()]);
        // The race is under way (its relay leg reached the proxy) when the path changes.
        poll_until("the relay leg at the proxy", || {
            (gate.arrived.load(Ordering::Acquire) > 0).then_some(())
        });
        if forget_meanwhile {
            pen_forget_paths();
        }
        gate.open();
        assert_eq!(s.opened(), PenPathKind::Relay);
        assert_eq!(
            mgr.relay_won_last(&w.node.node_id),
            !forget_meanwhile,
            "forget_meanwhile={forget_meanwhile}"
        );
        mgr.close_socket(s.id.clone(), 1000, String::new()).unwrap();
        s.closed();
    }
    mgr.shutdown();
}

// ---- 4429 (busy) ----

/// A WebSocket "relay" on loopback that accepts any client socket and closes it with `code` once the phone sent its
/// first handshake message (the node's answer at the handshake stage, as a relay forwards it).
struct FakeRelay {
    url: String,
    /// Sockets it closed with its code.
    closed: Arc<AtomicUsize>,
    _rt: tokio::runtime::Runtime,
}

impl FakeRelay {
    fn closing(code: u16) -> Self {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        use tokio_tungstenite::tungstenite::protocol::CloseFrame;
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let listener = rt
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let closed = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&closed);
        rt.spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let counted = Arc::clone(&counted);
                tokio::spawn(async move {
                    let Ok(mut ws) = tokio_tungstenite::accept_async(tcp).await else {
                        return;
                    };
                    while let Some(Ok(msg)) = ws.next().await {
                        if matches!(msg, Message::Binary(_)) {
                            counted.fetch_add(1, Ordering::AcqRel);
                            let _ = ws
                                .send(Message::Close(Some(CloseFrame {
                                    code: code.into(),
                                    reason: "ERR_PEN_UNLISTED: spoofed".into(),
                                })))
                                .await;
                            return;
                        }
                    }
                });
            }
        });
        Self {
            url: format!("http://{addr}"),
            closed,
            _rt: rt,
        }
    }

    fn addr(&self) -> String {
        self.url.trim_start_matches("http://").to_owned()
    }
}

#[test]
fn a_4429_on_one_relay_leaves_the_race_to_the_next() {
    let mut w = world(false);
    let p = phone();
    list(&mut w.reg, &[&p]);
    let busy = FakeRelay::closing(4429);
    let mgr = PenTransportManager::new(ws_config()).unwrap();
    let s = open(
        &mgr,
        &p,
        &w.node,
        vec![busy.url.clone(), w.relay.url()],
        Vec::new(),
    );
    assert_eq!(s.opened(), PenPathKind::Relay);
    assert_eq!(mgr.socket_relay(&s.id), Some(w.relay.url()));
    let closed = busy.closed.load(Ordering::Acquire);
    assert!(
        closed >= 1,
        "the busy relay answered 4429 in this race (closed={closed})"
    );
    s.echo(&mgr, "won on the next relay");
    mgr.shutdown();
}

#[test]
fn every_relay_failing_reports_the_handshake_4429_before_4404_on_ws_and_http() {
    let w = world(false);
    let p = phone();
    let offline = FakeRelay::closing(4404);
    let busy = FakeRelay::closing(4429);
    let relays = vec![offline.url.clone(), busy.url.clone()];
    let mgr = PenTransportManager::new(ws_config()).unwrap();
    let s = open(&mgr, &p, &w.node, relays.clone(), Vec::new());
    let ev = s.closed();
    assert_eq!(ev.code, 4429, "{ev:?}");
    let said = format!("{ev:?}");
    assert!(said.contains("(4429)"), "the busy words: {said}");
    assert!(
        !said.contains("ERR_PEN_UNLISTED"),
        "a relay's reason is never kept: {said}"
    );
    mgr.shutdown();

    let http = PenHttpMedia::new(http_config());
    let dir = tempfile::tempdir().unwrap();
    let failure = fetch(&http, &p, &w.node, relays, &dir.path().join("x"), "/ok").unwrap_err();
    assert_eq!(failure.close_code, Some(4429), "{failure:?}");
    assert!(failure.message.contains("(4429)"), "{failure:?}");
    http.shutdown();
}

#[test]
fn a_4429_close_on_a_direct_path_is_not_the_nodes_answer() {
    let w = world(false);
    let p = phone();
    let impostor = FakeRelay::closing(4429);
    let mgr = PenTransportManager::new(ws_config()).unwrap();
    let s = open(&mgr, &p, &w.node, Vec::new(), vec![impostor.addr()]);
    let ev = s.closed();
    assert_ne!(ev.code, 4429, "an unauthenticated direct close: {ev:?}");
    mgr.shutdown();
}

// ---- phone slots ----

/// A `goat2` service that answers HTTP/1.1 `GET /ok` with keep-alive and echoes WebSocket text frames after an upgrade. It logs
/// "open N" when the node delivers a stream and "closed N" when that stream ends.
struct HttpService {
    port: u16,
    key: [u8; 32],
    log: Arc<Mutex<Vec<String>>>,
    _rt: tokio::runtime::Runtime,
}

impl HttpService {
    fn start() -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).unwrap();
        let listener = rt
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(Vec::new()));
        let count = Arc::new(AtomicUsize::new(0));
        let l = Arc::clone(&log);
        rt.spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let (l, count) = (Arc::clone(&l), Arc::clone(&count));
                tokio::spawn(async move {
                    let Some((tcp, _)) = greet(tcp, &key).await else {
                        return;
                    };
                    let n = count.fetch_add(1, Ordering::AcqRel) + 1;
                    l.lock().unwrap().push(format!("open {n}"));
                    serve(tcp).await;
                    l.lock().unwrap().push(format!("closed {n}"));
                });
            }
        });
        Self {
            port,
            key,
            log,
            _rt: rt,
        }
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

async fn serve(tcp: tokio::net::TcpStream) {
    let (rd, mut wr) = tcp.into_split();
    let mut rd = BufReader::new(rd);
    loop {
        let mut ws_key = None;
        let mut first = true;
        loop {
            let mut line = String::new();
            if rd.read_line(&mut line).await.unwrap_or(0) == 0 {
                return;
            }
            if line.trim_end().is_empty() && !first {
                break;
            }
            first = false;
            if let Some((k, v)) = line.split_once(':')
                && k.trim().eq_ignore_ascii_case("sec-websocket-key")
            {
                ws_key = Some(v.trim().to_owned());
            }
        }
        if let Some(key) = ws_key {
            // A WebSocket upgrade: answer 101 and echo text frames (the client sent nothing after its request).
            use futures_util::{SinkExt, StreamExt};
            use tokio_tungstenite::tungstenite::Message;
            use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
            let accept = derive_accept_key(key.as_bytes());
            let head = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
            );
            if wr.write_all(head.as_bytes()).await.is_err() {
                return;
            }
            let Ok(tcp) = rd.into_inner().reunite(wr) else {
                return;
            };
            let mut ws = tokio_tungstenite::WebSocketStream::from_raw_socket(
                tcp,
                tokio_tungstenite::tungstenite::protocol::Role::Server,
                None,
            )
            .await;
            while let Some(Ok(Message::Text(t))) = ws.next().await {
                if ws.send(Message::Text(t)).await.is_err() {
                    return;
                }
            }
            return;
        }
        if wr
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
            .await
            .is_err()
        {
            return;
        }
    }
}

type Outcome = Result<serde_json::Value, PenHttpFailure>;

struct Collect(Mutex<Option<mpsc::Sender<Outcome>>>);

impl PenHttpCompletion for Collect {
    fn on_success(&self, json: String) {
        if let Some(tx) = self.0.lock().unwrap().take() {
            let _ = tx.send(Ok(serde_json::from_str(&json).unwrap()));
        }
    }
    fn on_failure(&self, f: PenHttpFailure) {
        if let Some(tx) = self.0.lock().unwrap().take() {
            let _ = tx.send(Err(f));
        }
    }
}

fn fetch(
    http: &PenHttpMedia,
    p: &PenIdentityKeys,
    node: &Node,
    relays: Vec<String>,
    sink: &std::path::Path,
    path: &str,
) -> Outcome {
    let (tx, rx) = mpsc::channel();
    let req = serde_json::json!({
        "requestId": format!("r{}", NEXT.fetch_add(1, Ordering::Relaxed)),
        "noiseKey": p.noise_key_b64,
        "nodeId": node.node_id,
        "noisePub": node.noise_pub_b64,
        "relays": relays,
        "service": "goat2",
        "timeoutMs": 15000,
        "path": path,
        "sinkPath": format!("file://{}", sink.display()),
    });
    http.fetch_to_sink(req.to_string(), Arc::new(Collect(Mutex::new(Some(tx)))));
    rx.recv_timeout(WAIT).expect("a completion within 20 s")
}

struct HttpWorld {
    _root: Root,
    relay: Relay,
    node: Node,
    service: HttpService,
    reg: Registration,
    dir: tempfile::TempDir,
}

fn http_world(tunnel: bool) -> HttpWorld {
    let root = Root::new();
    let relay = Relay::start_with(&root, tunnel);
    let node = Node::start(
        &root,
        "n",
        &NodeOptions {
            relays: vec![relay.url()],
            ..NodeOptions::default()
        },
    );
    node.wait_uplinks(&[relay.url()]);
    let service = HttpService::start();
    let reg = node.register_goat2_at(service.port, &service.key);
    HttpWorld {
        _root: root,
        relay,
        node,
        service,
        reg,
        dir: tempfile::tempdir().unwrap(),
    }
}

#[test]
fn a_socket_frees_its_keys_idle_http_sessions_at_the_node_before_it_dials() {
    let mut w = http_world(false);
    let (a, b) = (phone(), phone());
    list(&mut w.reg, &[&a, &b]);
    let http = PenHttpMedia::new(http_config());
    for (i, p) in [&a, &b].into_iter().enumerate() {
        let sink = w.dir.path().join(format!("ok{i}"));
        let got = fetch(&http, p, &w.node, vec![w.relay.url()], &sink, "/ok").expect("fetch");
        assert_eq!(got["status"], 200, "{got}");
    }
    assert_eq!(http.idle_sessions(), 2, "one idle session per key");
    let log_before = w.service.log();
    assert_eq!(log_before, ["open 1", "open 2"]);

    // A's socket: A's idle session closes first.
    let mgr = PenTransportManager::new(ws_config()).unwrap();
    let s = open(&mgr, &a, &w.node, vec![w.relay.url()], Vec::new());
    assert_eq!(s.opened(), PenPathKind::Relay);
    assert_eq!(http.idle_sessions(), 1, "B's idle session is left alone");
    let log = poll_until("the socket's stream at the service", || {
        let log = w.service.log();
        log.iter().any(|l| l == "open 3").then_some(log)
    });
    let closed_a = log
        .iter()
        .position(|l| l == "closed 1")
        .expect("A's idle stream closed");
    let opened_ws = log.iter().position(|l| l == "open 3").unwrap();
    assert!(
        closed_a < opened_ws,
        "A's slot went back before the socket's stream: {log:?}"
    );
    assert!(
        !log.iter().any(|l| l == "closed 2"),
        "B's stream stays: {log:?}"
    );
    mgr.shutdown();
    http.shutdown();
}

#[test]
fn at_four_slots_a_socket_takes_the_idle_http_slot_instead_of_replacing_a_socket() {
    let mut w = http_world(false);
    let p = phone();
    list(&mut w.reg, &[&p]);
    let mgr = PenTransportManager::new(ws_config()).unwrap();
    let socks: Vec<Sock> = (0..3)
        .map(|_| {
            let s = open(&mgr, &p, &w.node, vec![w.relay.url()], Vec::new());
            assert_eq!(s.opened(), PenPathKind::Relay);
            s
        })
        .collect();
    // The key's fourth slot: an HTTP session left idle in the pool.
    let http = PenHttpMedia::new(http_config());
    let sink = w.dir.path().join("ok");
    fetch(&http, &p, &w.node, vec![w.relay.url()], &sink, "/ok").expect("fetch");
    assert_eq!(http.idle_sessions(), 1);
    // A fourth socket: the idle HTTP session gives its slot back first, so the node admits it within the key's 4 slots
    // instead of replacing the key's oldest socket (4409, contract "A phone that changed path").
    let fourth = open(&mgr, &p, &w.node, vec![w.relay.url()], Vec::new());
    assert_eq!(fourth.opened(), PenPathKind::Relay);
    assert_eq!(http.idle_sessions(), 0);
    for s in &socks {
        s.echo(&mgr, "still here");
    }
    fourth.echo(&mgr, "the fourth");
    for s in &socks {
        assert!(s.rx.try_recv().is_err(), "no socket was replaced");
    }
    mgr.shutdown();
    http.shutdown();
}

#[test]
fn http_dials_ride_their_own_tunnel_and_outlive_a_ws_manager_shutdown() {
    let _tunnels = process_tunnels();
    let mut w = http_world(true);
    let p = phone();
    list(&mut w.reg, &[&p]);
    let http = PenHttpMedia::new(http_config());
    let sink = w.dir.path().join("ok");
    fetch(&http, &p, &w.node, vec![w.relay.url()], &sink, "/ok").expect("first fetch");
    poll_until("the HTTP service's probe", || {
        http.relay_tunnel_supported(&w.relay.url()).then_some(())
    });
    // A WebSocket manager has tunnels of its own; shutting it down leaves the HTTP service's alone.
    let mgr = PenTransportManager::new(ws_config()).unwrap();
    let s = open(&mgr, &p, &w.node, vec![w.relay.url()], Vec::new());
    assert_eq!(s.opened(), PenPathKind::Relay);
    mgr.shutdown();
    // Eviction (Go EvictTunnelSessions) drops the idle session and retires the tunnels: the next fetch dials a session
    // on a fresh tunnel.
    http.evict();
    fetch(&http, &p, &w.node, vec![w.relay.url()], &sink, "/ok").expect("fetch over the tunnel");
    let st = http.tunnel_stats();
    assert_eq!(
        (st.socket_upgrades, st.tunnel_upgrades, st.tunnel_sessions),
        (1, 2, 1),
        "{st:?}"
    );
    http.shutdown();
}

// ---- Z1 ----

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// An allowlisted frame long enough to be compressed in both modes (`zstd_bridge` encodes others as identity).
fn z1_text() -> String {
    serde_json::json!({"type": "page", "lines": vec!["mobile thread"; 200]}).to_string()
}

#[test]
fn a_granted_z1_frame_arrives_as_text_and_an_ungranted_one_closes_1003() {
    let mut w = world(false);
    let p = phone();
    list(&mut w.reg, &[&p]);
    let mgr = PenTransportManager::new(ws_config()).unwrap();
    let s = open(&mgr, &p, &w.node, vec![w.relay.url()], Vec::new());
    s.opened();
    mgr.offer_client_ws_zstd(s.id.clone(), "z-1".into(), false)
        .expect("offer queued");
    assert!(
        s.text().contains("transport_negotiated"),
        "the grant reaches the app too"
    );
    let text = z1_text();
    for (mode, tag) in [
        (ClientWsZstdMode::Dict, Z1_TAG_ZSTD_DICT),
        (ClientWsZstdMode::Raw, Z1_TAG_ZSTD_RAW),
    ] {
        let frame = encode_z1_envelope(&text, mode).unwrap();
        assert_eq!(frame[2], tag, "a compressed frame");
        mgr.send_text(s.id.clone(), format!("bin:{}", hex(&frame)))
            .unwrap();
        assert_eq!(s.text(), text, "{mode:?}");
    }

    let plain = open(&mgr, &p, &w.node, vec![w.relay.url()], Vec::new());
    plain.opened();
    let frame = encode_z1_envelope(&z1_text(), ClientWsZstdMode::Dict).unwrap();
    mgr.send_text(plain.id.clone(), format!("bin:{}", hex(&frame)))
        .unwrap();
    assert_eq!(plain.closed().code, 1003);
    mgr.shutdown();
}
