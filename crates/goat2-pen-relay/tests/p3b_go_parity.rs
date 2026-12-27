//! Lane P3-B against the Go oracle: each scenario runs step by step on the tunnel paths (over `p3b_support::ModelRoom`)
//! and on a real Go `goat2-pen relay serve --plain --enable-v2-tunnel` built from this checkout, and after every step
//! what the uplink and each tunnel socket received must match. The Go side is driven over WebSockets: an uplink that
//! answers the challenge with a fresh identity, and tunnel clients. Each socket's events are compared in order,
//! except that a run of CLOSE frames toward the uplink is compared as a set, because Go walks a tunnel's streams in
//! map order when it closes them. The model's bucket clock follows real time, as Go's does.
//!
//! The Go child runs in a scratch `HOME` with an empty environment but `PATH`, never a live data home.
#![cfg(unix)]

mod p3b_support;
mod recorded;

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use goat2_pen_proto::challenge;
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::wire::{self, MuxFrame};
use goat2_pen_relay::room::RoomConfig;
use goat2_pen_relay::tunnel::TunnelConfig;
use p3b_support::{Ev, ModelRoom};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

/// Bound on waiting for one expected event.
const WAIT: Duration = Duration::from_secs(10);
/// How long a socket must stay quiet at the end of a scenario (a receive bounded by it, which returns at once on an
/// extra event).
const QUIET: Duration = Duration::from_millis(300);

fn goat2_pen() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("p3b-goat2-pen");
        let pen = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pen");
        let ok = Command::new("go")
            .current_dir(pen)
            .args(["build", "-o"])
            .arg(&out)
            .arg(".")
            .status()
            .expect("go is required for the Go oracle")
            .success();
        assert!(ok, "go build of goat2-pen failed");
        out
    })
    .clone()
}

/// Kills and reaps a child on drop, from the moment it is spawned.
struct Reaped(Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// One Go relay child with v2 tunnels on.
struct GoRelay {
    _child: Reaped,
    url: String,
    _home: tempfile::TempDir,
}

impl GoRelay {
    fn spawn() -> Self {
        let home = tempfile::tempdir().unwrap();
        let mut child = Reaped(
            Command::new(goat2_pen())
                .env_clear()
                .env("PATH", std::env::var_os("PATH").unwrap_or_default())
                .env("HOME", home.path())
                .args([
                    "relay",
                    "serve",
                    "--plain",
                    "--listen",
                    "127.0.0.1:0",
                    "--enable-v2-tunnel",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn goat2-pen relay serve"),
        );
        let stdout = child.0.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut r = BufReader::new(stdout);
            let mut line = String::new();
            let _ = r.read_line(&mut line);
            let _ = tx.send(line.clone());
            while matches!(r.read_line(&mut line), Ok(n) if n > 0) {
                line.clear();
            }
        });
        let line = rx
            .recv_timeout(Duration::from_secs(60))
            .expect("listening line");
        let addr = line
            .strip_prefix("goat2-pen relay listening on ")
            .and_then(|r| r.split_whitespace().next())
            .unwrap_or_else(|| panic!("unexpected relay line {line:?}"))
            .to_owned();
        Self {
            _child: child,
            url: format!("http://{addr}"),
            _home: home,
        }
    }
}

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// A WebSocket to the Go relay: its write half and what a reader task saw (binary frames and the close; text such as
/// ACKs and pongs is the transport's, not the tunnel's, and is skipped).
struct GoSock {
    tx: Option<SplitSink<Ws, Message>>,
    rx: mpsc::UnboundedReceiver<Ev>,
    reader: JoinHandle<()>,
    gone: bool,
}

impl GoSock {
    fn start(ws: Ws) -> Self {
        let (tx, rx_ws) = ws.split();
        let (etx, rx) = mpsc::unbounded_channel();
        let reader = tokio::spawn(read_events(rx_ws, etx));
        Self {
            tx: Some(tx),
            rx,
            reader,
            gone: false,
        }
    }

    async fn send(&mut self, b: Vec<u8>) {
        self.try_send(b).await.expect("write to the Go relay");
    }

    async fn try_send(&mut self, b: Vec<u8>) -> Result<(), tokio_tungstenite::tungstenite::Error> {
        self.tx
            .as_mut()
            .unwrap()
            .send(Message::Binary(b.into()))
            .await
    }

    /// Close with a code, or drop the connection without a close frame (`None`, the relay sees 1006).
    async fn gone(&mut self, code: Option<u16>) {
        self.gone = true;
        match code {
            Some(code) => {
                let frame = CloseFrame {
                    code: CloseCode::from(code),
                    reason: "".into(),
                };
                let _ = self
                    .tx
                    .as_mut()
                    .unwrap()
                    .send(Message::Close(Some(frame)))
                    .await;
            }
            None => {
                self.reader.abort();
                let _ = (&mut self.reader).await;
                self.tx = None;
            }
        }
    }

    async fn take(&mut self, n: usize) -> Vec<Ev> {
        let mut got = Vec::with_capacity(n);
        while got.len() < n {
            match tokio::time::timeout(WAIT, self.rx.recv()).await {
                Ok(Some(ev)) => got.push(ev),
                _ => break,
            }
        }
        got
    }

    async fn quiet(&mut self) -> Vec<Ev> {
        let mut extra = Vec::new();
        while let Ok(Some(ev)) = tokio::time::timeout(QUIET, self.rx.recv()).await {
            extra.push(ev);
        }
        extra
    }
}

async fn read_events(mut rx: SplitStream<Ws>, tx: mpsc::UnboundedSender<Ev>) {
    while let Some(msg) = rx.next().await {
        match msg {
            Ok(Message::Binary(b)) => {
                let _ = tx.send(Ev::frame(&b));
            }
            Ok(Message::Close(frame)) => {
                let code = frame.map_or(1005, |f| u16::from(f.code));
                let _ = tx.send(Ev::Closed(code));
                return;
            }
            Ok(_) => {}
            Err(_) => return,
        }
    }
}

async fn dial(url: &str, path: &str) -> Ws {
    let u = wire::websocket_url(url, path).unwrap();
    tokio_tungstenite::connect_async(u)
        .await
        .expect("dial the Go relay")
        .0
}

/// An authenticated uplink for a fresh node, and its node id. The relay says nothing when the answer is accepted, so
/// probe tunnels prove it: each sends OPEN for SID 0, which Go answers with 4404 while the node is offline (at accept)
/// and with 4402 once it is online (§openTunnelStream§'s first check). Neither takes a room SID or reaches the uplink.
async fn uplink(url: &str) -> (GoSock, String) {
    let id = PenIdentity::generate().unwrap();
    let node = id.node_id();
    let mut ws = dial(url, &format!("/v1/node/{node}")).await;
    let challenge = loop {
        match tokio::time::timeout(WAIT, ws.next()).await {
            Ok(Some(Ok(Message::Binary(b)))) => break b,
            Ok(Some(Ok(_))) => continue,
            other => panic!("no challenge: {other:?}"),
        }
    };
    let origin = wire::relay_origin(url).unwrap();
    let answer = challenge::answer(&id, &origin, &challenge).unwrap();
    ws.send(Message::Binary(answer.into())).await.unwrap();
    let up = GoSock::start(ws);
    let deadline = tokio::time::Instant::now() + WAIT;
    while tokio::time::Instant::now() < deadline {
        let mut probe = GoSock::start(dial(url, &format!("/v2/tunnel/{node}")).await);
        // While the node is offline Go may close the probe 4404 before this write: the close is still read below.
        let _ = probe.try_send(MuxFrame::open(0).encode()).await;
        let got = probe.take(1).await;
        match got[..] {
            [Ev::Closed(4404)] => continue,
            [Ev::Closed(4402)] => return (up, node),
            _ => panic!("probe tunnel saw {got:?}"),
        }
    }
    panic!("the uplink never came online");
}

/// One step, applied to both rooms.
#[derive(Clone, Debug)]
enum Step {
    /// A new tunnel socket (they are numbered in order).
    Tunnel,
    /// A binary message from tunnel `i`.
    Frame(usize, Vec<u8>),
    /// The node's DATA or CLOSE for a room SID.
    NodeData(u32, Vec<u8>),
    NodeClose(u32, u16),
    /// Tunnel `i` closes with a code, or its connection drops (`None`).
    TunnelGone(usize, Option<u16>),
    /// The uplink's connection drops.
    DropUplink,
}

fn open(t: usize, sid: u32) -> Step {
    Step::Frame(t, MuxFrame::open(sid).encode())
}

fn data(t: usize, sid: u32, b: &[u8]) -> Step {
    Step::Frame(t, MuxFrame::data(sid, b.to_vec()).encode())
}

fn close(t: usize, sid: u32, code: u16) -> Step {
    Step::Frame(t, MuxFrame::close(sid, code).encode())
}

/// Go walks a tunnel's streams in map order when it closes them, so each run of consecutive CLOSE frames toward the
/// uplink is compared as a set; every other event keeps its order.
fn close_runs_sorted(mut v: Vec<Ev>) -> Vec<Ev> {
    let mut i = 0;
    while i < v.len() {
        let mut j = i;
        while j < v.len() && matches!(v[j], Ev::Close(..)) {
            j += 1;
        }
        v[i..j].sort();
        i = j.max(i + 1);
    }
    v
}

/// An event as the recording writes it: a long payload as its length and digest.
fn told(ev: &Ev) -> String {
    match ev {
        Ev::Open(sid) => format!("open {sid}"),
        Ev::Data(sid, b) if b.len() > 64 => {
            format!("data {sid} {} bytes {}", b.len(), recorded::sha256(b))
        }
        Ev::Data(sid, b) => format!("data {sid} {:?}", String::from_utf8_lossy(b)),
        Ev::Close(sid, code) => format!("close {sid} {code}"),
        Ev::Closed(code) => format!("closed {code}"),
    }
}

/// Run `steps` on the model and on the Go relay, comparing every socket after every step.
async fn differential(name: &str, steps: Vec<Step>) {
    let relay = GoRelay::spawn();
    let (mut up, node) = uplink(&relay.url).await;
    let mut tunnels: Vec<GoSock> = Vec::new();
    let mut up_gone = false;
    let mut rm = ModelRoom::new(
        TunnelConfig {
            enable_v2: true,
            ..TunnelConfig::default()
        },
        RoomConfig::default(),
    );
    let mut compared = 0usize;
    let mut said: Vec<Vec<String>> = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        // Go's buckets refill on its real clock, so the model's follows real time too.
        rm.now = std::time::Instant::now();
        let mut skip_tunnel = None;
        match step.clone() {
            Step::Tunnel => {
                rm.add_tunnel(ModelRoom::sock("127.0.0.1", false));
                tunnels.push(GoSock::start(
                    dial(&relay.url, &format!("/v2/tunnel/{node}")).await,
                ));
            }
            Step::Frame(t, b) => {
                rm.frame(t, &b);
                tunnels[t].send(b).await;
            }
            Step::NodeData(sid, b) => {
                rm.node_data(sid, &b);
                up.send(MuxFrame::data(sid, b).encode()).await;
            }
            Step::NodeClose(sid, code) => {
                rm.node_close(sid, code);
                up.send(MuxFrame::close(sid, code).encode()).await;
            }
            Step::TunnelGone(t, code) => {
                rm.tunnel_gone(t, code.unwrap_or(1006));
                tunnels[t].gone(code).await;
                // What the closing side gets back is the WebSocket library's echo (P3-A's transport).
                skip_tunnel = Some(t);
            }
            Step::DropUplink => {
                rm.drop_uplink();
                up.gone(None).await;
                up_gone = true;
            }
        }
        let want_up = rm.take_uplink();
        let mut step_said = Vec::new();
        if !up_gone {
            let got = up.take(want_up.len()).await;
            let sorted = close_runs_sorted(got.clone());
            step_said.extend(sorted.iter().map(|e| format!("uplink: {}", told(e))));
            assert_eq!(
                close_runs_sorted(got),
                close_runs_sorted(want_up.clone()),
                "{name}: step {i} {step:?}: uplink (Go left, Rust right)"
            );
            compared += want_up.len();
        }
        for (t, sock) in tunnels.iter_mut().enumerate() {
            let want = rm.take_tunnel(t);
            if skip_tunnel == Some(t) || sock.gone {
                continue;
            }
            let got = sock.take(want.len()).await;
            step_said.extend(got.iter().map(|e| format!("tunnel {t}: {}", told(e))));
            assert_eq!(
                got, want,
                "{name}: step {i} {step:?}: tunnel {t} (Go left, Rust right)"
            );
            compared += want.len();
            if got.iter().any(|e| matches!(e, Ev::Closed(_))) {
                sock.gone = true;
            }
        }
        said.push(step_said);
    }
    if !up_gone {
        assert_eq!(up.quiet().await, [], "{name}: uplink got more from Go");
    }
    for (t, sock) in tunnels.iter_mut().enumerate() {
        if !sock.gone {
            assert_eq!(
                sock.quiet().await,
                [],
                "{name}: tunnel {t} got more from Go"
            );
        }
    }
    assert!(compared > 0, "{name}: compared nothing");
    recorded::record(
        "p3b_go_parity",
        name,
        serde_json::json!(recorded::sha256(format!("{steps:?}").as_bytes())),
        serde_json::json!(said),
    );
}

/// SID mapping both ways, client and node closes with their code rules, frames for unknown or closed SIDs, the
/// tunnel closing with a code and dropping, the uplink dropping, and a tunnel to an offline node.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p3b_go_parity_lifecycle_and_close_codes() {
    let mut s = vec![Step::Tunnel];
    for sid in [10, 20, 30] {
        s.push(open(0, sid));
    }
    for (sid, rsid) in [(10u32, 1u32), (20, 2), (30, 3)] {
        s.push(Step::NodeData(rsid, format!("hello-{sid}").into_bytes()));
    }
    s.extend([
        data(0, 10, b"from-10"),
        data(0, 20, b"from-20"),
        data(0, 10, &[b'z'; 50_000]),
        Step::NodeData(3, vec![b'y'; 50_000]),
        close(0, 10, 4000),
        Step::NodeClose(2, 4001),
        data(0, 30, b"still-alive"),
        data(0, 99, b"nobody"),
        close(0, 99, 4000),
        Step::NodeData(1, b"closed".to_vec()),
        Step::NodeClose(1, 4000),
    ]);
    // Client closes: 999 and 5000 reach the uplink as 1000, 1001 and 1006 as they are.
    for (sid, code) in [(40, 999), (41, 1001), (42, 1006), (43, 5000), (44, 3000)] {
        s.push(open(0, sid));
        s.push(close(0, sid, code));
    }
    // Node closes reach the tunnel as sendable codes: 1001 and 2999 as 1000.
    s.extend([
        open(0, 50),
        Step::NodeClose(9, 1001),
        open(0, 51),
        Step::NodeClose(10, 2999),
        open(0, 52),
        Step::NodeClose(11, 4999),
        Step::TunnelGone(0, Some(4000)),
        Step::Tunnel,
        open(1, 100),
        open(1, 200),
        Step::NodeData(12, b"answered".to_vec()),
        Step::TunnelGone(1, None),
        Step::Tunnel,
        open(2, 1),
        open(2, 2),
        Step::DropUplink,
        Step::Tunnel,
    ]);
    differential("lifecycle", s).await;
}

/// Every frame `onTunnelFrame` refuses closes the tunnel 4402 and tells the uplink about each stream.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p3b_go_parity_protocol_errors() {
    let bad: [&[u8]; 9] = [
        &[1, 1, 0, 0, 0],
        &[1, 0, 0, 0, 0],
        &[1, 2],
        &[1, 9, 0, 0, 0, 0xaa],
        &[3, 1, 0, 0, 0, 1],
        &[3, 1, 0, 0, 0, 1, 2, 3],
        &[4, 1, 0, 0, 0],
        &[7, 1, 0, 0, 0],
        &[9, 1, 0, 0, 0],
    ];
    let mut s = Vec::new();
    for (t, b) in bad.iter().enumerate() {
        s.extend([Step::Tunnel, open(t, 1), open(t, 2)]);
        s.push(Step::Frame(t, b.to_vec()));
    }
    differential("protocol errors", s).await;
}

/// The per-node pending cap across two tunnels from one source: past 128 pending streams the oldest goes 4429. Another
/// tunnel's stream costs the opener nothing; its own cost a token of its rejected-open bucket (burst 16), and the
/// seventeenth own eviction at once closes it 4429 with every stream it still had.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p3b_go_parity_pending_evictions_and_the_reject_bucket() {
    let mut s = vec![Step::Tunnel, Step::Tunnel];
    for sid in 1..=100 {
        s.push(open(0, sid));
    }
    for sid in 1..=28 {
        s.push(open(1, sid));
    }
    // 128 pending: tunnel 1 evicts tunnel 0's oldest twice and pays nothing.
    s.push(open(1, 29));
    s.push(open(1, 30));
    // Tunnel 0 now evicts its own oldest each time: sixteen pass, the seventeenth closes it.
    for sid in 101..=117 {
        s.push(open(0, sid));
    }
    s.push(Step::TunnelGone(1, Some(1000)));
    differential("pending evictions", s).await;
}
