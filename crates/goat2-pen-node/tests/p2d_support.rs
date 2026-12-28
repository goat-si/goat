//! Shared fixtures for the P2-D live tests: Rust relay peers and scratch nodes, an in-memory Noise
//! initiator, an echo desk and an uplink driver. Child relays report their listening address before
//! test deadlines start and are killed and reaped on drop.
#![allow(dead_code)]
#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use goat2_pen_net::clock::Cancel;
use goat2_pen_net::conn::{BoxConn, Link as _, pipe};
use goat2_pen_net::socket::NetEnv;
use goat2_pen_net::uplink::{AcceptQueue, Uplink, UplinkOptions};
use goat2_pen_node::runtime::ports::{LinkDriver, RelayPlan};
use goat2_pen_node::runtime::{Core, Daemon, Install, Lane, Options, StopReason};
use goat2_pen_node::sessions::{Decision, Desk, Offer, Secure, Served, Sessions, SessionsLane};
use goat2_pen_proto::identity::{PenIdentity, decode_key_32};
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::record::{self, Card, CardBody, RecordFields, TYPE_ADMIT, TYPE_REVOKE};
use goat2_pen_proto::noise::{InitiatorHandshake, NoiseError, PqMode, SessionPayload};
use goat2_pen_proto::strictjson::{self, Value};
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;
use goat2_pen_store::config::Config;
use goat2_pen_store::mesh_file::MeshFile;
use goat2_pen_testkit::RawInitiator;
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

/// Bound on any wait once the children and daemons reported ready.
pub const WAIT: Duration = Duration::from_secs(30);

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

    /// Stops the daemon; its home stays usable (a restart).
    pub async fn stop(self) -> Scratch {
        self.core.stop(StopReason::Signal);
        let ended = tokio::time::timeout(WAIT, self.task)
            .await
            .expect("daemon stopped in time");
        assert_eq!(ended.expect("daemon task"), Ok(StopReason::Signal));
        self.s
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

enum PhoneHandshake {
    Typed(Box<InitiatorHandshake>),
    Raw(RawInitiator),
}

/// A request without this run's random values, as it is stored beside Go's answer.
pub fn asked(case: &Json, raw: Option<&str>) -> Json {
    let mut asked = case.clone();
    let m = asked.as_object_mut().unwrap();
    m.remove("nodeId");
    m.remove("noisePub");
    let psk = m["psk"].as_str().unwrap();
    if !psk.is_empty() && psk != psk[..2].repeat(32) {
        m.insert("psk".into(), "<random>".into());
    }
    let assertion = &m["payload"]["assertion"];
    if assertion.as_object().is_some_and(|a| a.len() > 1) {
        m["payload"]["assertion"] = "<assertion>".into();
    }
    if let Some(line) = raw {
        m.insert("payload".into(), line.trim_end().into());
    }
    asked
}

/// Runs the same cases as the reference initiator from a live endpoint of an in-memory link.
pub struct TestInitiator {
    asked: Json,
    task: JoinHandle<Json>,
    pub noise_pub: [u8; 32],
    pub conn: BoxConn,
}

impl TestInitiator {
    pub fn spawn(case: &Json) -> Self {
        Self::start(case, PenIdentity::generate().unwrap(), None)
    }

    pub fn start(case: &Json, id: PenIdentity, raw: Option<&str>) -> Self {
        let asked = asked(case, raw);
        let (mine, conn) = pipe();
        let kind = u8::try_from(case["kind"].as_u64().unwrap()).unwrap();
        let node_id = case["nodeId"].as_str().unwrap();
        let remote = decode_key_32(case["noisePub"].as_str().unwrap()).unwrap();
        let psk = case["psk"].as_str().filter(|s| !s.is_empty()).map(|s| {
            assert_eq!(s.len(), 64);
            std::array::from_fn(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).unwrap())
        });
        let records = case["records"].as_u64().unwrap();
        let mode = match case["pq"].as_str().unwrap() {
            "prefer" => PqMode::Prefer,
            "require" => PqMode::Require,
            "off" => PqMode::Off,
            pq => panic!("invalid test PQ policy: {pq}"),
        };
        let (hs, m1) = if let Some(line) = raw {
            let (hs, message) = RawInitiator::start(
                ChannelTag::Release,
                kind,
                node_id,
                &remote,
                &id,
                psk,
                line.as_bytes(),
                rand::random(),
            );
            (PhoneHandshake::Raw(hs), message)
        } else {
            let payload: SessionPayload = serde_json::from_value(case["payload"].clone()).unwrap();
            let (hs, message) = InitiatorHandshake::start(
                ChannelTag::Release,
                kind,
                node_id,
                remote,
                &id,
                psk,
                &payload,
                mode,
                true,
            )
            .unwrap();
            (PhoneHandshake::Typed(Box::new(hs)), message)
        };
        let task = tokio::spawn(async move {
            let closed = |code| json!({"ok": false, "code": code});
            if let Err(e) = mine.send(&m1).await {
                return closed(e.code());
            }
            let m2 = match mine.recv().await {
                Ok(m) => m,
                Err(e) => return closed(e.code()),
            };
            let confirmed = match hs {
                PhoneHandshake::Typed(hs) => hs.read_message2(&m2).and_then(|pending| {
                    let hybrid = pending.is_hybrid();
                    let (confirm, session) = pending.confirm()?;
                    Ok((
                        confirm,
                        session.send,
                        session.recv,
                        session.handshake_hash,
                        hybrid,
                    ))
                }),
                PhoneHandshake::Raw(raw) => raw
                    .read_message2(&m2)
                    .map(|session| {
                        (
                            vec![session.confirm],
                            session.send,
                            session.recv,
                            session.handshake_hash,
                            false,
                        )
                    })
                    .ok_or(NoiseError::BadMessage2),
            };
            let (confirm, mut send, mut recv, hash, hybrid) = match confirmed {
                Ok(confirmed) => confirmed,
                Err(error) => {
                    mine.close(error.close_code()).await;
                    return match error {
                        NoiseError::ExplainedRefusal { reason } => {
                            json!({"ok": false, "code": 4401, "refused": reason})
                        }
                        NoiseError::PqRequired => {
                            json!({"ok": false, "code": 4400, "badMessage2": true, "pqRequired": true})
                        }
                        NoiseError::BadMessage2 | NoiseError::Crypto => {
                            json!({"ok": false, "code": 4400, "badMessage2": true})
                        }
                        other => panic!("unexpected message 2 result: {other}"),
                    };
                }
            };
            for frame in confirm {
                if let Err(e) = mine.send(&frame).await {
                    return closed(e.code());
                }
            }
            for i in 0..records {
                let ping = send.encrypt_record(format!("ping {i}").as_bytes()).unwrap();
                if let Err(e) = mine.send(&ping).await {
                    return closed(e.code());
                }
                let pong = match mine.recv().await {
                    Ok(ciphertext) => recv.decrypt_record(&ciphertext).unwrap(),
                    Err(e) => return closed(e.code()),
                };
                assert_eq!(pong, format!("pong {i}").as_bytes());
            }
            mine.close(1000).await;
            let mut result = json!({"ok": true, "handshakeHash": hex(&hash)});
            if hybrid {
                result["hybrid"] = json!(true);
            }
            if records != 0 {
                result["records"] = json!(records);
            }
            result
        });
        Self {
            asked,
            task,
            noise_pub: *id.noise_pub(),
            conn,
        }
    }

    pub async fn result(mut self) -> Json {
        tokio::time::timeout(WAIT, &mut self.task)
            .await
            .expect("initiator result")
            .unwrap()
    }

    /// The result, which must be the reference initiator's for the same request: the same protocol-facing fields.
    pub async fn result_as_go(self, recorded: &Json) -> Json {
        assert_eq!(self.asked, recorded["asked"], "Go was asked something else");
        let result = self.result().await;
        check_result(&result, &recorded["answer"]);
        result
    }
}

impl Drop for TestInitiator {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Project the live peer's result onto the reference initiator's protocol-facing result fields.
pub fn check_result(actual: &Json, expected: &Json) {
    for key in [
        "ok",
        "hybrid",
        "records",
        "code",
        "refused",
        "pqRequired",
        "badMessage2",
    ] {
        assert_eq!(
            actual.get(key),
            expected.get(key),
            "{key}: {actual} vs Go {expected}"
        );
    }
    if let Some(hash) = actual.get("handshakeHash") {
        assert_eq!(hash.as_str().unwrap().len(), 64);
        assert_eq!(expected["handshakeHash"], "<handshake hash>");
    } else {
        assert!(expected.get("handshakeHash").is_none());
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
