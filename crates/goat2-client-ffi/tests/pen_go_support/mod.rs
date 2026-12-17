//! A real Pen 2 world for the Rust phone transport: a `goat2-pen` built from `pen/`, plain loopback relays, a daemon
//! per test, a `goat2` registration held on the daemon's control socket, and a loopback service that runs the
//! local delivery greeting (`PENSVC/1`, contract "Local delivery") and then echoes an inner WebSocket.
//!
//! Isolation (AGENTS.md self-hosting rules): every test gets its own short temporary root (removed on drop) with
//! its own HOME, data dir and Pen home; children start from an empty environment; every child is killed and
//! reaped on drop and its output drained. Readiness is proved before any scenario deadline: a relay prints its
//! listening line, a daemon answers `status` on its control socket, then the wanted uplinks report `up`.

#![allow(dead_code)] // discipline-allow: suppression-reason each scenario uses a different subset of the harness

use goat2_mobile_transport::pen::identity::{decode_b64url, encode_b64url};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

type HmacSha256 = Hmac<Sha256>;

/// The release channel label (contract "Channels").
pub const PROTO: &str = "goat2-pen";
/// Readiness bound for any child (a relay line, a control socket, an uplink).
pub const READY_TIMEOUT: Duration = Duration::from_secs(20);

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

/// Builds `goat2-pen` once per test binary into this crate's test temp dir.
pub fn goat2_pen() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("goat2-pen-interop");
        let mut cmd = Command::new("go");
        cmd.current_dir(repo_root().join("pen"))
            .args(["build", "-o"])
            .arg(&out)
            .arg(".")
            .env_clear();
        for key in [
            "PATH",
            "HOME",
            "TMPDIR",
            "GOCACHE",
            "GOMODCACHE",
            "GOPATH",
            "GOPROXY",
            "GOFLAGS",
        ] {
            if let Some(v) = std::env::var_os(key) {
                cmd.env(key, v);
            }
        }
        let status = cmd.status().expect("run go build for goat2-pen");
        assert!(status.success(), "go build of goat2-pen failed");
        out
    })
    .clone()
}

/// Polls `check` until it returns `Some` or `READY_TIMEOUT` passes (readiness of a child we do not control).
pub fn poll_until<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + READY_TIMEOUT;
    loop {
        if let Some(v) = check() {
            return v;
        }
        // discipline-allow: test-wall-clock the readiness deadline of a real child, never a scenario deadline
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        // discipline-allow: test-fixed-sleep bounded readiness poll step (20 s deadline) for a real goat2-pen child
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// A child killed and reaped on drop, with stdout and stderr drained so it never blocks on a full pipe.
pub struct Proc {
    child: Child,
    pub lines: mpsc::Receiver<String>,
}

impl Proc {
    fn spawn(mut cmd: Command) -> Self {
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn goat2-pen");
        let (tx, lines) = mpsc::channel();
        for pipe in [
            child
                .stdout
                .take()
                .map(|p| Box::new(p) as Box<dyn Read + Send>),
            child
                .stderr
                .take()
                .map(|p| Box::new(p) as Box<dyn Read + Send>),
        ]
        .into_iter()
        .flatten()
        {
            let tx = tx.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                    let _ = tx.send(line);
                }
            });
        }
        Self { child, lines }
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The test's own root: HOME, data dir and Pen homes live under it. Short, because a unix socket path is short.
pub struct Root {
    dir: tempfile::TempDir,
}

impl Root {
    pub fn new() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("g2pi")
            .tempdir_in("/tmp")
            .expect("temp root");
        Self { dir }
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    /// An empty environment for a goat2-pen child plus the isolated homes of `node`.
    fn command(&self, node: &str) -> Command {
        let mut cmd = Command::new(goat2_pen());
        let home = self.path().join(node);
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.path().join("home"))
            .env("GOAT2_DATA_DIR", self.path().join("data"))
            .env("GOAT2_PEN_HOME", &home)
            .env("GOAT2_PEN_SSH_DIR", home.join("ssh"))
            .env("GOAT2_PEN_HOSTKEYS", "none")
            .env("GOAT2_PEN_SERVICE", "none")
            .env("GOAT2_PEN_RELAY_RECOVERY", "off");
        cmd
    }
}

/// A plain loopback relay (`goat2-pen relay serve --plain`).
pub struct Relay {
    proc: Proc,
    pub addr: String,
}

impl Relay {
    pub fn start(root: &Root) -> Self {
        Self::start_with(root, false)
    }

    /// A relay with its multiplexed client tunnel switch on (`--enable-v2-tunnel`) or at its default (off: 404).
    pub fn start_with(root: &Root, enable_v2_tunnel: bool) -> Self {
        let mut cmd = root.command("relay");
        cmd.args(["relay", "serve", "--plain", "--listen", "127.0.0.1:0"]);
        if enable_v2_tunnel {
            cmd.arg("--enable-v2-tunnel");
        }
        let proc = Proc::spawn(cmd);
        let deadline = Instant::now() + READY_TIMEOUT;
        let addr = loop {
            let line = proc
                .lines
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("relay printed its listening line");
            if let Some(rest) = line.strip_prefix("goat2-pen relay listening on ") {
                break rest.split_whitespace().next().expect("address").to_owned();
            }
        };
        Self { proc, addr }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Kills the relay (a relay outage).
    pub fn stop(self) {
        drop(self);
    }
}

/// What a node is started with.
#[derive(Default, Clone)]
pub struct NodeOptions {
    pub relays: Vec<String>,
    pub direct: bool,
    pub require_pq: bool,
}

/// A `goat2-pen up --foreground` daemon.
pub struct Node {
    proc: Proc,
    pub home: PathBuf,
    pub node_id: String,
    pub noise_pub_b64: String,
}

impl Node {
    pub fn start(root: &Root, name: &str, opts: &NodeOptions) -> Self {
        let mut cmd = root.command(name);
        if opts.require_pq {
            cmd.arg("--require-pq");
        }
        cmd.args([
            "up",
            "--foreground",
            "--no-service",
            "--zero-relay-anonymous=false",
            "--name",
            name,
        ]);
        for r in &opts.relays {
            cmd.args(["--relay", r]);
        }
        cmd.env(
            "GOAT2_PEN_DIRECT",
            if opts.direct { "127.0.0.1:0" } else { "off" },
        );
        let proc = Proc::spawn(cmd);
        let home = root.path().join(name);
        let mut node = Self {
            proc,
            home,
            node_id: String::new(),
            noise_pub_b64: String::new(),
        };
        // The child proved it started: its control socket answers.
        let status = poll_until("the daemon's control socket", || {
            node.try_call(r#"{"op":"status"}"#)
        });
        node.node_id = status["nodeId"].as_str().expect("nodeId").to_owned();
        let identity = root
            .command(name)
            .args(["identity", "--json"])
            .output()
            .expect("goat2-pen identity");
        let id: serde_json::Value =
            serde_json::from_slice(&identity.stdout).expect("identity json");
        node.noise_pub_b64 = id["noisePub"].as_str().expect("noisePub").to_owned();
        assert_eq!(id["nodeId"].as_str(), Some(node.node_id.as_str()));
        node
    }

    fn socket(&self) -> PathBuf {
        self.home.join("control.sock")
    }

    fn try_call(&self, line: &str) -> Option<serde_json::Value> {
        let mut s = UnixStream::connect(self.socket()).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        s.write_all(line.as_bytes()).ok()?;
        s.write_all(b"\n").ok()?;
        let mut answer = String::new();
        BufReader::new(s).read_line(&mut answer).ok()?;
        serde_json::from_str(&answer).ok()
    }

    pub fn status(&self) -> serde_json::Value {
        self.try_call(r#"{"op":"status"}"#).expect("status")
    }

    /// Waits until every relay URL in `urls` reports its uplink up.
    pub fn wait_uplinks(&self, urls: &[String]) {
        poll_until("the node's uplinks", || {
            let st = self.try_call(r#"{"op":"status"}"#)?;
            let relays = st["relays"].as_array()?;
            urls.iter()
                .all(|u| {
                    relays
                        .iter()
                        .any(|r| r["url"].as_str() == Some(u) && r["uplink"].as_str() == Some("up"))
                })
                .then_some(())
        });
    }

    /// The direct listener's address once it listens.
    pub fn direct_addr(&self) -> String {
        poll_until("the direct listener", || {
            let st = self.try_call(r#"{"op":"status"}"#)?;
            let d = st["direct"].as_str()?;
            d.parse::<std::net::SocketAddr>().ok().map(|_| d.to_owned())
        })
    }

    /// Registers `goat2` for the service on `port` (contract "Registration"); the registration lives as long as
    /// the returned value.
    pub fn register_goat2(&self, service: &EchoService) -> Registration {
        self.register_goat2_at(service.port, &service.key)
    }

    /// [Self::register_goat2] for any loopback service on `port` with the PENSVC/1 `key`.
    pub fn register_goat2_at(&self, port: u16, key: &[u8; 32]) -> Registration {
        let stream = UnixStream::connect(self.socket()).expect("control socket");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("read timeout");
        let mut reg = Registration {
            writer: stream.try_clone().expect("clone"),
            reader: BufReader::new(stream),
            list_gen: 0,
        };
        let answer = reg.op(&format!(
            r#"{{"op":"service.register","name":"goat2","port":{},"key":"{}"}}"#,
            port,
            encode_b64url(key)
        ));
        assert_eq!(answer["t"], "registered", "{answer}");
        reg
    }
}

/// A held `goat2` registration.
pub struct Registration {
    writer: UnixStream,
    reader: BufReader<UnixStream>,
    list_gen: u64,
}

impl Registration {
    fn op(&mut self, line: &str) -> serde_json::Value {
        self.writer.write_all(line.as_bytes()).expect("write op");
        self.writer.write_all(b"\n").expect("write op");
        let mut answer = String::new();
        self.reader.read_line(&mut answer).expect("op answer");
        serde_json::from_str(&answer).unwrap_or_else(|e| panic!("answer {answer:?}: {e}"))
    }

    /// Applies a client list of (list id, noisePub) (contract "service.clients").
    pub fn set_clients(&mut self, clients: &[(String, String)]) {
        self.list_gen += 1;
        let list: Vec<String> = clients
            .iter()
            .map(|(id, key)| format!(r#"{{"id":"{id}","noisePub":"{key}"}}"#))
            .collect();
        let answer = self.op(&format!(
            r#"{{"op":"service.clients","gen":{},"clients":[{}]}}"#,
            self.list_gen,
            list.join(",")
        ));
        assert_eq!(answer["t"], "clients", "{answer}");
    }

    /// Vouches for the applied list (contract v1.8).
    pub fn vouch(&mut self) {
        let answer = self.op(&format!(
            r#"{{"op":"service.clients.vouch","gen":{}}}"#,
            self.list_gen
        ));
        assert_eq!(answer["t"], "vouched", "{answer}");
    }
}

/// A loopback service that runs PENSVC/1 for each delivery and then echoes the inner WebSocket's text frames.
pub struct EchoService {
    pub port: u16,
    pub key: [u8; 32],
    /// The identity lines (`J`) of the deliveries it accepted.
    pub deliveries: Arc<Mutex<Vec<serde_json::Value>>>,
    /// Once set, each echo stops reading after its next message (a peer that stalls, so the phone's writer blocks).
    pub stall: Arc<AtomicBool>,
    _rt: tokio::runtime::Runtime,
}

impl EchoService {
    pub fn start() -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("service runtime");
        let mut key = [0u8; 32];
        getrandom_fill(&mut key);
        let listener = rt
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .expect("service listen");
        let port = listener.local_addr().expect("addr").port();
        let deliveries = Arc::new(Mutex::new(Vec::new()));
        let stall = Arc::new(AtomicBool::new(false));
        let (seen, stall_t) = (Arc::clone(&deliveries), Arc::clone(&stall));
        rt.spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let (seen, stall) = (Arc::clone(&seen), Arc::clone(&stall_t));
                tokio::spawn(async move {
                    if let Some((tcp, j)) = greet(tcp, &key).await {
                        seen.lock().unwrap().push(j);
                        echo(tcp, stall).await;
                    }
                });
            }
        });
        Self {
            port,
            key,
            deliveries,
            stall,
            _rt: rt,
        }
    }
}

fn getrandom_fill(buf: &mut [u8]) {
    getrandom::fill(buf).expect("OS randomness");
}

fn mac(key: &[u8; 32], parts: &[&[u8]]) -> Vec<u8> {
    let mut m = <HmacSha256 as Mac>::new_from_slice(key).expect("hmac key");
    for p in parts {
        m.update(p);
    }
    m.finalize().into_bytes().to_vec()
}

async fn read_line_bytewise(tcp: &mut tokio::net::TcpStream, cap: usize) -> Option<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let mut out = Vec::new();
    loop {
        let b = tcp.read_u8().await.ok()?;
        if b == b'\n' {
            return Some(out);
        }
        out.push(b);
        if out.len() > cap {
            return None;
        }
    }
}

/// The program's side of PENSVC/1. Line 3 is read byte by byte so nothing of the stream after it is consumed.
pub async fn greet(
    mut tcp: tokio::net::TcpStream,
    key: &[u8; 32],
) -> Option<(tokio::net::TcpStream, serde_json::Value)> {
    use tokio::io::AsyncWriteExt;
    let line1 = read_line_bytewise(&mut tcp, 128).await?;
    let line1 = String::from_utf8(line1).ok()?;
    let nd_text = line1.strip_prefix("PENSVC/1 ")?;
    assert_eq!(nd_text.len(), 43, "line 1 nonce");
    let nd = decode_b64url(nd_text).ok()?;
    let mut ng = [0u8; 32];
    getrandom_fill(&mut ng);
    let a = mac(key, &[format!("{PROTO}-svc/1 goat2").as_bytes(), &nd, &ng]);
    let line2 = format!("{} {}\n", encode_b64url(&ng), encode_b64url(&a));
    assert_eq!(line2.len(), 88);
    tcp.write_all(line2.as_bytes()).await.ok()?;
    let line3 = String::from_utf8(read_line_bytewise(&mut tcp, 4096).await?).ok()?;
    let (j, b) = line3.rsplit_once(' ')?;
    let want = mac(
        key,
        &[
            format!("{PROTO}-svc/1 pen").as_bytes(),
            &nd,
            &ng,
            j.as_bytes(),
        ],
    );
    assert_eq!(decode_b64url(b).ok()?, want, "line 3 MAC");
    Some((tcp, serde_json::from_str(j).ok()?))
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len() / 2)
        .filter_map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok())
        .collect()
}

async fn echo(tcp: tokio::net::TcpStream, stall: Arc<AtomicBool>) {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let mut cfg = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default();
    cfg.max_message_size = Some(16 << 20);
    cfg.max_frame_size = Some(16 << 20);
    let Ok(mut ws) = tokio_tungstenite::accept_async_with_config(tcp, Some(cfg)).await else {
        return;
    };
    while let Some(Ok(msg)) = ws.next().await {
        if stall.load(Ordering::Acquire) {
            // Hold the socket and read nothing more.
            std::future::pending::<()>().await;
        }
        let reply = match msg {
            // `client_ws.zstd/1` (Z1 tests): a negotiation is granted as offered; "bin:<hex>" is answered with those bytes
            // as one binary frame (a Z1 frame the test encoded), whether or not the socket negotiated anything.
            Message::Text(t) if t.contains("\"transport_negotiate\"") => {
                let offer: serde_json::Value = serde_json::from_str(&t).unwrap_or_default();
                Message::Text(
                    serde_json::json!({
                        "type": "transport_negotiated",
                        "reqId": offer["reqId"],
                        "granted": offer["offer"],
                    })
                    .to_string()
                    .into(),
                )
            }
            Message::Text(t) if t.starts_with("bin:") => Message::Binary(unhex(&t[4..]).into()),
            Message::Text(t) => Message::Text(t),
            Message::Close(_) => return,
            _ => continue,
        };
        if ws.send(reply).await.is_err() {
            return;
        }
    }
}

/// A TCP proxy that holds every connection until it is opened, then joins it to `upstream`: a relay the node
/// cannot reach yet without touching its other uplinks.
pub struct GatedProxy {
    pub addr: String,
    gate: Arc<(Mutex<bool>, Condvar)>,
    stop: Arc<AtomicBool>,
    /// Connections accepted so far (held until [Self::open]).
    pub arrived: Arc<std::sync::atomic::AtomicUsize>,
}

impl GatedProxy {
    pub fn start(upstream: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("proxy listen");
        let addr = listener.local_addr().expect("addr").to_string();
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let arrived = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let arrived_t = Arc::clone(&arrived);
        let (gate_t, stop_t, upstream) =
            (Arc::clone(&gate), Arc::clone(&stop), upstream.to_owned());
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                if stop_t.load(Ordering::Acquire) {
                    return;
                }
                let Ok(down) = conn else { continue };
                arrived_t.fetch_add(1, Ordering::AcqRel);
                let (gate, stop, upstream) =
                    (Arc::clone(&gate_t), Arc::clone(&stop_t), upstream.clone());
                std::thread::spawn(move || {
                    let (lock, cv) = &*gate;
                    let mut open = lock.lock().unwrap();
                    while !*open && !stop.load(Ordering::Acquire) {
                        open = cv.wait(open).unwrap();
                    }
                    drop(open);
                    if stop.load(Ordering::Acquire) {
                        return;
                    }
                    let Ok(up) = TcpStream::connect(&upstream) else {
                        return;
                    };
                    pipe_both(down, up);
                });
            }
        });
        Self {
            addr,
            gate,
            stop,
            arrived,
        }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn open(&self) {
        let (lock, cv) = &*self.gate;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
}

impl Drop for GatedProxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.gate.1.notify_all();
        let _ = TcpStream::connect(&self.addr);
    }
}

fn pipe_both(a: TcpStream, b: TcpStream) {
    let (a2, b2) = (a.try_clone().expect("clone"), b.try_clone().expect("clone"));
    let one = std::thread::spawn(move || copy_then_close(a, b2));
    copy_then_close(b, a2);
    let _ = one.join();
}

fn copy_then_close(mut from: TcpStream, mut to: TcpStream) {
    let _ = std::io::copy(&mut from, &mut to);
    let _ = to.shutdown(Shutdown::Write);
}
