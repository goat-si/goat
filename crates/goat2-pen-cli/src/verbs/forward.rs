//! `forward`: listen on `127.0.0.1:<localPort>` and open one session per connection to `<node>:<port>`, or, in the
//! exact form (`--node` and `--noise`, each at most once), to `<port>` on exactly that node. Exit codes: 0 on a stop
//! signal or the end of stdin with `--stop-on-stdin-eof`, 1 invalid values, 2 missing or repeated flags, 255 when the
//! member or this node is revoked (every open session is closed 4401 first). A stopping forward waits up to 3 s for
//! its connections.
//!
//! Sessions open through lane P2-D's opener (`pipe::session_opener`); until it lands the verb checks its arguments,
//! the home and the member and then says that opening a session is not supported yet, before it listens. The
//! per-connection traffic report and race trace are not ported here (see `pipe`). A splice that ends on the local
//! socket (`LinkError::Failed`, Go's `clientGone`) is not reported.
//!
//! Owner: lane P2-E (services). Ports: `pen/internal/cli/forward.go`, `netclose.go`.
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").

use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_pen_net::conn::{Link, LinkError};
use goat2_pen_net::splice::splice;
use goat2_pen_node::services::opener::{
    OpenRequest, SessionOpener, Target, direct_urls, on_path, open_error,
};
use goat2_pen_proto::identity::{decode_key_32, valid_node_id};
use goat2_pen_proto::mesh::view::Member;
use goat2_pen_proto::wire::close_code;
use goat2_pen_store::Home;
use tokio::io::{AsyncRead, AsyncReadExt as _};
use tokio::net::TcpListener;
use tokio::sync::watch;

use super::Invocation;
use super::common::{Flags, open_state};
use super::pipe::{
    NO_OPENER, Peer, load_peer, parse_port, resolve, resolve_exact, revoked_who, session_opener,
    stop_signals, watch_revoked,
};
use super::service::{Out, say};
use crate::channel::Channel;
use crate::pq_flag::quote;

/// How long a stopping forward waits for its connections (`forwardDrain`).
const FORWARD_DRAIN: Duration = Duration::from_secs(3);

fn flags() -> Flags {
    Flags::new("forward")
        .string(
            "node",
            "",
            "exact node id, with --noise: no name or prefix lookup",
        )
        .string(
            "noise",
            "",
            "the Noise key the --node member must have in this machine's view",
        )
        .bool(
            "stop-on-stdin-eof",
            false,
            "stop once stdin ends (a program that starts the forward holds it open)",
        )
}

/// `onceString`: a second `--node` or `--noise` is refused, never overwritten. Its value, when one repeats.
fn repeated(args: &[String]) -> Option<(String, String)> {
    let mut seen: Vec<&str> = Vec::new();
    let mut i = 0;
    while let Some(a) = args.get(i) {
        i += 1;
        if a == "--" {
            break;
        }
        let Some(body) = a.strip_prefix("--").or_else(|| a.strip_prefix('-')) else {
            continue;
        };
        let (name, value) = match body.split_once('=') {
            Some((n, v)) => (n, Some(v.to_owned())),
            None => (body, None),
        };
        if !matches!(name, "node" | "noise") {
            continue;
        }
        let value = value.unwrap_or_else(|| {
            i += 1;
            args.get(i - 1).cloned().unwrap_or_default()
        });
        if seen.contains(&name) {
            return Some((name.to_owned(), value));
        }
        seen.push(if name == "node" { "node" } else { "noise" });
    }
    None
}

fn fail(err: &Out, e: impl std::fmt::Display) -> i32 {
    say(err, &format!("pen: {e}\n"));
    1
}

/// `forwardCmd` with its home, opener, listener, stdin, outputs and stop given.
#[allow(clippy::too_many_arguments)] // reason: Go's forwardCmd arguments plus the injected home and opener
pub(super) async fn forward(
    args: &[String],
    ch: Channel,
    home_of: impl FnOnce() -> Result<Home, String>,
    opener_of: impl FnOnce(&Peer) -> Option<Arc<dyn SessionOpener>>,
    listen: impl FnOnce(u16) -> io::Result<TcpListener>,
    stdin: impl AsyncRead + Unpin + Send + 'static,
    out: &Out,
    err: &Out,
    stop: impl Future<Output = ()>,
) -> i32 {
    if let Some((name, value)) = repeated(args) {
        say(
            err,
            &format!(
                "invalid value {} for flag -{name}: given more than once\n",
                quote(&value)
            ),
        );
        let _ = flags().parse(&["-h".to_owned()]);
        return 2;
    }
    let mut f = flags();
    let Ok(pos) = f.parse(args) else {
        return 2;
    };
    // the parent holds stdin open while it wants the forward: its end stops the forward (exit 0)
    let (eof_tx, mut eof) = watch::channel(false);
    if f.get_bool("stop-on-stdin-eof") {
        tokio::spawn(async move {
            let mut stdin = stdin;
            let mut buf = [0u8; 4096];
            while matches!(stdin.read(&mut buf).await, Ok(n) if n > 0) {}
            eof_tx.send_replace(true);
        });
    }
    let (node, noise) = (f.get_str("node"), f.get_str("noise"));
    let exact = f.passed("node") || f.passed("noise");
    if exact && (node.is_empty() || noise.is_empty() || pos.len() != 2) {
        say(
            err,
            "usage: goat2-pen forward --node <nodeId> --noise <noisePub> <localPort> <port>\n",
        );
        return 2;
    }
    if !exact && pos.len() != 2 {
        say(err, "usage: goat2-pen forward <localPort> <node>:<port>\n");
        return 2;
    }
    let local = match parse_port(&pos[0]) {
        Ok(p) => p,
        Err(e) => return fail(err, e),
    };
    let (mut name, mut target) = (String::new(), pos[1].clone());
    if exact {
        if !valid_node_id(&node) {
            return fail(
                err,
                format!(
                    "bad --node {}: a node id is 26 lowercase base32 characters",
                    quote(&node)
                ),
            );
        }
        if decode_key_32(&noise).is_err() {
            return fail(
                err,
                format!(
                    "bad --noise {}: a Noise key is 32 bytes in unpadded base64url",
                    quote(&noise)
                ),
            );
        }
        if target.contains(':') {
            return fail(
                err,
                format!(
                    "the exact form takes <port> alone (the node is --node), not {}",
                    quote(&target)
                ),
            );
        }
    } else {
        let Some(i) = target.rfind(':') else {
            return fail(err, "target must be <node>:<port>");
        };
        (name, target) = (target[..i].to_owned(), target[i + 1..].to_owned());
    }
    let port = match parse_port(&target) {
        Ok(p) => p,
        Err(e) => return fail(err, e),
    };
    let (home, peer) = match home_of().and_then(|h| load_peer(&h, ch).map(|p| (h, p))) {
        Ok(hp) => hp,
        Err(e) => return fail(err, e),
    };
    let members = peer.view.sorted_members();
    let found = if exact {
        resolve_exact(&members, &node, &noise)
    } else {
        resolve(&members, &name, ch)
    };
    let m = match found {
        Ok(m) => m,
        Err(e) => return fail(err, e),
    };
    let Some(opener) = opener_of(&peer) else {
        return fail(err, NO_OPENER);
    };
    let ln = match listen(local) {
        Ok(l) => l,
        Err(e) => return fail(err, e),
    };
    let stop = async {
        tokio::select! {
            () = stop => {}
            _ = eof.wait_for(|e| *e) => {}
        }
    };
    run_forward(
        Fwd {
            home,
            peer,
            m,
            port,
            opener,
        },
        ln,
        out,
        err,
        stop,
    )
    .await
}

struct Fwd {
    home: Home,
    peer: Peer,
    m: Member,
    port: u16,
    opener: Arc<dyn SessionOpener>,
}

/// The connections' shared state: the open sessions, whether a revoke or a stop is closing them.
#[derive(Default)]
struct Conns {
    open: Mutex<HashMap<u64, Arc<dyn Link>>>,
    next: AtomicU64,
    revoked: AtomicBool,
}

/// `runForward`: serves `ln` until `stop`, or the member or this node is revoked.
async fn run_forward(
    fwd: Fwd,
    ln: TcpListener,
    out: &Out,
    err: &Out,
    stop: impl Future<Output = ()>,
) -> i32 {
    let me = fwd.peer.id.node_id();
    let mut watch = match watch_revoked(&fwd.home, &me, &fwd.m) {
        Ok(w) => w,
        Err(e) => return fail(err, e),
    };
    let addr = ln.local_addr().map(|a| a.to_string()).unwrap_or_default();
    say(
        out,
        &format!(
            "forwarding {addr} -> {}:{} (Ctrl-C stops)\n",
            fwd.m.name, fwd.port
        ),
    );
    let fwd = Arc::new(fwd);
    let conns = Arc::new(Conns::default());
    let (stopping_tx, stopping) = watch::channel(false);
    let mut tasks = tokio::task::JoinSet::new();
    tokio::pin!(stop);
    let code = loop {
        tokio::select! {
            a = ln.accept() => match a {
                Ok((tcp, _)) => {
                    // connections that ended are reaped as new ones come, so a long forward holds only live ones
                    while tasks.try_join_next().is_some() {}
                    tasks.spawn(serve_conn(Arc::clone(&fwd), Arc::clone(&conns), tcp, stopping.clone(), Arc::clone(err)));
                }
                Err(e) => break fail(err, e),
            },
            Some(who) = watch.rx.recv() => {
                conns.revoked.store(true, Ordering::SeqCst);
                let open: Vec<Arc<dyn Link>> = conns.open.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
                for l in open {
                    l.close(close_code::NOT_ADMITTED).await;
                }
                say(err, &format!("goat2-pen forward: {}; session closed\n", revoked_who(&fwd.m, who == me)));
                break 255;
            }
            () = &mut stop => break 0,
        }
    };
    drop(ln);
    stopping_tx.send_replace(true);
    let _ = tokio::time::timeout(FORWARD_DRAIN, async {
        while tasks.join_next().await.is_some() {}
    })
    .await;
    code
}

async fn serve_conn(
    fwd: Arc<Fwd>,
    conns: Arc<Conns>,
    mut tcp: tokio::net::TcpStream,
    mut stopping: watch::Receiver<bool>,
    err: Out,
) {
    let m = &fwd.m;
    let request = OpenRequest {
        node_id: m.node_id.clone(),
        noise_pub: m.noise_pub.clone(),
        target: Target::Tcp(fwd.port),
        direct: direct_urls(m, false),
        relays: fwd.peer.relays.clone(),
        fallback: Vec::new(),
    };
    let opened = tokio::select! {
        r = fwd.opener.open(request) => r,
        _ = stopping.wait_for(|s| *s) => return,
    };
    let opened = match opened {
        Ok(o) => o,
        Err(e) => {
            if !*stopping.borrow() {
                say(
                    &err,
                    &format!(
                        "goat2-pen forward: {}\n",
                        open_error(e.code, &e.error, m, fwd.port, false)
                    ),
                );
            }
            return;
        }
    };
    let link = opened.link;
    let key = conns.next.fetch_add(1, Ordering::SeqCst);
    {
        let mut open = conns.open.lock().unwrap_or_else(|e| e.into_inner());
        if conns.revoked.load(Ordering::SeqCst) {
            drop(open);
            link.close(close_code::NOT_ADMITTED).await;
            return;
        }
        open.insert(key, Arc::clone(&link));
    }
    let ended = {
        let (r, w) = tcp.split();
        tokio::select! {
            res = splice(&*link, r, w, true) => Some(res),
            _ = stopping.wait_for(|s| *s) => None,
        }
    };
    conns
        .open
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&key);
    match ended {
        None => link.close(close_code::NORMAL).await,
        Some(Err(e)) => {
            if !e.delivered {
                // the member's stream stopped short of its FIN: the client reads a reset, not a clean end
                let _ = socket2::SockRef::from(&tcp).set_linger(Some(Duration::ZERO));
            }
            let local = matches!(e.err, LinkError::Failed(_));
            if !conns.revoked.load(Ordering::SeqCst) && !local && !*stopping.borrow() {
                let code = e.err.code();
                let shown = open_error(code, &e.to_string(), m, fwd.port, true);
                say(
                    &err,
                    &format!(
                        "goat2-pen forward: {}\n",
                        on_path(&opened.used, code, shown)
                    ),
                );
            }
        }
        Some(Ok(())) => {}
    }
}

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        eprintln!("pen: cannot start the runtime");
        return 1;
    };
    let out: Out = Arc::new(Mutex::new(io::stdout()));
    let err: Out = Arc::new(Mutex::new(io::stderr()));
    let ch = inv.channel;
    let code = rt.block_on(async {
        let listen = |local: u16| {
            let l = std::net::TcpListener::bind(("127.0.0.1", local))?;
            l.set_nonblocking(true)?;
            TcpListener::from_std(l)
        };
        forward(
            inv.args,
            ch,
            || open_state(ch),
            session_opener,
            listen,
            tokio::io::stdin(),
            &out,
            &err,
            stop_signals(),
        )
        .await
    });
    // a read of stdin may still wait on its blocking thread
    rt.shutdown_background();
    code
}

#[cfg(all(test, unix))]
mod tests {
    use goat2_pen_node::services::Target;
    use tokio::io::AsyncWriteExt as _;

    use super::fixture::*;
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    struct Run {
        task: tokio::task::JoinHandle<i32>,
        addr: std::net::SocketAddr,
        out: Arc<Mutex<Vec<u8>>>,
        err: Arc<Mutex<Vec<u8>>>,
        stop: Option<tokio::sync::oneshot::Sender<()>>,
        stdin: tokio::io::DuplexStream,
    }

    async fn run_fwd(s: &Scratch, a: &[&str], opener: Option<Arc<FakeOpener>>) -> Run {
        let std_ln = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        std_ln.set_nonblocking(true).unwrap();
        let addr = std_ln.local_addr().unwrap();
        let ((out, ob), (err, eb)) = (capture(), capture());
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let (stdin, theirs) = tokio::io::duplex(64);
        let (home, a) = (s.home.clone(), args(a));
        let task = tokio::spawn(async move {
            let opener_of = move |_: &Peer| opener.map(|o| o as Arc<dyn SessionOpener>);
            let stop = async {
                let _ = stop_rx.await;
            };
            forward(
                &a,
                Channel::Release,
                move || Ok(home),
                opener_of,
                move |_| TcpListener::from_std(std_ln),
                theirs,
                &out,
                &err,
                stop,
            )
            .await
        });
        Run {
            task,
            addr,
            out: ob,
            err: eb,
            stop: Some(stop_tx),
            stdin,
        }
    }

    async fn code(t: tokio::task::JoinHandle<i32>) -> i32 {
        tokio::time::timeout(WAIT, t).await.unwrap().unwrap()
    }

    #[tokio::test]
    async fn each_connection_gets_its_own_session() {
        let (s, _) = scratch();
        let opener = Arc::new(FakeOpener::default());
        let mut r = run_fwd(&s, &["1", "node-b:22"], Some(Arc::clone(&opener))).await;
        until(|| text(&r.out).starts_with("forwarding")).await;
        assert_eq!(
            text(&r.out),
            format!("forwarding {} -> node-b:22 (Ctrl-C stops)\n", r.addr)
        );
        for _ in 0..2 {
            let mut c = tokio::net::TcpStream::connect(r.addr).await.unwrap();
            c.write_all(b"abc").await.unwrap();
            c.shutdown().await.unwrap();
            let mut got = Vec::new();
            tokio::time::timeout(WAIT, c.read_to_end(&mut got))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(got, b"abc");
        }
        assert_eq!(opener.requests.lock().unwrap().len(), 2);
        assert_eq!(opener.requests.lock().unwrap()[0].target, Target::Tcp(22));
        let _ = r.stop.take().unwrap().send(());
        assert_eq!(code(r.task).await, 0);
        assert_eq!(text(&r.err), "");
    }

    #[tokio::test]
    async fn the_end_of_stdin_stops_it_when_asked() {
        let (s, peer) = scratch();
        let (node, noise) = (peer.node_id(), peer.noise_pub_b64());
        let r = run_fwd(
            &s,
            &[
                "--stop-on-stdin-eof",
                "--node",
                &node,
                "--noise",
                &noise,
                "1",
                "22",
            ],
            Some(Arc::new(FakeOpener::default())),
        )
        .await;
        until(|| text(&r.out).starts_with("forwarding")).await;
        drop(r.stdin);
        assert_eq!(code(r.task).await, 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_revoke_closes_every_session_and_exits_255() {
        let (s, peer) = scratch();
        let core = start(&s, &[]).await;
        let opener = Arc::new(FakeOpener {
            hold: true,
            ..FakeOpener::default()
        });
        let r = run_fwd(&s, &["1", "node-b:22"], Some(Arc::clone(&opener))).await;
        until(|| text(&r.out).starts_with("forwarding")).await;
        let _c = tokio::net::TcpStream::connect(r.addr).await.unwrap();
        until(|| !opener.held.lock().unwrap().is_empty()).await;
        s.revoke(&core, &peer);
        assert_eq!(code(r.task).await, 255);
        assert_eq!(
            text(&r.err),
            format!(
                "goat2-pen forward: node-b ({}) was revoked from the mesh; session closed\n",
                &peer.node_id()[..8]
            )
        );
        let member = opener.held.lock().unwrap().pop().unwrap();
        assert_eq!(
            tokio::time::timeout(WAIT, member.recv())
                .await
                .unwrap()
                .unwrap_err()
                .code(),
            close_code::NOT_ADMITTED
        );
    }

    #[tokio::test]
    async fn bad_arguments_use_go_exit_codes() {
        let (s, peer) = scratch();
        let (node, noise) = (peer.node_id(), peer.noise_pub_b64());
        let cases: Vec<(Vec<&str>, i32, String)> = vec![
            (
                vec![
                    "--node", &node, "--node", &node, "--noise", &noise, "1", "22",
                ],
                2,
                format!("invalid value \"{node}\" for flag -node: given more than once\n"),
            ),
            (
                vec!["--node", &node, "1", "22"],
                2,
                "usage: goat2-pen forward --node <nodeId> --noise <noisePub> <localPort> <port>\n"
                    .into(),
            ),
            (
                vec!["1"],
                2,
                "usage: goat2-pen forward <localPort> <node>:<port>\n".into(),
            ),
            (vec!["0", "node-b:22"], 1, "pen: bad port \"0\"\n".into()),
            (
                vec!["1", "node-b"],
                1,
                "pen: target must be <node>:<port>\n".into(),
            ),
            (
                vec!["--node", "x", "--noise", &noise, "1", "22"],
                1,
                "pen: bad --node \"x\": a node id is 26 lowercase base32 characters\n".into(),
            ),
            (
                vec!["--node", &node, "--noise", &noise, "1", "node-b:22"],
                1,
                "pen: the exact form takes <port> alone (the node is --node), not \"node-b:22\"\n"
                    .into(),
            ),
            (
                vec!["1", "nobody:22"],
                1,
                "pen: no node named \"nobody\"\n".into(),
            ),
        ];
        for (a, want_code, want) in cases {
            let r = run_fwd(&s, &a, Some(Arc::new(FakeOpener::default()))).await;
            assert_eq!(code(r.task).await, want_code, "{a:?}");
            assert_eq!(text(&r.err), want, "{a:?}");
        }
        let r = run_fwd(&s, &["1", "node-b:22"], None).await;
        assert_eq!(code(r.task).await, 1);
        assert_eq!(text(&r.err), format!("pen: {NO_OPENER}\n"));
        assert_eq!(text(&r.out), "", "nothing listens without an opener");
    }
}

/// Scratch homes and an in-process daemon for the P2-E verb tests (never a live data home; the daemon's ready
/// callback is awaited before any deadline).
#[cfg(all(test, unix))]
pub(super) mod fixture {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use goat2_pen_node::runtime::{Core, Daemon, Lane, Options};
    use goat2_pen_proto::identity::PenIdentity;
    use goat2_pen_proto::mesh::record::{self, Card, RecordFields, TYPE_ADMIT, TYPE_REVOKE};
    use goat2_pen_proto::wire::ChannelTag;
    use goat2_pen_store::Home;
    use goat2_pen_store::config::Config;
    use goat2_pen_store::mesh_file::MeshFile;

    use super::Out;

    pub const WAIT: Duration = Duration::from_secs(10);
    pub const KEY: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc";

    pub struct Scratch {
        pub _dir: tempfile::TempDir,
        pub home: Home,
        pub id: PenIdentity,
    }

    /// A home founded by node-a with member node-b (seed 21).
    pub fn scratch() -> (Scratch, PenIdentity) {
        let dir = tempfile::Builder::new()
            .prefix("p2e-cli-")
            .tempdir_in("/tmp")
            .unwrap();
        let home = Home::open_dir_with(
            ChannelTag::Release,
            &dir.path().join("pen"),
            Some(dir.path()),
        )
        .unwrap();
        let (id, _) = home.ensure_identity().unwrap();
        home.save_config(&Config {
            name: "node-a".into(),
            ..Config::default()
        })
        .unwrap();
        MeshFile::found(
            &home,
            record::EPOCH_SHARED,
            &id,
            "node-a",
            1_700_000_000_000,
        )
        .unwrap();
        let peer = PenIdentity::from_seeds([21; 32], [22; 32]).unwrap();
        let mut m = MeshFile::load(&home).unwrap().unwrap();
        m.set.self_key = id.sign_pub_b64();
        let mesh = m.set.mesh_id.clone();
        let card = Card::make(
            &peer,
            ChannelTag::Release,
            &mesh,
            &id.node_id(),
            "CQkJCQkJCQkJCQkJCQkJCQ",
            "node-b",
        )
        .unwrap();
        m.set
            .append(
                &id,
                TYPE_ADMIT,
                1_700_000_000_100,
                &RecordFields {
                    card: Some(card),
                    ..RecordFields::default()
                },
            )
            .unwrap();
        m.save(&home).unwrap();
        (
            Scratch {
                _dir: dir,
                home,
                id,
            },
            peer,
        )
    }

    impl Scratch {
        /// Revokes `peer` through the running daemon's mesh writer.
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

    /// Starts a daemon on the home with `lanes`; its core once it serves.
    pub async fn start(s: &Scratch, lanes: &[&dyn Lane]) -> Arc<Core> {
        start_with(s, lanes, |_| {}).await
    }

    /// [`start`] with its options changed by `f`.
    pub async fn start_with(
        s: &Scratch,
        lanes: &[&dyn Lane],
        f: impl FnOnce(&mut Options),
    ) -> Arc<Core> {
        let mut o = Options::new(s.home.clone());
        f(&mut o);
        o.log = Arc::new(|_| {});
        let (tx, rx) = tokio::sync::oneshot::channel();
        o.ready = Some(Box::new(move || {
            let _ = tx.send(());
        }));
        let mut d = Daemon::new(o).unwrap();
        for l in lanes {
            d.install(*l).unwrap();
        }
        let core = Arc::clone(d.core());
        tokio::spawn(async move { d.run(std::future::pending()).await });
        tokio::time::timeout(WAIT, rx).await.unwrap().unwrap();
        core
    }

    /// An output the test reads back.
    pub fn capture() -> (Out, Arc<Mutex<Vec<u8>>>) {
        let buf = Arc::new(Mutex::new(Vec::new()));
        (Arc::clone(&buf) as Out, buf)
    }

    pub fn text(b: &Arc<Mutex<Vec<u8>>>) -> String {
        String::from_utf8_lossy(&b.lock().unwrap()).into_owned()
    }

    /// Waits (bounded, polling after ready) until `f` holds.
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

    /// A stand-in for lane P2-D's opener: records each request, then fails, echoes, or holds the session open.
    #[derive(Default)]
    pub struct FakeOpener {
        pub requests: Mutex<Vec<goat2_pen_node::services::OpenRequest>>,
        pub fail: Option<goat2_pen_node::services::OpenFailure>,
        pub hold: bool,
        pub held: Mutex<Vec<goat2_pen_net::conn::BoxConn>>,
    }

    async fn echo(y: tokio::io::DuplexStream) {
        use tokio::io::AsyncWriteExt as _;
        let (mut r, mut w) = tokio::io::split(y);
        let _ = tokio::io::copy(&mut r, &mut w).await;
        let _ = w.shutdown().await;
    }

    impl goat2_pen_node::services::SessionOpener for FakeOpener {
        fn open(
            &self,
            req: goat2_pen_node::services::OpenRequest,
        ) -> goat2_pen_node::services::OpenFuture {
            self.requests.lock().unwrap().push(req);
            if let Some(f) = self.fail.clone() {
                return Box::pin(async move { Err(f) });
            }
            let (ours, member) = goat2_pen_net::conn::pipe();
            if self.hold {
                self.held.lock().unwrap().push(member);
            } else {
                tokio::spawn(async move {
                    let (x, y) = tokio::io::duplex(1 << 16);
                    tokio::spawn(echo(y));
                    let (r, w) = tokio::io::split(x);
                    let _ = goat2_pen_net::splice::splice(&*member, r, w, true).await;
                });
            }
            Box::pin(async move {
                Ok(goat2_pen_node::services::Opened {
                    link: ours,
                    used: "wss://relay.example".into(),
                    winner: "wss://relay.example".into(),
                })
            })
        }
    }
}
