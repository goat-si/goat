//! Shared fixtures of lane P2-D's live tests (`p2d_go_initiator.rs`, `p2d_go_relay.rs`), included with `#[path]`:
//! the P1-A Go initiator built from this checkout, Rust `relay serve --plain` children,
//! scratch homes, daemons in this process with the sessions lane, mesh edits (admit, revoke), a link to the Go
//! initiator over its framed stdio, an echo desk and an uplink driver for the tests.
//!
//! Every home is a fresh temporary folder, never a live data home; every child runs with the host's runtime
//! variables scrubbed (AGENTS.md self-hosting rule), proves it started (its ready line) before any test deadline, and
//! is killed and reaped on drop.
#![allow(dead_code)]
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use futures_util::future::BoxFuture;
use goat2_pen_net::clock::Cancel;
use goat2_pen_net::conn::{BoxConn, Conn, Inbox, Link, LinkError};
use goat2_pen_net::socket::NetEnv;
use goat2_pen_net::uplink::{AcceptQueue, Uplink, UplinkOptions};
use goat2_pen_node::runtime::ports::{LinkDriver, RelayPlan};
use goat2_pen_node::runtime::{Core, Daemon, Install, Lane, Options, StopReason};
use goat2_pen_node::sessions::{Decision, Desk, Offer, Secure, Served, Sessions, SessionsLane};
use goat2_pen_proto::identity::{PenIdentity, decode_key_32};
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::record::{self, Card, CardBody, RecordFields, TYPE_ADMIT, TYPE_REVOKE};
use goat2_pen_proto::noise::PqMode;
use goat2_pen_proto::strictjson::{self, Value};
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;
use goat2_pen_store::config::Config;
use goat2_pen_store::mesh_file::MeshFile;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

/// Bound on any wait once the children and daemons reported ready.
pub const WAIT: Duration = Duration::from_secs(30);

pub fn pen_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pen")
}

fn go_build(out: &str, pkg: &str) -> PathBuf {
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(out);
    let mut build = Command::new("go");
    build
        .current_dir(pen_dir())
        .args(["build", "-o", out.to_str().expect("utf8 path"), pkg]);
    goat2_engine_api::process::scrub_host_runtime_env(&mut build);
    assert!(
        build.status().expect("invoke go build").success(),
        "go build {pkg} failed"
    );
    out
}

/// The P1-A Go initiator fixture (`session.InitiateHandshake` and `Confirm` over framed stdio).
pub fn initiator_bin() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        go_build(
            "p2d-go-initiator",
            "./conformance-vectors/host/cmd/initiator",
        )
    })
    .clone()
}

/// A command for a peer child: host variables scrubbed, `HOME` in `home`.
pub fn peer_command(bin: &Path, home: &Path) -> Command {
    let mut cmd = Command::new(bin);
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    cmd.env("HOME", home);
    cmd
}

/// Kills and reaps a child on drop.
pub struct Reaped(pub Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

/// One `goat2-pen relay serve --plain` child.
pub struct PenRelay {
    _child: Reaped,
    pub url: String,
    _home: tempfile::TempDir,
}

impl PenRelay {
    pub fn spawn() -> Self {
        let home = tempfile::Builder::new()
            .prefix("p2d-relay-")
            .tempdir_in("/tmp")
            .unwrap();
        let mut cmd = peer_command(goat2_pen_testkit::pen_binary(), home.path());
        cmd.args(["relay", "serve", "--plain", "--listen", "127.0.0.1:0"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = Reaped(cmd.spawn().expect("spawn goat2-pen relay serve"));
        let stdout = child.0.stdout.take().expect("relay stdout");
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            let mut r = BufReader::new(stdout);
            let mut line = String::new();
            if r.read_line(&mut line).is_ok() {
                let _ = tx.send(line.clone());
            }
            line.clear();
            while matches!(r.read_line(&mut line), Ok(n) if n > 0) {
                line.clear();
            }
        });
        let line = rx
            .recv_timeout(Duration::from_secs(60))
            .expect("relay listening line");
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

/// A scratch home with an identity and a config.
pub struct Scratch {
    pub dir: tempfile::TempDir,
    pub home: Home,
    pub id: PenIdentity,
}

pub fn scratch(name: &str, relays: &[String]) -> Scratch {
    let dir = tempfile::Builder::new()
        .prefix("p2d-")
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
        name: name.into(),
        ..Config::default()
    };
    c.set_relays(relays);
    home.save_config(&c).unwrap();
    Scratch { dir, home, id }
}

impl Scratch {
    /// Founds a mesh with this node as its only member.
    pub fn found(&self, name: &str) {
        MeshFile::found(
            &self.home,
            record::EPOCH_SHARED,
            &self.id,
            name,
            1_700_000_000_000,
        )
        .unwrap();
    }

    /// Writes `founder`'s mesh as this home's own.
    pub fn copy_mesh_from(&self, founder: &Scratch) {
        let mut m = MeshFile::load(&founder.home).unwrap().unwrap();
        m.set.self_key = self.id.sign_pub_b64();
        m.adopt();
        m.save(&self.home).unwrap();
    }
}

fn now_ms() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

/// The admit record of `card` signed by `by`.
pub fn admit_card(m: &mut MeshFile, by: &PenIdentity, card: Card) -> Result<(), String> {
    let f = RecordFields {
        card: Some(card),
        ..RecordFields::default()
    };
    m.set
        .append(by, TYPE_ADMIT, now_ms(), &f)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// A card for `member`.
pub fn card(member: &PenIdentity, mesh: &str, inviter: &str, name: &str) -> Card {
    Card::make(
        member,
        ChannelTag::Release,
        mesh,
        inviter,
        &b64::encode(&nonce()),
        name,
    )
    .unwrap()
}

/// A fresh card nonce (each admit has its own).
fn nonce() -> [u8; 16] {
    let mut n = [0u8; 16];
    goat2_pen_proto::identity::fill_random(&mut n).unwrap();
    n
}

/// A card that claims `noise_pub` for a fresh signing key (the Go initiator makes its own keys and shows only its
/// Noise key; the view binds a member's Noise key through its card alone). Returns the card and its signing key.
pub fn forged_card(
    mesh: &str,
    inviter: &str,
    noise_pub: &[u8; 32],
    name: &str,
) -> (Card, PenIdentity) {
    let signer = PenIdentity::generate().unwrap();
    let body = strictjson::encode(&Value::Object(vec![
        ("v".into(), Value::int(1)),
        ("mesh".into(), Value::str(mesh)),
        ("inviter".into(), Value::str(inviter)),
        ("nonce".into(), Value::str(b64::encode(&nonce()))),
        ("nodeId".into(), Value::str(signer.node_id())),
        ("signPub".into(), Value::str(signer.sign_pub_b64())),
        ("noisePub".into(), Value::str(b64::encode(noise_pub))),
        ("name".into(), Value::str(name)),
    ]));
    let mut msg = record::card_prefix(ChannelTag::Release).into_bytes();
    msg.extend_from_slice(&Sha256::digest(&body));
    let sig = signer.sign_ed25519(&msg).unwrap().to_vec();
    let mut c = Card {
        body,
        sig,
        c: CardBody::default(),
    };
    c.verify(ChannelTag::Release).unwrap();
    (c, signer)
}

/// A running daemon with the sessions lane.
pub struct Node {
    pub s: Scratch,
    pub core: Arc<Core>,
    pub sessions: Arc<Sessions>,
    pub task: JoinHandle<Result<StopReason, String>>,
    pub log: Arc<Mutex<Vec<String>>>,
}

pub fn options(s: &Scratch, pq: PqMode) -> (Options, Arc<Mutex<Vec<String>>>) {
    let mut o = Options::new(s.home.clone());
    let log = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&log);
    o.log = Arc::new(move |l: &str| sink.lock().unwrap().push(l.to_owned()));
    o.pq_mode = pq;
    // a signout.pending request fails the node closed within 20 ms (P2-A's loop), so tests can reach that state
    o.signout_every = Duration::from_millis(20);
    (o, log)
}

/// Starts a daemon on `s` with `lane` and `extra` lanes and waits for its ready callback.
pub async fn start(
    s: Scratch,
    mut o: Options,
    log: Arc<Mutex<Vec<String>>>,
    lane: &SessionsLane,
    extra: &[&dyn Lane],
) -> Node {
    let (tx, rx) = tokio::sync::oneshot::channel();
    o.ready = Some(Box::new(move || {
        let _ = tx.send(());
    }));
    let mut d = Daemon::new(o).unwrap();
    d.install(lane).unwrap();
    for l in extra {
        d.install(*l).unwrap();
    }
    let core = Arc::clone(d.core());
    let task = tokio::spawn(async move {
        d.run(std::future::pending())
            .await
            .map_err(|e| e.to_string())
    });
    tokio::time::timeout(WAIT, rx).await.unwrap().unwrap();
    Node {
        s,
        core,
        sessions: lane.sessions(),
        task,
        log,
    }
}

impl Node {
    pub fn mesh_id(&self) -> String {
        self.core.view().mesh_id.clone()
    }

    /// Admits `card` into the running node's mesh.
    pub fn admit(&self, card: Card) {
        let id = &self.s.id;
        self.core.commit_mesh(|m| admit_card(m, id, card)).unwrap();
    }

    /// Revokes the member with signing key `sign_pub`.
    pub fn revoke(&self, sign_pub: &str) {
        let id = &self.s.id;
        let f = RecordFields {
            subjects: Some(vec![sign_pub.to_owned()]),
            ..RecordFields::default()
        };
        self.core
            .commit_mesh(|m| {
                m.set
                    .append(id, TYPE_REVOKE, now_ms(), &f)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            })
            .unwrap();
    }

    pub async fn stop(self) {
        self.core.stop(StopReason::Signal);
        let ended = tokio::time::timeout(WAIT, self.task)
            .await
            .expect("daemon stopped in time");
        assert_eq!(ended.expect("daemon task"), Ok(StopReason::Signal));
    }
}

/// Waits (bounded, polling) until `f` holds.
pub async fn until(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !f() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "not reached in time: {what}"
        );
        // discipline-allow: test-fixed-sleep bounded poll of a condition after ready, never a sleep then read
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

const CLOSE_MARK: u32 = 0xFFFF_FFFF;

/// A link to the Go initiator over its framed stdio (a data frame is a 4-byte big-endian length and the bytes; a close
/// is `0xFFFFFFFF` and a 2-byte code).
pub struct StdioConn {
    inbox: Inbox,
    stdin: Mutex<ChildStdin>,
    closed: AtomicBool,
}

impl StdioConn {
    fn write(&self, head: u32, body: &[u8]) {
        let mut w = self.stdin.lock().unwrap();
        let _ = w
            .write_all(&head.to_be_bytes())
            .and_then(|()| w.write_all(body))
            .and_then(|()| w.flush());
    }
}

impl Link for StdioConn {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        Box::pin(async move {
            if self.closed.load(Ordering::SeqCst) {
                return Err(LinkError::LocalClosed);
            }
            self.write(u32::try_from(p.len()).unwrap(), p);
            Ok(())
        })
    }

    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        Box::pin(self.inbox.recv())
    }

    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if !self.closed.swap(true, Ordering::SeqCst) {
                self.write(CLOSE_MARK, &code.to_be_bytes());
                self.inbox.fail(LinkError::LocalClosed);
            }
        })
    }
}

impl Conn for StdioConn {
    fn set_queue_limit(&self, n: usize) {
        self.inbox.set_limit(n);
    }
}

/// One Go initiator child and its link.
pub struct GoInitiator {
    _child: Reaped,
    pub noise_pub: [u8; 32],
    pub conn: BoxConn,
    stderr: std::sync::mpsc::Receiver<String>,
}

impl GoInitiator {
    /// Spawns the initiator for `case` (P1-A's JSON) and waits for its ready line.
    pub fn spawn(case: &serde_json::Value) -> Self {
        Self::spawn_text(&case.to_string())
    }

    /// Spawns the initiator for a case given as JSON text (a `rawPayload` keeps its member order).
    pub fn spawn_text(case: &str) -> Self {
        let home = std::env::temp_dir();
        let mut cmd = peer_command(&initiator_bin(), &home);
        cmd.arg("-case")
            .arg(case)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = Reaped(cmd.spawn().expect("spawn the Go initiator"));
        let stdin = child.0.stdin.take().unwrap();
        let mut stdout = child.0.stdout.take().unwrap();
        let stderr = child.0.stderr.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let ready = rx
            .recv_timeout(Duration::from_secs(60))
            .expect("initiator ready line");
        let noise_pub =
            decode_key_32(ready.strip_prefix("initiator-ready ").expect("ready line")).unwrap();
        let conn = Arc::new(StdioConn {
            inbox: Inbox::new(),
            stdin: Mutex::new(stdin),
            closed: AtomicBool::new(false),
        });
        let reader = Arc::clone(&conn);
        std::thread::spawn(move || {
            loop {
                let mut head = [0u8; 4];
                if stdout.read_exact(&mut head).is_err() {
                    reader.inbox.fail(LinkError::closed(1006));
                    return;
                }
                let n = u32::from_be_bytes(head);
                if n == CLOSE_MARK {
                    let mut code = [0u8; 2];
                    let code = stdout
                        .read_exact(&mut code)
                        .map_or(1006, |()| u16::from_be_bytes(code));
                    reader.inbox.fail(LinkError::closed(code));
                    return;
                }
                let mut body = vec![0u8; n as usize];
                if stdout.read_exact(&mut body).is_err() {
                    reader.inbox.fail(LinkError::closed(1006));
                    return;
                }
                reader.inbox.push(body);
            }
        });
        Self {
            _child: child,
            noise_pub,
            conn,
            stderr: rx,
        }
    }

    /// The initiator's result JSON.
    pub async fn result(self) -> serde_json::Value {
        let Self { _child, stderr, .. } = self;
        tokio::task::spawn_blocking(move || {
            loop {
                let line = stderr.recv_timeout(WAIT).expect("initiator result line");
                if let Some(json) = line.strip_prefix("initiator-result ") {
                    if let Some(path) = std::env::var_os("PEN_GO_RECORD") {
                        let mut file = std::fs::OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(path)
                            .unwrap();
                        writeln!(file, "{json}").unwrap();
                    }
                    return serde_json::from_str(json).unwrap();
                }
            }
        })
        .await
        .unwrap()
    }
}

/// A desk that admits (a join only with its invite, answering `psk`) and answers `ping i` with `pong i`; from ping
/// `hold_from` on it answers nothing and reports the ping on `held`.
pub struct EchoDesk {
    pub invite: Option<String>,
    pub psk: Option<[u8; 32]>,
    pub hold_from: usize,
    pub held: mpsc::UnboundedSender<usize>,
    pub served: Arc<AtomicUsize>,
    /// The last session it served.
    pub last: Arc<Mutex<Option<Arc<Secure>>>>,
}

impl EchoDesk {
    pub fn new(hold_from: usize) -> (Arc<Self>, mpsc::UnboundedReceiver<usize>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (
            Arc::new(Self {
                invite: None,
                psk: None,
                hold_from,
                held: tx,
                served: Arc::new(AtomicUsize::new(0)),
                last: Arc::new(Mutex::new(None)),
            }),
            rx,
        )
    }
}

impl Desk for EchoDesk {
    fn admit(&self, _core: &Arc<Core>, offer: &Offer<'_>) -> Decision {
        if self.invite.is_some() && offer.payload.invite != self.invite {
            return Decision::Refuse { code: 0 };
        }
        Decision::Admit {
            psk: self.psk.map(|p| Zeroizing::new(p.to_vec())),
            ticket: None,
        }
    }

    fn serve(&self, _core: Arc<Core>, served: Served) -> BoxFuture<'static, ()> {
        self.served.fetch_add(1, Ordering::SeqCst);
        *self.last.lock().unwrap() = Some(Arc::clone(&served.session));
        let (hold_from, held) = (self.hold_from, self.held.clone());
        Box::pin(async move {
            let s = served.session;
            while let Ok(p) = s.recv().await {
                let text = String::from_utf8_lossy(&p).into_owned();
                let Some(i) = text
                    .strip_prefix("ping ")
                    .and_then(|n| n.parse::<usize>().ok())
                else {
                    break;
                };
                if i >= hold_from {
                    let _ = held.send(i);
                    continue;
                }
                if s.send(format!("pong {i}").as_bytes()).await.is_err() {
                    break;
                }
            }
        })
    }
}

/// A desk that refuses with an explained reason.
pub struct ExplainDesk(pub &'static str);

impl Desk for ExplainDesk {
    fn admit(&self, _core: &Arc<Core>, _offer: &Offer<'_>) -> Decision {
        Decision::Explain {
            reason: self.0.into(),
        }
    }

    fn serve(&self, _core: Arc<Core>, _served: Served) -> BoxFuture<'static, ()> {
        Box::pin(async {})
    }
}

/// Uplinks for the tests (P2-C's driver stands in): every configured relay gets an uplink whose sessions go to the
/// sessions lane's accept queue.
pub struct TestLinks {
    id: Arc<PenIdentity>,
    queue: Arc<AcceptQueue>,
    cancels: Mutex<Vec<Cancel>>,
    pub authed: Arc<AtomicUsize>,
}

impl TestLinks {
    pub fn new(id: &PenIdentity, sessions: &Sessions) -> Arc<Self> {
        Arc::new(Self {
            id: Arc::new(PenIdentity::from_seeds(*id.sign_seed(), *id.noise_priv()).unwrap()),
            queue: sessions.accept_queue(),
            cancels: Mutex::new(Vec::new()),
            authed: Arc::new(AtomicUsize::new(0)),
        })
    }
}

impl LinkDriver for TestLinks {
    fn start(&self, _core: &Arc<Core>, plan: &RelayPlan) {
        for url in &plan.configured {
            let authed = Arc::clone(&self.authed);
            let opts = UplinkOptions {
                on_state: Some(Arc::new(move |up| {
                    if up {
                        authed.fetch_add(1, Ordering::SeqCst);
                    }
                })),
                ..UplinkOptions::default()
            };
            let up = Uplink::new_into(
                url,
                Arc::clone(&self.id),
                NetEnv::system(),
                opts,
                Arc::clone(&self.queue),
            );
            let cancel = Cancel::new();
            self.cancels.lock().unwrap().push(cancel.clone());
            tokio::spawn(async move { up.run(&cancel).await });
        }
    }

    fn stop(&self, _core: &Arc<Core>, _why: &str) {
        for c in self.cancels.lock().unwrap().drain(..) {
            c.cancel();
        }
    }
}

/// The lane that installs [`TestLinks`].
pub struct LinksLane(pub Arc<TestLinks>);

impl Lane for LinksLane {
    fn name(&self) -> &'static str {
        "test-links"
    }

    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        at.links(Arc::clone(&self.0) as _)
    }
}

/// A hex string.
pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
