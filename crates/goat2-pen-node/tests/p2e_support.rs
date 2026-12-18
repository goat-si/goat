//! Fixtures the P2-E tests share; each `p2e_*.rs` includes this file with `#[path]` (built alone it holds no test).
//! Every home is a fresh temporary folder, never a live data home; the daemon's ready callback is awaited before any
//! deadline starts, and the fake programs and members answer before a test waits on them (AGENTS.md fake-child rule).
#![allow(dead_code)]
#![cfg(unix)]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use goat2_pen_net::conn::{BoxConn, Link};
use goat2_pen_net::splice::{SpliceError, splice};
use goat2_pen_node::runtime::{ControlLimits, Core, Daemon, Lane, Options, StopReason};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::record::{self, Card, RecordFields, TYPE_ADMIT, TYPE_REVOKE};
use goat2_pen_proto::tokens::service::{parse_answer, service_mac};
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;
use goat2_pen_store::config::Config;
use goat2_pen_store::mesh_file::MeshFile;
use tokio::io::{
    AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader, DuplexStream,
};
use tokio::net::{TcpListener, TcpStream, UnixStream};
use tokio::task::JoinHandle;

pub const CHECK: &[u8] = b"{\"op\":\"status\",\"continue\":true}\n";
pub const UNVERIFIED: &[u8] =
    b"{\"error\":\"pen impl: unverified client\",\"code\":\"impl_unverified\"}\n";
/// Bound on any wait (only after the daemon or the fake reported ready).
pub const WAIT: Duration = Duration::from_secs(10);
/// A registration key, 32 bytes of 7 as base64url.
pub const KEY: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc";
pub const KEY_BYTES: [u8; 32] = [7; 32];

pub struct Scratch {
    pub dir: tempfile::TempDir,
    pub home: Home,
    pub id: PenIdentity,
}

/// A home with an identity, a config with `relays`, and a mesh founded by node-a.
pub fn scratch(relays: &[&str]) -> Scratch {
    let dir = tempfile::Builder::new()
        .prefix("p2e-")
        .tempdir_in("/tmp")
        .unwrap();
    let home = Home::open_dir_with(
        ChannelTag::Release,
        &dir.path().join("pen"),
        Some(dir.path()),
    )
    .unwrap();
    let (id, _) = home.ensure_identity().unwrap();
    let mut c = Config {
        name: "node-a".into(),
        ..Config::default()
    };
    c.set_relays(&relays.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
    home.save_config(&c).unwrap();
    MeshFile::found(
        &home,
        record::EPOCH_SHARED,
        &id,
        "node-a",
        1_700_000_000_000,
    )
    .unwrap();
    Scratch { dir, home, id }
}

impl Scratch {
    pub fn sock(&self) -> PathBuf {
        self.home.path("control.sock")
    }

    pub fn options(&self, f: impl FnOnce(&mut ControlLimits)) -> Options {
        let mut o = Options::new(self.home.clone());
        o.log = Arc::new(|_| {});
        f(&mut o.limits);
        o
    }

    /// Admits a member `name` (seeded from `seed`) into mesh.json before the daemon starts.
    pub fn add_peer(&self, seed: u8, name: &str, addrs: Option<Vec<String>>) -> PenIdentity {
        let peer = PenIdentity::from_seeds([seed; 32], [seed.wrapping_add(1); 32]).unwrap();
        let mut m = MeshFile::load(&self.home).unwrap().unwrap();
        m.set.self_key = self.id.sign_pub_b64();
        let mesh = m.set.mesh_id.clone();
        let card = Card::make(
            &peer,
            ChannelTag::Release,
            &mesh,
            &self.id.node_id(),
            "CQkJCQkJCQkJCQkJCQkJCQ",
            name,
        )
        .unwrap();
        m.set
            .append(
                &self.id,
                TYPE_ADMIT,
                1_700_000_000_100 + i64::from(seed),
                &RecordFields {
                    card: Some(card),
                    ..RecordFields::default()
                },
            )
            .unwrap();
        if let Some(addrs) = addrs {
            // a member's own addrs record, signed by it as its first record (the set's counter is node-a's)
            let mine = m.set.self_n;
            m.set.self_n = 0;
            m.set
                .append(
                    &peer,
                    record::TYPE_ADDRS,
                    1_700_000_000_200 + i64::from(seed),
                    &RecordFields {
                        addrs: Some(addrs),
                        ..RecordFields::default()
                    },
                )
                .unwrap();
            m.set.self_n = mine;
        }
        m.save(&self.home).unwrap();
        peer
    }

    /// Revokes `peer` through the daemon's single mesh writer.
    pub fn revoke(&self, core: &Arc<Core>, peer: &PenIdentity) {
        let me = PenIdentity::from_seeds(*self.id.sign_seed(), *self.id.noise_priv()).unwrap();
        let sub = peer.sign_pub_b64();
        core.commit_mesh(move |m| {
            m.set
                .append(
                    &me,
                    TYPE_REVOKE,
                    1_700_000_001_000,
                    &RecordFields {
                        subjects: Some(vec![sub]),
                        ..RecordFields::default()
                    },
                )
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
        .unwrap();
    }
}

pub struct Running {
    pub core: Arc<Core>,
    pub task: JoinHandle<Result<StopReason, String>>,
}

/// Stands in for lane P2-C: uplinks that are never opened, so a node with relays and another member may start.
pub struct NoLinks;

impl goat2_pen_node::runtime::ports::LinkDriver for NoLinks {
    fn start(&self, _: &Arc<Core>, _: &goat2_pen_node::runtime::ports::RelayPlan) {}
    fn stop(&self, _: &Arc<Core>, _: &str) {}
}

impl Lane for NoLinks {
    fn name(&self) -> &'static str {
        "no-links"
    }

    fn install(&self, at: &mut goat2_pen_node::Install<'_>) -> Result<(), String> {
        at.links(Arc::new(NoLinks))
    }
}

/// Starts a daemon with `lanes` and waits for its ready callback.
pub async fn start(opts: Options, lanes: &[&dyn Lane]) -> Running {
    let mut opts = opts;
    let (tx, rx) = tokio::sync::oneshot::channel();
    opts.ready = Some(Box::new(move || {
        let _ = tx.send(());
    }));
    let mut d = Daemon::new(opts).unwrap();
    for l in lanes {
        d.install(*l).unwrap();
    }
    let core = Arc::clone(d.core());
    let task = tokio::spawn(async move {
        d.run(std::future::pending())
            .await
            .map_err(|e| e.to_string())
    });
    tokio::time::timeout(WAIT, rx).await.unwrap().unwrap();
    Running { core, task }
}

/// One control connection.
pub struct Client {
    pub r: BufReader<tokio::net::unix::OwnedReadHalf>,
    pub w: tokio::net::unix::OwnedWriteHalf,
}

impl Client {
    pub async fn connect(s: &Scratch) -> Client {
        let (r, w) = UnixStream::connect(s.sock()).await.unwrap().into_split();
        Client {
            r: BufReader::new(r),
            w,
        }
    }

    /// A connection on which the implementation check passed.
    pub async fn verified(s: &Scratch) -> Client {
        let mut c = Client::connect(s).await;
        c.send(CHECK).await;
        assert!(c.line().await.starts_with(b"{\"impl\":\"rust\","));
        c
    }

    pub async fn send(&mut self, b: &[u8]) {
        self.w.write_all(b).await.unwrap();
    }

    /// The next line, empty at EOF.
    pub async fn line(&mut self) -> Vec<u8> {
        let mut b = Vec::new();
        tokio::time::timeout(WAIT, self.r.read_until(b'\n', &mut b))
            .await
            .unwrap()
            .unwrap();
        b
    }

    pub async fn json(&mut self) -> serde_json::Value {
        let l = self.line().await;
        serde_json::from_slice(&l).unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&l)))
    }

    /// Reads exactly `n` raw bytes.
    pub async fn bytes(&mut self, n: usize) -> Vec<u8> {
        let mut b = vec![0u8; n];
        tokio::time::timeout(WAIT, self.r.read_exact(&mut b))
            .await
            .unwrap()
            .unwrap();
        b
    }

    /// Whether the daemon closed its side: EOF before `WAIT`.
    pub async fn eof(&mut self) -> bool {
        let mut b = Vec::new();
        matches!(
            tokio::time::timeout(WAIT, self.r.read_to_end(&mut b)).await,
            Ok(Ok(_))
        )
    }
}

/// Registers `name` on a verified connection; the holder and its registered answer.
pub async fn register(s: &Scratch, name: &str, port: u16) -> (Client, serde_json::Value) {
    let mut c = Client::verified(s).await;
    c.send(format!("{{\"op\":\"service.register\",\"name\":\"{name}\",\"port\":{port},\"key\":\"{KEY}\"}}\n").as_bytes())
        .await;
    let j = c.json().await;
    (c, j)
}

/// Waits (bounded, polling a condition after ready) until `f` holds.
pub async fn until(mut f: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !f() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "condition not reached in time"
        );
        // discipline-allow: test-fixed-sleep bounded poll of a condition after ready, never a sleep then read
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The member's end of a session: `link` spliced to a byte stream the test holds; the splice's result when it ends.
pub fn member_side(link: BoxConn) -> (DuplexStream, JoinHandle<Result<(), SpliceError>>) {
    let (mine, theirs) = tokio::io::duplex(1 << 20);
    let task = tokio::spawn(async move {
        let (r, w) = tokio::io::split(theirs);
        splice(&*link, r, w, true).await
    });
    (mine, task)
}

/// The close code a member's splice ended with (0 for a clean end).
pub async fn close_code(task: JoinHandle<Result<(), SpliceError>>) -> u16 {
    match tokio::time::timeout(WAIT, task).await.unwrap().unwrap() {
        Ok(()) => 0,
        Err(e) => e.err.code(),
    }
}

/// A program serving a name over PENSVC/1 on a loopback port.
pub struct Program {
    pub listener: TcpListener,
    pub port: u16,
}

impl Program {
    pub async fn bind() -> Program {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        Program { listener, port }
    }

    /// Accepts one delivery and answers line 1 with a proof made with `key`; the connection and the nonce.
    pub async fn answer(&self, key: &[u8], name: &str) -> (TcpStream, [u8; 32], [u8; 32]) {
        let (mut c, _) = tokio::time::timeout(WAIT, self.listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut line1 = vec![0u8; 53];
        c.read_exact(&mut line1).await.unwrap();
        assert!(line1.starts_with(b"PENSVC/1 ") && line1.ends_with(b"\n"));
        let nd: [u8; 32] = goat2_pen_proto::tokens::service::decode_key32(
            std::str::from_utf8(&line1[9..52]).unwrap(),
        )
        .unwrap();
        let ng = [5u8; 32];
        let a = service_mac(key, &format!("goat2-pen-svc/1 {name}"), &[&nd, &ng]);
        let b64 = |b: &[u8]| goat2_pen_proto::identity::encode_b64url(b);
        let answer = format!("{} {}\n", b64(&ng), b64(&a));
        assert!(parse_answer(answer.as_bytes()).is_some());
        c.write_all(answer.as_bytes()).await.unwrap();
        (c, nd, ng)
    }

    /// Reads line 3 and checks its proof; the identity line J.
    pub async fn identity(c: &mut TcpStream, nd: &[u8; 32], ng: &[u8; 32]) -> String {
        let mut line = Vec::new();
        let mut one = [0u8; 1];
        loop {
            tokio::time::timeout(WAIT, c.read_exact(&mut one))
                .await
                .unwrap()
                .unwrap();
            if one[0] == b'\n' {
                break;
            }
            line.push(one[0]);
        }
        let line = String::from_utf8(line).unwrap();
        let (j, b) = line.rsplit_once(' ').unwrap();
        let want = service_mac(&KEY_BYTES, "goat2-pen-svc/1 pen", &[nd, ng, j.as_bytes()]);
        assert_eq!(
            b,
            goat2_pen_proto::identity::encode_b64url(&want),
            "line 3 proves the key"
        );
        j.to_owned()
    }
}

/// Reads until the peer closes; whatever came.
pub async fn read_all(r: &mut (impl tokio::io::AsyncRead + Unpin)) -> Vec<u8> {
    let mut b = Vec::new();
    tokio::time::timeout(WAIT, r.read_to_end(&mut b))
        .await
        .unwrap()
        .unwrap();
    b
}

/// The other end of a link as a plain link (the fake opener's half).
pub fn link_pair() -> (Arc<dyn Link>, BoxConn) {
    let (a, b) = goat2_pen_net::conn::pipe();
    (a as Arc<dyn Link>, b)
}

/// A session link whose next `recv`, once armed and woken, stops inside its poll (a synchronous wait) before it reads
/// the underlying link, and whose `close` completes only on a later poll: the reviewer's repro of a transition that
/// returns while a splice poll is already running and the transport has not closed yet.
pub struct PausingLink {
    pub inner: Arc<dyn Link>,
    pub wake: tokio::sync::Notify,
    paused: std::sync::Mutex<Option<std::sync::mpsc::Sender<()>>>,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

/// The test's handles: told when the poll paused, and the release.
pub struct Pause {
    pub paused: std::sync::mpsc::Receiver<()>,
    pub release: std::sync::mpsc::Sender<()>,
}

impl PausingLink {
    pub fn new(inner: Arc<dyn Link>) -> (Arc<PausingLink>, Pause) {
        let (ptx, paused) = std::sync::mpsc::channel();
        let (release, rrx) = std::sync::mpsc::channel();
        let l = Arc::new(PausingLink {
            inner,
            wake: tokio::sync::Notify::new(),
            paused: std::sync::Mutex::new(Some(ptx)),
            release: std::sync::Mutex::new(rrx),
        });
        (l, Pause { paused, release })
    }
}

impl Link for PausingLink {
    fn send<'a>(
        &'a self,
        p: &'a [u8],
    ) -> futures_util::future::BoxFuture<'a, Result<(), goat2_pen_net::conn::LinkError>> {
        self.inner.send(p)
    }

    fn recv(
        &self,
    ) -> futures_util::future::BoxFuture<'_, Result<Vec<u8>, goat2_pen_net::conn::LinkError>> {
        Box::pin(async move {
            let armed = self.paused.lock().unwrap().take();
            if let Some(tx) = armed {
                self.wake.notified().await;
                // resumed: stop inside this poll until the test released it, then read in the same poll
                let _ = tx.send(());
                let _ = self.release.lock().unwrap().recv_timeout(WAIT);
            }
            self.inner.recv().await
        })
    }

    fn close(&self, code: u16) -> futures_util::future::BoxFuture<'_, ()> {
        Box::pin(async move {
            tokio::task::yield_now().await;
            self.inner.close(code).await;
        })
    }
}

/// Waits (bounded, on a blocking thread) until the paused poll reports.
pub async fn paused(p: Pause) -> std::sync::mpsc::Sender<()> {
    let Pause { paused, release } = p;
    tokio::task::spawn_blocking(move || paused.recv_timeout(WAIT).unwrap())
        .await
        .unwrap();
    release
}
