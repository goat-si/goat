//! T4 for lane P2-D over Rust relays: two Rust daemons with `SessionsLane` installed, node A reached through a
//! `relay serve --plain` (an uplink driver for the tests stands in for P2-C's), node B racing its outgoing session
//! over two relays (one where A is offline), and the Rust `goat2-pen pipe` CLI of a third member dialing A through
//! the relay. Covered: the race picks the relay that answers, the TCP stream reaches A's loopback port and back, A's
//! session meter and traffic window count it under the right member and relay (and `status` and `ls` show it on the
//! control socket), a revoke committed on A closes B's live session 4401 through the relay, and a Rust initiator's hybrid
//! session is served end to end.
#![cfg(unix)]

#[path = "p2d_support.rs"]
mod support;

use std::io::{Read as _, Write as _};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use futures_util::future::BoxFuture;
use goat2_pen_net::clock::Cancel;
use goat2_pen_net::conn::{BoxConn, Link, LinkError};
use goat2_pen_net::pathrace::runtime::{PathDialer, RaceError};
use goat2_pen_node::sessions::{Paths, Secure, SessionsLane, Target};
use goat2_pen_proto::noise::{PqMode, SessionPayload};
use goat2_pen_proto::stream::StreamRecord;
use goat2_pen_store::mesh_file::MeshFile;
use support::*;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, UnixStream};

struct Mesh {
    relay: PenRelay,
    other_relay: PenRelay,
    a: Node,
    b: Node,
    c: Scratch,
    links: Arc<TestLinks>,
}

/// A founds a mesh and admits B and C, all three hold the same mesh; A uplinks to `relay`.
async fn mesh() -> Mesh {
    let relay = PenRelay::spawn();
    let other_relay = PenRelay::spawn();
    let a = scratch("node-a", std::slice::from_ref(&relay.url));
    a.found("node-a");
    let b = scratch("node-b", &[]);
    let c = scratch("node-c", std::slice::from_ref(&relay.url));
    {
        let mut m = MeshFile::load(&a.home).unwrap().unwrap();
        let mesh_id = m.set.mesh_id.clone();
        admit_card(
            &mut m,
            &a.id,
            card(&b.id, &mesh_id, &a.id.node_id(), "node-b"),
        )
        .unwrap();
        admit_card(
            &mut m,
            &a.id,
            card(&c.id, &mesh_id, &a.id.node_id(), "node-c"),
        )
        .unwrap();
        m.save(&a.home).unwrap();
    }
    b.copy_mesh_from(&a);
    c.copy_mesh_from(&a);
    let lane_a = SessionsLane::new();
    let links = TestLinks::new(&a.id, &lane_a.sessions());
    let (o, log) = options(&a, PqMode::Prefer);
    let a = start(a, o, log, &lane_a, &[&LinksLane(Arc::clone(&links))]).await;
    let (o, log) = options(&b, PqMode::Prefer);
    let b = start(b, o, log, &SessionsLane::new(), &[]).await;
    let authed = Arc::clone(&links.authed);
    until("A's uplink authenticated", || {
        authed.load(Ordering::SeqCst) > 0
    })
    .await;
    Mesh {
        relay,
        other_relay,
        a,
        b,
        c,
        links,
    }
}

impl Mesh {
    fn target_a(&self) -> Target {
        let k = self.a.core.keys();
        Target {
            node_id: k.node_id.clone(),
            noise_pub: goat2_pen_proto::identity::decode_key_32(&k.noise_pub).unwrap(),
        }
    }

    async fn stop(self) {
        self.b.stop().await;
        self.a.stop().await;
        drop(self.links);
    }
}

/// A loopback server that echoes what it reads until EOF, then closes.
async fn echo_server() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move {
                let mut buf = Vec::new();
                if s.read_to_end(&mut buf).await.is_ok() {
                    let _ = s.write_all(&buf).await;
                }
                let _ = s.shutdown().await;
            });
        }
    });
    port
}

/// Sends `data` and FIN, and reads the peer's stream to its FIN.
async fn exchange(s: &Secure, data: &[u8]) -> Vec<u8> {
    s.send(&StreamRecord::Data(data.to_vec()).encode().unwrap())
        .await
        .unwrap();
    s.send(&StreamRecord::Fin.encode().unwrap()).await.unwrap();
    let mut got = Vec::new();
    loop {
        let rec = tokio::time::timeout(WAIT, s.recv()).await.unwrap().unwrap();
        match StreamRecord::decode(&rec).unwrap() {
            StreamRecord::Data(d) => got.extend_from_slice(&d),
            StreamRecord::Fin => return got,
            StreamRecord::Credit(_) => {}
        }
    }
}

/// One request on a verified control connection.
async fn control(node: &Node, op: &str) -> serde_json::Value {
    let s = UnixStream::connect(node.s.home.path("control.sock"))
        .await
        .unwrap();
    let (r, mut w) = s.into_split();
    let mut r = BufReader::new(r);
    w.write_all(b"{\"op\":\"status\",\"continue\":true}\n")
        .await
        .unwrap();
    let mut line = Vec::new();
    r.read_until(b'\n', &mut line).await.unwrap();
    w.write_all(format!("{{\"op\":\"{op}\"}}\n").as_bytes())
        .await
        .unwrap();
    line.clear();
    tokio::time::timeout(WAIT, r.read_until(b'\n', &mut line))
        .await
        .unwrap()
        .unwrap();
    serde_json::from_slice(&line).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_race_reaches_a_over_the_relay_that_answers_and_a_meters_the_stream() {
    let m = mesh().await;
    let port = echo_server().await;
    let paths = Paths {
        relays: vec![m.other_relay.url.clone(), m.relay.url.clone()],
        ..Paths::default()
    };
    let opened =
        m.b.sessions
            .open_member(
                &m.b.core,
                &m.target_a(),
                SessionPayload::tcp(port),
                &paths,
                &Cancel::new(),
            )
            .await
            .unwrap();
    assert_eq!(opened.label, m.relay.url);
    assert!(opened.session.hybrid());
    let hash = hex(opened.session.handshake_hash());
    assert_eq!(exchange(&opened.session, b"hello pen").await, b"hello pen");
    opened.session.close(1000).await;
    drop(opened);
    let a = m.a.sessions.clone();
    until("A flushed the session", || {
        a.meters()
            .meters()
            .iter()
            .any(|x| x.session_id == hash && x.closed)
    })
    .await;
    let b_node = m.b.core.keys().node_id.clone();
    let status = control(&m.a, "status").await;
    let meter = status["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["session_id"] == hash.as_str())
        .unwrap()
        .clone();
    assert_eq!(meter["peer_id"], b_node.as_str());
    assert_eq!(meter["closed"], true);
    // the stream bytes: 9 each way, counted under B and the relay A was reached over
    let ls = control(&m.a, "ls").await;
    let row = ls["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["nodeId"] == b_node.as_str())
        .unwrap()
        .clone();
    assert_eq!(row["traffic24h"]["in"], 9, "{row}");
    assert_eq!(row["traffic24h"]["out"], 9, "{row}");
    assert_eq!(row["traffic24h"]["relays"][0]["url"], m.relay.url.as_str());
    assert!(ls["trafficSince"].as_i64().unwrap() > 0);
    m.stop().await;
}

/// What a loopback service read from one connection: its bytes, then how the stream ended.
async fn reader_server() -> (
    u16,
    tokio::sync::mpsc::UnboundedReceiver<(Vec<u8>, std::io::ErrorKind)>,
) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let tx = tx.clone();
            tokio::spawn(async move {
                let mut got = Vec::new();
                let mut buf = [0u8; 1024];
                let end = loop {
                    match s.read(&mut buf).await {
                        // a clean end reads as UnexpectedEof here
                        Ok(0) => break std::io::ErrorKind::UnexpectedEof,
                        Ok(n) => got.extend_from_slice(&buf[..n]),
                        Err(e) => break e.kind(),
                    }
                };
                let _ = tx.send((got, end));
            });
        }
    });
    (port, rx)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stream_cut_before_its_fin_resets_the_service_and_a_finished_one_ends_cleanly() {
    let m = mesh().await;
    let (port, mut ends) = reader_server().await;
    let paths = Paths {
        relays: vec![m.relay.url.clone()],
        ..Paths::default()
    };
    let (target, cancel) = (m.target_a(), Cancel::new());
    let open = || {
        m.b.sessions.open_member(
            &m.b.core,
            &target,
            SessionPayload::tcp(port),
            &paths,
            &cancel,
        )
    };
    // DATA then FIN: the service reads the bytes and a clean end
    let s = open().await.unwrap().session;
    s.send(&StreamRecord::Data(b"abc".to_vec()).encode().unwrap())
        .await
        .unwrap();
    s.send(&StreamRecord::Fin.encode().unwrap()).await.unwrap();
    let (got, end) = tokio::time::timeout(WAIT, ends.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (got.as_slice(), end),
        (&b"abc"[..], std::io::ErrorKind::UnexpectedEof)
    );
    s.close(1000).await;
    // DATA then a close with no FIN: the service reads the bytes and a reset, never a clean end
    let s = open().await.unwrap().session;
    s.send(&StreamRecord::Data(b"xyz".to_vec()).encode().unwrap())
        .await
        .unwrap();
    s.close(4404).await;
    let (got, end) = tokio::time::timeout(WAIT, ends.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(end, std::io::ErrorKind::ConnectionReset, "read {got:?}");
    m.stop().await;
}

/// A dialer that counts its dials and never connects (each dial waits until the race drops it).
struct StuckDialer(
    Arc<std::sync::atomic::AtomicUsize>,
    Arc<tokio::sync::Notify>,
);

impl PathDialer for StuckDialer {
    fn dial_relay(
        &self,
        _url: String,
        _node: String,
    ) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        self.1.notify_one();
        Box::pin(std::future::pending())
    }

    fn dial_direct(
        &self,
        url: String,
        node: String,
    ) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        self.dial_relay(url, node)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_that_fails_closed_ends_its_race_and_never_dials_again() {
    let m = mesh().await;
    // a session B opened earlier keeps its own place at B's gate after its Opened is gone
    let port = echo_server().await;
    let earlier =
        m.b.sessions
            .open_member(
                &m.b.core,
                &m.target_a(),
                SessionPayload::tcp(port),
                &Paths {
                    relays: vec![m.relay.url.clone()],
                    ..Paths::default()
                },
                &Cancel::new(),
            )
            .await
            .unwrap()
            .session;
    assert_eq!(earlier.cut().code(), None);
    let dials = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let dialed = Arc::new(tokio::sync::Notify::new());
    m.b.sessions.set_dialer(Arc::new(StuckDialer(
        Arc::clone(&dials),
        Arc::clone(&dialed),
    )));
    let paths = Paths {
        relays: vec![m.relay.url.clone()],
        ..Paths::default()
    };
    let (sx, core, target) = (m.b.sessions.clone(), m.b.core.clone(), m.target_a());
    let race = {
        let paths = paths.clone();
        tokio::spawn(async move {
            sx.open_member(
                &core,
                &target,
                SessionPayload::tcp(22),
                &paths,
                &Cancel::new(),
            )
            .await
        })
    };
    tokio::time::timeout(WAIT, dialed.notified()).await.unwrap();
    // the race is dialing; failing closed ends it through its place at the gate
    std::fs::write(m.b.s.home.path("signout.pending"), b"1\n").unwrap();
    let err = tokio::time::timeout(WAIT, race)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert!(matches!(err, RaceError::Canceled), "{err}");
    assert!(m.b.core.fail_closed().is_some());
    // the transition closes each hold in turn after releasing its lock: the race's cancel may wake this test first
    until("B's transition cut its earlier session", || {
        earlier.cut().code().is_some()
    })
    .await;
    assert_eq!(earlier.cut().code(), Some(4404));
    // a failed-closed node never dials: refused at the gate, 4404
    let before = dials.load(Ordering::SeqCst);
    let err =
        m.b.sessions
            .open_member(
                &m.b.core,
                &m.target_a(),
                SessionPayload::tcp(22),
                &paths,
                &Cancel::new(),
            )
            .await
            .unwrap_err();
    assert!(
        matches!(&err, RaceError::Start(e) if e.code() == 4404),
        "{err}"
    );
    assert_eq!(dials.load(Ordering::SeqCst), before);
    m.stop().await;
}

/// A link that holds its `block_at`-th send until the test releases it, counting sends started and done.
struct GatedConn {
    inner: BoxConn,
    block_at: usize,
    started: Arc<std::sync::atomic::AtomicUsize>,
    done: Arc<std::sync::atomic::AtomicUsize>,
    blocked: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Semaphore>,
}

impl Link for GatedConn {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        Box::pin(async move {
            let n = self.started.fetch_add(1, Ordering::SeqCst) + 1;
            if n == self.block_at {
                self.blocked.notify_one();
                let _ = self.release.acquire().await;
            }
            let r = self.inner.send(p).await;
            self.done.fetch_add(1, Ordering::SeqCst);
            r
        })
    }

    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        self.inner.recv()
    }

    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        self.inner.close(code)
    }
}

impl goat2_pen_net::conn::Conn for GatedConn {
    fn set_queue_limit(&self, n: usize) {
        self.inner.set_queue_limit(n);
    }
}

/// A dialer that hands out one prepared link.
struct OneLink(std::sync::Mutex<Option<BoxConn>>);

impl PathDialer for OneLink {
    fn dial_relay(
        &self,
        _url: String,
        _node: String,
    ) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        let c = self.0.lock().unwrap().take();
        Box::pin(async move { c.ok_or_else(|| LinkError::Failed("dialed twice".into())) })
    }

    fn dial_direct(
        &self,
        url: String,
        node: String,
    ) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        self.dial_relay(url, node)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_race_cancelled_during_its_confirmation_sends_nothing_more() {
    let m = mesh().await;
    // B's link is an in-memory pipe to A's accept queue; its second send (the hybrid KEM record) is held
    let (b_end, a_end) = goat2_pen_net::conn::pipe();
    let started = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let done = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let blocked = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Semaphore::new(0));
    let gated: BoxConn = Arc::new(GatedConn {
        inner: b_end,
        block_at: 2,
        started: Arc::clone(&started),
        done: Arc::clone(&done),
        blocked: Arc::clone(&blocked),
        release: Arc::clone(&release),
    });
    m.b.sessions
        .set_dialer(Arc::new(OneLink(std::sync::Mutex::new(Some(gated)))));
    assert!(m.a.sessions.accept_queue().put(a_end).await);
    let paths = Paths {
        relays: vec![m.relay.url.clone()],
        ..Paths::default()
    };
    let (sx, core, target) = (m.b.sessions.clone(), m.b.core.clone(), m.target_a());
    let mut race = tokio::spawn(async move {
        sx.open_member(
            &core,
            &target,
            SessionPayload::tcp(22),
            &paths,
            &Cancel::new(),
        )
        .await
    });
    tokio::time::timeout(WAIT, blocked.notified())
        .await
        .unwrap();
    // message 1 went out and message 2 verified; the KEM record is held. Failing closed cancels the race at the gate.
    std::fs::write(m.b.s.home.path("signout.pending"), b"1\n").unwrap();
    // The cancel ends the held send at once; the race's own dial bound (10 s) would end it only later, so finishing
    // within half of that is the cancel's doing.
    let err = tokio::time::timeout(Duration::from_secs(5), &mut race)
        .await
        .expect("the cancel ended the confirmation")
        .unwrap()
        .unwrap_err();
    assert!(m.b.core.fail_closed().is_some(), "{err}");
    // the held send was dropped, not finished: letting it go now sends nothing, and no third send starts
    release.add_permits(1);
    tokio::task::yield_now().await;
    assert_eq!(
        (started.load(Ordering::SeqCst), done.load(Ordering::SeqCst)),
        (2, 1)
    );
    assert!(m.a.sessions.meters().meters().is_empty());
    m.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revoke_on_a_closes_bs_live_relay_session_4401() {
    let m = mesh().await;
    // a service that accepts and holds the connection open
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let (held_tx, mut held_rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            let _ = held_tx.send(s);
        }
    });
    let paths = Paths {
        relays: vec![m.relay.url.clone()],
        ..Paths::default()
    };
    let opened =
        m.b.sessions
            .open_member(
                &m.b.core,
                &m.target_a(),
                SessionPayload::tcp(port),
                &paths,
                &Cancel::new(),
            )
            .await
            .unwrap();
    let _service_side = tokio::time::timeout(WAIT, held_rx.recv())
        .await
        .unwrap()
        .unwrap();
    // the gate place lives with the session itself: a clone outlives the Opened that carried it
    let session = Arc::clone(&opened.session);
    drop(opened);
    m.a.revoke(&m.b.s.id.sign_pub_b64());
    let err = loop {
        match tokio::time::timeout(WAIT, session.recv()).await.unwrap() {
            Ok(_) => {}
            Err(e) => break e,
        }
    };
    assert_eq!(err.code(), 4401, "{err}");
    // B is no longer admitted
    let again =
        m.b.sessions
            .open_member(
                &m.b.core,
                &m.target_a(),
                SessionPayload::tcp(port),
                &paths,
                &Cancel::new(),
            )
            .await
            .unwrap_err();
    assert!(
        matches!(&again, RaceError::Start(e) if e.code() == 4401),
        "{again}"
    );
    m.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rust_pipe_reaches_a_through_the_relay() {
    let m = mesh().await;
    let port = echo_server().await;
    let c_node = m.c.id.node_id();
    let mut cmd = peer_command(goat2_pen_testkit::pen_binary(), m.c.dir.path());
    cmd.args([
        "pipe",
        "--home",
        m.c.home.dir().to_str().unwrap(),
        "node-a",
        &port.to_string(),
    ])
    .env("GOAT2_PEN_PQ", "prefer")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = Reaped(cmd.spawn().expect("spawn goat2-pen pipe"));
    let mut stdin = child.0.stdin.take().unwrap();
    let mut stdout = child.0.stdout.take().unwrap();
    let mut stderr = child.0.stderr.take().unwrap();
    // Only the pipes go to the blocking thread; the kill guard stays here, so a timeout below kills the child and the
    // reads end.
    let out = tokio::task::spawn_blocking(move || {
        stdin.write_all(b"hello from go\n").unwrap();
        drop(stdin);
        let mut out = Vec::new();
        let _ = stdout.read_to_end(&mut out);
        let mut err = String::new();
        let _ = stderr.read_to_string(&mut err);
        (out, err)
    });
    let (out, err) = tokio::time::timeout(WAIT, out).await.unwrap().unwrap();
    let mut status = None;
    until("the pipe exited", || {
        status = child.0.try_wait().unwrap();
        status.is_some()
    })
    .await;
    let status = status.unwrap();
    assert!(status.success(), "pipe failed: {err}");
    assert_eq!(out, b"hello from go\n", "{err}");
    let a = m.a.sessions.clone();
    let peer = c_node.clone();
    until("A flushed the pipe session", || {
        a.meters()
            .meters()
            .iter()
            .any(|x| x.peer_id == peer && x.closed)
    })
    .await;
    let meter =
        m.a.sessions
            .meters()
            .meters()
            .into_iter()
            .find(|x| x.peer_id == c_node)
            .unwrap();
    // the hybrid exchange: the 1088-byte KEM ciphertext was the first record A received
    assert!(meter.rx_bytes >= 1088 + 14, "{meter:?}");
    let totals = m.a.sessions.traffic().totals(&m.a.core);
    let t = totals.members.get(&c_node).unwrap();
    assert_eq!((t.bytes_in, t.bytes_out), (14, 14));
    m.stop().await;
}
