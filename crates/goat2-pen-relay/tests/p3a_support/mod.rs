//! Shared by the P3-A tests: a Rust relay served on loopback, the Go relay (`pen relay serve --plain`, built from
//! this checkout) as the oracle, a raw HTTP/1.1 client, and WebSocket peers that act as Go's relay tests' `peer`,
//! `fakeNode` and `client` (`pen/internal/relayserver/relayserver_test.go:48-236`).

#![allow(dead_code)]

use std::convert::Infallible;
use std::io::{BufRead as _, BufReader};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures_util::stream::SplitSink;
use futures_util::{SinkExt as _, StreamExt as _};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::wire;
use goat2_pen_relay::transport::{Relay, Wiring};
use goat2_pen_relay::{Config, Peer, RelayService as _};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, mpsc, watch};
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::protocol::frame::coding::{Data, OpCode};
use tokio_tungstenite::tungstenite::protocol::frame::{CloseFrame, Frame};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

/// How long any one expectation may take before the test fails.
pub const WAIT: Duration = Duration::from_secs(20);
pub const ACK_STEP: u64 = 64 << 10;

pub async fn within<T>(what: &str, f: impl std::future::Future<Output = T>) -> T {
    match tokio::time::timeout(WAIT, f).await {
        Ok(v) => v,
        Err(_) => panic!("timed out waiting for {what}"),
    }
}

/// A relay under test: its base URL (`http://127.0.0.1:port`).
#[derive(Clone, Debug)]
pub struct Target {
    pub url: String,
}

impl Target {
    pub fn addr(&self) -> String {
        self.url.trim_start_matches("http://").to_owned()
    }

    pub fn origin(&self) -> String {
        wire::relay_origin(&self.url).unwrap()
    }
}

/// The Rust relay on a loopback listener with its caps.
pub struct RustRelay {
    pub relay: Relay,
    pub target: Target,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for RustRelay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Takes a request's peer address from it (tests that speak from other networks).
pub type RemoteOf =
    Arc<dyn Fn(&hyper::Request<hyper::body::Incoming>) -> Option<SocketAddr> + Send + Sync>;

enum Accepting {
    Capped(goat2_pen_relay::transport::CapListener),
    Plain(TcpListener),
}

/// Serves `relay` on a loopback listener: with the relay's connection caps (`Listen`, as `relay serve` does), or
/// without them, as Go's relay tests serve `ServeHTTP` alone. `remote` may replace each request's peer address.
pub async fn serve_with(relay: Relay, capped: bool, remote: Option<RemoteOf>) -> RustRelay {
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = tcp.local_addr().unwrap();
    let ln = if capped {
        Accepting::Capped(relay.listen(tcp))
    } else {
        Accepting::Plain(tcp)
    };
    let served = relay.clone();
    let task = tokio::spawn(async move {
        loop {
            let (io, peer): (Box<dyn Io>, SocketAddr) = match &ln {
                Accepting::Capped(l) => match l.accept().await {
                    Ok((c, p)) => (Box::new(c), p),
                    Err(_) => return,
                },
                Accepting::Plain(l) => match l.accept().await {
                    Ok((c, p)) => (Box::new(c), p),
                    Err(_) => return,
                },
            };
            let relay = served.clone();
            let remote = remote.clone();
            tokio::spawn(async move {
                let svc = service_fn(move |req| {
                    let relay = relay.clone();
                    let from = remote.as_ref().and_then(|f| f(&req)).unwrap_or(peer);
                    async move {
                        Ok::<_, Infallible>(
                            relay
                                .serve(
                                    req,
                                    Peer {
                                        remote: from,
                                        tls: false,
                                    },
                                )
                                .await,
                        )
                    }
                });
                let _ = http1::Builder::new()
                    .serve_connection(TokioIo::new(io), svc)
                    .with_upgrades()
                    .await;
            });
        }
    });
    RustRelay {
        relay,
        target: Target {
            url: format!("http://{addr}"),
        },
        task,
    }
}

pub async fn start_rust(config: Config, wiring: Wiring) -> RustRelay {
    serve_with(Relay::new(config, wiring).unwrap(), true, None).await
}

/// A connection the test server serves.
pub trait Io: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static> Io for T {}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// The Go relay, built once per test binary from this checkout's `pen/`.
pub fn go_binary() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("p3a-go-relay{}", std::env::consts::EXE_SUFFIX));
        let status = Command::new("go")
            .current_dir(repo_root().join("pen"))
            .args(["build", "-o"])
            .arg(&out)
            .arg(".")
            .status()
            .expect("go is required for the Go relay oracle");
        assert!(status.success(), "building the Go relay failed");
        out
    })
}

/// A running Go relay (`goat2-pen relay serve --plain --listen 127.0.0.1:0` and `flags`).
pub struct GoRelay {
    child: Child,
    pub target: Target,
    _home: tempfile::TempDir,
}

impl Drop for GoRelay {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn start_go(flags: &[&str]) -> GoRelay {
    let home = tempfile::tempdir().unwrap();
    let stderr_path = home.path().join("stderr.log");
    let stderr_file = std::fs::File::create(&stderr_path).unwrap();
    let mut cmd = Command::new(go_binary());
    cmd.args(["relay", "serve", "--plain", "--listen", "127.0.0.1:0"])
        .args(flags)
        .env_clear()
        .env("HOME", home.path());
    #[cfg(windows)]
    {
        // Windows Winsock (WSAStartup) and Go's os.UserHomeDir/os.TempDir require SystemRoot/WINDIR,
        // USERPROFILE, TEMP/TMP, and PATH; clearing them causes immediate startup failure.
        cmd.env("USERPROFILE", home.path())
            .env("TEMP", home.path())
            .env("TMP", home.path());
        for var in ["SystemRoot", "WINDIR", "PATH"] {
            if let Some(val) = std::env::var_os(var) {
                cmd.env(var, val);
            }
        }
    }
    let child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::from(stderr_file))
        .spawn()
        .expect("start the Go relay");
    // Drop `cmd` immediately so the parent releases its `stderr.log` handle before `relay` is built;
    // on Windows, holding the file open across an unwind would block `TempDir::drop` from cleaning `home`.
    drop(cmd);
    // The guard owns the child from here on: whatever happens next, it is killed and reaped.
    let mut relay = GoRelay {
        child,
        target: Target { url: String::new() },
        _home: home,
    };
    let stdout = relay.child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(stdout).read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = rx.recv_timeout(Duration::from_secs(60)).unwrap_or_else(|e| {
        let status = relay.child.try_wait().ok().flatten();
        let stderr = std::fs::read_to_string(&stderr_path).unwrap_or_default();
        panic!(
            "the Go relay did not say where it listens within 60 s ({e}; status: {status:?}, stderr: {stderr:?})"
        )
    });
    // "goat2-pen relay listening on 127.0.0.1:PORT (mode)"
    let addr = line
        .split_whitespace()
        .find(|w| w.starts_with("127.0.0.1:"))
        .unwrap_or_else(|| {
            let status = relay.child.try_wait().ok().flatten();
            let stderr = std::fs::read_to_string(&stderr_path).unwrap_or_default();
            panic!("Go relay said {line:?} (status: {status:?}, stderr: {stderr:?})")
        })
        .to_owned();
    relay.target.url = format!("http://{addr}");
    relay
}

/// One HTTP answer as both relays must give it: status, the headers that carry meaning, and the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

const COMPARED_HEADERS: [&str; 8] = [
    "content-type",
    "cache-control",
    "vary",
    "x-content-type-options",
    "sec-websocket-version",
    "sec-websocket-accept",
    "upgrade",
    "allow",
];

/// Sends `head` (request line and headers, without the final blank line) and reads the answer to the end of its
/// headers, and its body when it has a length.
pub async fn raw_http(t: &Target, head: &str) -> Answer {
    let mut s = TcpStream::connect(t.addr()).await.unwrap();
    s.write_all(format!("{head}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        let n = within("an HTTP answer", s.read(&mut chunk)).await.unwrap();
        assert!(
            n > 0,
            "connection closed before the answer: {:?}",
            String::from_utf8_lossy(&buf)
        );
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let status: u16 = lines
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let mut headers = Vec::new();
    let mut len = 0usize;
    for l in lines.filter(|l| !l.is_empty()) {
        let (k, v) = l.split_once(':').unwrap();
        let k = k.trim().to_ascii_lowercase();
        let v = v.trim().to_owned();
        if k == "content-length" {
            len = v.parse().unwrap();
        }
        if COMPARED_HEADERS.contains(&k.as_str()) {
            headers.push((k, v));
        }
    }
    headers.sort();
    let mut body = buf[header_end..].to_vec();
    if status == 101 {
        // What follows a 101 is the WebSocket (an uplink's challenge may share the packet), not a body.
        body.clear();
    }
    while body.len() < len {
        let n = within("an HTTP body", s.read(&mut chunk)).await.unwrap();
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Answer {
        status,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    }
}

/// A GET with a Host and `extra` header lines.
pub async fn get(t: &Target, path: &str, extra: &[&str]) -> Answer {
    let mut head = format!(
        "GET {path} HTTP/1.1\r\nHost: {}\r\nConnection: close",
        t.addr()
    );
    for e in extra {
        head.push_str("\r\n");
        head.push_str(e);
    }
    raw_http(t, &head).await
}

/// The header lines of a WebSocket upgrade.
pub const UPGRADE: [&str; 4] = [
    "Upgrade: websocket",
    "Connection: Upgrade",
    "Sec-WebSocket-Version: 13",
    "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==",
];

/// Upgrades over raw TCP and returns the connection after the 101's headers.
pub async fn raw_upgrade(t: &Target, path: &str) -> TcpStream {
    let mut c = TcpStream::connect(t.addr()).await.unwrap();
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {}\r\n{}\r\n\r\n",
        t.addr(),
        UPGRADE.join("\r\n")
    );
    c.write_all(req.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        within("the 101", c.read_exact(&mut b)).await.unwrap();
        head.push(b[0]);
    }
    assert!(
        head.starts_with(b"HTTP/1.1 101"),
        "{}",
        String::from_utf8_lossy(&head)
    );
    c
}

/// The next unmasked frame from the server (opcode and payload), or None when the connection ends.
pub async fn read_server_frame(c: &mut TcpStream) -> Option<(u8, Vec<u8>)> {
    let mut h = [0u8; 2];
    within("a frame", c.read_exact(&mut h)).await.ok()?;
    let len = match h[1] & 0x7f {
        126 => {
            let mut e = [0u8; 2];
            c.read_exact(&mut e).await.ok()?;
            usize::from(u16::from_be_bytes(e))
        }
        127 => {
            let mut e = [0u8; 8];
            c.read_exact(&mut e).await.ok()?;
            usize::try_from(u64::from_be_bytes(e)).ok()?
        }
        n => usize::from(n),
    };
    let mut p = vec![0u8; len];
    c.read_exact(&mut p).await.ok()?;
    Some((h[0] & 0x0f, p))
}

type Stream = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// How a socket ended, as the peer saw it: the close frame's code and reason, or -1 when the connection went without
/// one (Go's `websocket.CloseStatus` of the read error).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    pub code: i32,
    pub reason: String,
}

/// A raw relay socket: counts what arrives, ACKs every 64 KiB when asked, and hands binary messages, texts and the
/// end to channels (Go's `peer`).
pub struct WsPeer {
    sink: Arc<Mutex<SplitSink<Stream, Message>>>,
    pub msgs: mpsc::UnboundedReceiver<Vec<u8>>,
    pub texts: mpsc::UnboundedReceiver<String>,
    ended: watch::Receiver<Option<Ended>>,
    pub received: Arc<AtomicU64>,
    /// While set, the reader stops reading (Go's `noRead`): what the relay sends piles up toward this peer.
    paused: watch::Sender<bool>,
}

fn client_config() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(8 << 20))
        .max_frame_size(Some(8 << 20))
}

/// The answer to a WebSocket dial that was refused before the upgrade, or 0 when the connection was closed before
/// any answer (the listener's caps close it at accept).
pub async fn dial_status(t: &Target, path: &str, headers: &[(&str, &str)]) -> u16 {
    match dial_raw(t, path, headers).await {
        Ok(_) => 101,
        Err(WsError::Http(res)) => res.status().as_u16(),
        Err(
            WsError::Protocol(_)
            | WsError::Io(_)
            | WsError::ConnectionClosed
            | WsError::AlreadyClosed,
        ) => 0,
        Err(e) => panic!("dial {path}: {e}"),
    }
}

async fn dial_raw(t: &Target, path: &str, headers: &[(&str, &str)]) -> Result<Stream, WsError> {
    let url = format!("ws://{}{path}", t.addr());
    let mut req = url.into_client_request().unwrap();
    for (k, v) in headers {
        req.headers_mut().insert(
            hyper::header::HeaderName::from_bytes(k.as_bytes()).unwrap(),
            v.parse().unwrap(),
        );
    }
    let tcp = TcpStream::connect(t.addr()).await.unwrap();
    let (ws, _) = tokio_tungstenite::client_async_with_config(
        req,
        MaybeTlsStream::Plain(tcp),
        Some(client_config()),
    )
    .await?;
    Ok(ws)
}

impl WsPeer {
    pub async fn dial(
        t: &Target,
        path: &str,
        headers: &[(&str, &str)],
    ) -> (WsPeer, Option<Vec<u8>>, mpsc::UnboundedSender<bool>) {
        let ws = dial_raw(t, path, headers).await.unwrap();
        WsPeer::run(ws)
    }

    /// Starts the reader. The returned sender turns ACKs on (its first value) once the caller has the challenge.
    fn run(ws: Stream) -> (WsPeer, Option<Vec<u8>>, mpsc::UnboundedSender<bool>) {
        let (sink, mut stream) = ws.split();
        let sink = Arc::new(Mutex::new(sink));
        let (msg_tx, msgs) = mpsc::unbounded_channel();
        let (text_tx, texts) = mpsc::unbounded_channel();
        let (end_tx, ended) = watch::channel(None);
        let (ack_tx, mut ack_rx) = mpsc::unbounded_channel::<bool>();
        let received = Arc::new(AtomicU64::new(0));
        let rx = Arc::clone(&received);
        let ack_sink = Arc::clone(&sink);
        let (paused, mut paused_rx) = watch::channel(false);
        tokio::spawn(async move {
            let mut ack: Option<bool> = None;
            let mut acked = 0u64;
            loop {
                if paused_rx.wait_for(|p| !*p).await.is_err() {
                    return;
                }
                let next = stream.next().await;
                if ack.is_none() {
                    ack = ack_rx.try_recv().ok();
                }
                match next {
                    Some(Ok(Message::Binary(b))) => {
                        let n = rx.fetch_add(b.len() as u64, Ordering::SeqCst) + b.len() as u64;
                        if ack == Some(true) && n - acked >= ACK_STEP {
                            acked = n;
                            let _ = ack_sink
                                .lock()
                                .await
                                .send(Message::text(wire::format_ack(n)))
                                .await;
                        }
                        let _ = msg_tx.send(b.to_vec());
                    }
                    Some(Ok(Message::Text(s))) => {
                        let _ = text_tx.send(s.to_string());
                    }
                    Some(Ok(Message::Close(f))) => {
                        let e = f.map_or(
                            Ended {
                                code: 1005,
                                reason: String::new(),
                            },
                            |f| Ended {
                                code: i32::from(u16::from(f.code)),
                                reason: f.reason.to_string(),
                            },
                        );
                        end_tx.send_replace(Some(e));
                        return;
                    }
                    Some(Ok(_)) => {}
                    Some(Err(_)) | None => {
                        end_tx.send_replace(Some(Ended {
                            code: -1,
                            reason: String::new(),
                        }));
                        return;
                    }
                }
            }
        });
        (
            WsPeer {
                sink,
                msgs,
                texts,
                ended,
                received,
                paused,
            },
            None,
            ack_tx,
        )
    }

    /// Stops reading after the message being read.
    pub fn pause_reading(&self) {
        self.paused.send_replace(true);
    }

    pub fn resume_reading(&self) {
        self.paused.send_replace(false);
    }

    pub async fn send(&self, b: &[u8]) {
        let _ = self
            .sink
            .lock()
            .await
            .send(Message::binary(b.to_vec()))
            .await;
    }

    pub async fn send_text(&self, s: &str) {
        let _ = self.sink.lock().await.send(Message::text(s)).await;
    }

    /// A text frame whose payload need not be UTF-8.
    pub async fn send_raw_text(&self, b: &[u8]) {
        let f = Frame::message(b.to_vec(), OpCode::Data(Data::Text), true);
        let _ = self.sink.lock().await.send(Message::Frame(f)).await;
    }

    pub async fn close(&self, code: Option<u16>) {
        let frame = code.map(|c| CloseFrame {
            code: c.into(),
            reason: "".into(),
        });
        let _ = self.sink.lock().await.send(Message::Close(frame)).await;
    }

    /// How the socket ended.
    pub async fn ended(&mut self) -> Ended {
        let mut rx = self.ended.clone();
        within("the socket to end", rx.wait_for(|e| e.is_some()))
            .await
            .unwrap()
            .clone()
            .unwrap()
    }

    pub async fn code(&mut self) -> i32 {
        self.ended().await.code
    }

    pub fn has_ended(&self) -> bool {
        self.ended.borrow().is_some()
    }

    pub async fn msg(&mut self) -> Vec<u8> {
        within("a binary message", self.msgs.recv())
            .await
            .expect("socket ended")
    }

    pub async fn text(&mut self) -> String {
        within("a text message", self.texts.recv())
            .await
            .expect("socket ended")
    }
}

/// Options of a test node (Go's `nodeOpts`).
#[derive(Clone, Default)]
pub struct NodeOpts {
    pub silent: bool,
    pub no_ack: bool,
    pub path: Option<String>,
    pub origin: Option<String>,
    pub host: Option<String>,
    pub answer: Option<fn(Vec<u8>) -> Vec<u8>>,
}

/// A node's uplink (Go's `fakeNode`).
pub struct Node {
    pub peer: WsPeer,
    pub id: Arc<PenIdentity>,
    pub node_id: String,
}

impl std::ops::Deref for Node {
    type Target = WsPeer;
    fn deref(&self) -> &WsPeer {
        &self.peer
    }
}

impl std::ops::DerefMut for Node {
    fn deref_mut(&mut self) -> &mut WsPeer {
        &mut self.peer
    }
}

pub fn identity() -> Arc<PenIdentity> {
    Arc::new(PenIdentity::generate().unwrap())
}

pub async fn node(t: &Target, o: NodeOpts) -> Node {
    node_with(t, identity(), o).await
}

pub async fn node_with(t: &Target, id: Arc<PenIdentity>, o: NodeOpts) -> Node {
    let path = o.path.clone().unwrap_or_else(|| id.node_id());
    let mut headers = Vec::new();
    if let Some(h) = &o.host {
        headers.push(("host", h.as_str()));
    }
    let (mut peer, _, ack) = WsPeer::dial(t, &format!("/v1/node/{path}"), &headers).await;
    let challenge = peer.msg().await;
    peer.received
        .store(challenge.len() as u64, Ordering::SeqCst);
    let _ = ack.send(!o.no_ack);
    if !o.silent {
        let origin = o.origin.clone().unwrap_or_else(|| t.origin());
        let msg = wire::challenge_message(&origin, &path, &challenge);
        let sig = id.sign_ed25519(&msg).unwrap();
        let mut ans = id.sign_pub().to_vec();
        ans.extend_from_slice(&sig);
        if let Some(f) = o.answer {
            ans = f(ans);
        }
        peer.send(&ans).await;
    }
    let node_id = id.node_id();
    Node { peer, id, node_id }
}

/// A node whose uplink the relay has made current: its answer and then a ping, answered once the answer was taken.
pub async fn ready(t: &Target, o: NodeOpts) -> Node {
    let mut n = node(t, o).await;
    n.wait_online().await;
    n
}

pub async fn ready_with(t: &Target, id: Arc<PenIdentity>, o: NodeOpts) -> Node {
    let mut n = node_with(t, id, o).await;
    n.wait_online().await;
    n
}

impl Node {
    pub async fn wait_online(&mut self) {
        self.send_text("ping").await;
        assert_eq!(self.text().await, "pong");
    }

    /// The next frame (its type, sid and payload).
    pub async fn frame(&mut self) -> (u8, u32, Vec<u8>) {
        let b = self.msg().await;
        let f = wire::MuxFrame::decode(&b).unwrap();
        (f.frame_type, f.sid, f.payload)
    }

    pub async fn expect(&mut self, typ: u8, sid: u32) -> (u8, u32, Vec<u8>) {
        let f = self.frame().await;
        assert!(
            f.0 == typ && (sid == 0 || f.1 == sid),
            "frame {}/{}, want {typ}/{sid}",
            f.0,
            f.1
        );
        f
    }

    /// Skips the session's DATA frames until its CLOSE, and returns its code.
    pub async fn close_of(&mut self, sid: u32) -> u16 {
        loop {
            let (typ, s, p) = self.frame().await;
            if typ == wire::FRAME_CLOSE && s == sid {
                return u16::from_le_bytes([p[0], p[1]]);
            }
            assert!(
                typ == wire::FRAME_DATA && s == sid,
                "unexpected frame {typ}/{s}"
            );
        }
    }

    pub async fn frame_out(&self, typ: u8, sid: u32, payload: &[u8]) {
        let mut b = vec![typ];
        b.extend_from_slice(&sid.to_le_bytes());
        b.extend_from_slice(payload);
        self.send(&b).await;
    }
}

pub async fn client(t: &Target, node_id: &str, ack: bool) -> WsPeer {
    client_with(t, node_id, ack, &[]).await
}

pub async fn client_with(t: &Target, node_id: &str, ack: bool, headers: &[(&str, &str)]) -> WsPeer {
    let (peer, _, ack_tx) = WsPeer::dial(t, &format!("/v1/client/{node_id}"), headers).await;
    let _ = ack_tx.send(ack);
    peer
}

/// A client session and its id (Go's `session`).
pub struct Session {
    pub c: WsPeer,
    pub sid: u32,
}

pub async fn open(t: &Target, n: &mut Node, ack: bool) -> Session {
    let c = client(t, &n.node_id, ack).await;
    let sid = n.expect(wire::FRAME_OPEN, 0).await.1;
    Session { c, sid }
}

/// A session the node has answered.
pub async fn active(t: &Target, n: &mut Node, ack: bool) -> Session {
    let mut s = open(t, n, ack).await;
    n.frame_out(wire::FRAME_DATA, s.sid, b"hi").await;
    assert_eq!(s.c.msg().await, b"hi");
    s
}
