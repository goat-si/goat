//! `service register <name> --port <port>`: the child a program keeps for as long as it serves `name`. The key comes as
//! one line on stdin (never an argument, a variable or a file); every later stdin line is an op forwarded to the node,
//! and every line the node answers is printed on stdout. Exit codes (contract "Registration"): 0 released (stdin
//! ended and every op was answered), 1 daemon gone, 2 setup or input, 3 replaced. The OS service install of
//! `service.go` and `service_task.go` is Phase 4 (D6).
//!
//! It also holds the client connection the P2-E verbs share: the implementation check of the switch contract (only a
//! Rust daemon passes; a Go daemon is refused before it gets anything but the check line), with the socket kept
//! whole so a holder can half-close it and a watch can read it from another thread.
//!
//! Owner: lane P2-E (services). Ports: `pen/internal/cli/svcregister.go`.
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2").

use std::io::{self, BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use goat2_pen_proto::tokens::service::{decode_key32, valid_service_name};
use goat2_pen_store::Home;

use super::Invocation;
use super::common::{Flags, open_state};
use crate::pq_flag::quote;

#[cfg(unix)]
pub(super) type Stream = std::os::unix::net::UnixStream;
#[cfg(windows)]
pub(super) type Stream = socket2::Socket;

/// Go's `ErrNotRunning`.
pub(super) const ERR_NOT_RUNNING: &str = "the pen daemon is not running (goat2-pen up starts it)";
const CHECK_DEADLINE: Duration = Duration::from_secs(2);
const CHECK_CAP: usize = 64 << 10;
/// The caps of a forwarded op line and of a node line (`serviceOpCap`, `serviceAnswerCap`).
const OP_CAP: usize = 4096;
const ANSWER_CAP: usize = 64 << 10;
/// How long the child waits for the node's close once stdin ended (`serviceEndGrace`).
const END_GRACE: Duration = Duration::from_secs(30);
/// Each wait for a node line before the child looks at its state again.
const POLL: Duration = Duration::from_millis(250);

/// Exit codes.
const RELEASED: i32 = 0;
const DAEMON_GONE: i32 = 1;
const FAILED: i32 = 2;
const REPLACED: i32 = 3;

#[cfg(unix)]
fn connect(path: &std::path::Path) -> io::Result<Stream> {
    Stream::connect(path)
}

#[cfg(windows)]
fn connect(path: &std::path::Path) -> io::Result<Stream> {
    let s = socket2::Socket::new(socket2::Domain::UNIX, socket2::Type::STREAM, None)?;
    s.connect(&socket2::SockAddr::unix(path)?)?;
    Ok(s)
}

/// A control connection on which a Rust daemon answered the check.
pub(super) struct RustConn {
    pub stream: Stream,
    buf: Vec<u8>,
}

fn timed_out(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

impl RustConn {
    /// Writes `line` (LF included).
    pub fn send(&mut self, line: &[u8]) -> io::Result<()> {
        (&self.stream).write_all(line)
    }

    /// One line, LF included, of at most `cap` bytes, before `deadline` (none: wait). A timeout keeps what was read
    /// for the next call.
    pub fn line(&mut self, cap: usize, deadline: Option<Instant>) -> io::Result<Vec<u8>> {
        let mut scanned = 0;
        loop {
            if let Some(i) = self.buf[scanned..].iter().position(|&b| b == b'\n') {
                let end = scanned + i + 1;
                if end > cap {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("a line is over {cap} bytes"),
                    ));
                }
                return Ok(self.buf.drain(..end).collect());
            }
            scanned = self.buf.len();
            if self.buf.len() >= cap {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("a line is over {cap} bytes"),
                ));
            }
            let wait = match deadline {
                None => None,
                Some(d) => Some(
                    d.checked_duration_since(Instant::now())
                        .filter(|w| !w.is_zero())
                        .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "deadline"))?,
                ),
            };
            // macOS refuses SO_RCVTIMEO once the peer closed; the answer may already be waiting
            let _ = self.stream.set_read_timeout(wait);
            let mut chunk = [0u8; 4096];
            match (&self.stream).read(&mut chunk) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "the daemon closed the connection",
                    ));
                }
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if timed_out(&e) => {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "deadline"));
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
}

/// Whether bytes or the peer's end wait on the socket right now.
fn more_waiting(stream: &Stream) -> io::Result<bool> {
    stream.set_nonblocking(true)?;
    let mut one = [0u8; 1];
    let r = (&*stream).read(&mut one);
    stream.set_nonblocking(false)?;
    match r {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(false),
        Err(e) => Err(e),
    }
}

/// Opens `<home>/control.sock` and runs the implementation check; none when nothing listens.
pub(super) fn dial_rust(home: &Home) -> Result<Option<RustConn>, String> {
    let path = home.path("control.sock");
    let Ok(stream) = connect(&path) else {
        return Ok(None);
    };
    let bad = |e: &dyn std::fmt::Display| format!("daemon implementation check failed: {e}");
    stream
        .set_write_timeout(Some(CHECK_DEADLINE))
        .map_err(|e| bad(&e))?;
    let mut c = RustConn {
        stream,
        buf: Vec::new(),
    };
    c.send(b"{\"op\":\"status\",\"continue\":true}\n")
        .map_err(|e| bad(&e))?;
    let line = c
        .line(CHECK_CAP, Some(Instant::now() + CHECK_DEADLINE))
        .map_err(|e| bad(&e))?;
    let status: serde_json::Value =
        serde_json::from_slice(&line).map_err(|_| bad(&"invalid response"))?;
    if status.get("impl").and_then(|v| v.as_str()) != Some("rust") {
        return Err(format!(
            "the daemon at {} is Go {} (no \"impl\":\"rust\" in its status); goat2-pen-rust drives only a Rust daemon",
            path.display(),
            goat2_pen_store::dirs::binary(home.channel())
        ));
    }
    if !c.buf.is_empty() || more_waiting(&c.stream).map_err(|e| bad(&e))? {
        return Err(bad(&"unexpected data after the status"));
    }
    c.stream.set_write_timeout(None).map_err(|e| bad(&e))?;
    Ok(Some(c))
}

/// A shared output.
pub(super) type Out = Arc<Mutex<dyn Write + Send>>;

pub(super) fn say(w: &Out, s: &str) {
    let mut w = w.lock().unwrap_or_else(|e| e.into_inner());
    let _ = w.write_all(s.as_bytes());
    let _ = w.flush();
}

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    let out: Out = Arc::new(Mutex::new(io::stdout()));
    let err: Out = Arc::new(Mutex::new(io::stderr()));
    register(
        inv.args,
        || open_state(inv.channel),
        Box::new(io::stdin()),
        &out,
        &err,
    )
}

/// Reads the 43-character base64url key and its LF, and nothing after it.
fn read_key_line(r: &mut impl BufRead) -> Result<String, String> {
    let mut line = Vec::new();
    let mut one = [0u8; 1];
    while line.len() < 44 {
        if r.read_exact(&mut one).is_err() {
            return Err("stdin ended before the key line".into());
        }
        if one[0] == b'\n' {
            break;
        }
        line.push(one[0]);
    }
    match std::str::from_utf8(&line) {
        Ok(k) if decode_key32(k).is_some() => Ok(k.to_owned()),
        _ => Err("the key line must be 32 bytes as 43 base64url characters and LF".into()),
    }
}

/// Both sides' counts: the node answers every op once, in order; events are no answers.
#[derive(Default)]
struct Counts {
    released: AtomicBool,
    released_at: Mutex<Option<Instant>>,
    forwarded: AtomicI64,
    answered: AtomicI64,
    done: AtomicBool,
}

impl Counts {
    fn unanswered(&self) -> i64 {
        self.forwarded.load(Ordering::SeqCst) - self.answered.load(Ordering::SeqCst)
    }
}

/// One line of at most `cap` bytes with its LF; none at EOF (a partial last line is dropped).
fn capped_line(r: &mut impl BufRead, cap: usize) -> io::Result<Option<Vec<u8>>> {
    let mut out = Vec::new();
    loop {
        let buf = r.fill_buf()?;
        if buf.is_empty() {
            return Ok(None);
        }
        let (n, done) = match buf.iter().position(|&b| b == b'\n') {
            Some(i) => (i + 1, true),
            None => (buf.len(), false),
        };
        out.extend_from_slice(&buf[..n]);
        r.consume(n);
        if out.len() > cap {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("a line is over {cap} bytes"),
            ));
        }
        if done {
            return Ok(Some(out));
        }
    }
}

/// `forwardOps`: forwards each stdin line until stdin ends, then half-closes. The exit code when it decides the end.
fn forward_ops(stdin: &mut impl BufRead, node: &Stream, c: &Counts, err: &Out) -> Option<i32> {
    loop {
        match capped_line(stdin, OP_CAP) {
            Ok(None) => {
                *c.released_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
                c.released.store(true, Ordering::SeqCst);
                return match node.shutdown(std::net::Shutdown::Write) {
                    Ok(()) => None,
                    Err(_) if c.unanswered() == 0 => Some(RELEASED),
                    Err(e) => {
                        say(
                            err,
                            &format!(
                                "goat2-pen service: could not end the ops with {} unanswered: {e}\n",
                                c.unanswered()
                            ),
                        );
                        Some(FAILED)
                    }
                };
            }
            Ok(Some(op)) => {
                c.forwarded.fetch_add(1, Ordering::SeqCst);
                if let Err(e) = (&*node).write_all(&op) {
                    say(
                        err,
                        &format!("goat2-pen service: could not forward an op: {e}\n"),
                    );
                    return Some(FAILED);
                }
            }
            Err(e) => {
                say(err, &format!("goat2-pen service: {e}\n"));
                return Some(FAILED);
            }
        }
    }
}

/// Prints the node's lines until the registration ends; the exit code.
fn node_lines(mut conn: RustConn, name: &str, c: &Counts, out: &Out, err: &Out) -> Option<i32> {
    loop {
        let line = match conn.line(ANSWER_CAP, Some(Instant::now() + POLL)) {
            Ok(l) => l,
            Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                if c.done.load(Ordering::SeqCst) {
                    return None;
                }
                let since = *c.released_at.lock().unwrap_or_else(|e| e.into_inner());
                if since.is_some_and(|at| at.elapsed() >= END_GRACE) {
                    say(
                        err,
                        &format!(
                            "goat2-pen service: the pen daemon did not answer {} forwarded op(s) of {name} within {}s after stdin ended\n",
                            c.unanswered(),
                            END_GRACE.as_secs()
                        ),
                    );
                    return Some(DAEMON_GONE);
                }
                continue;
            }
            Err(_) => {
                let released = c.released.load(Ordering::SeqCst);
                if released && c.unanswered() == 0 {
                    return Some(RELEASED);
                }
                if released {
                    say(
                        err,
                        &format!(
                            "goat2-pen service: the pen daemon closed the registration of {name} before answering {} forwarded op(s)\n",
                            c.unanswered()
                        ),
                    );
                } else {
                    say(
                        err,
                        &format!(
                            "goat2-pen service: the pen daemon closed the registration of {name}\n"
                        ),
                    );
                }
                return Some(DAEMON_GONE);
            }
        };
        if line.len() == 1 {
            continue;
        }
        let t = serde_json::from_slice::<serde_json::Value>(&line)
            .ok()
            .and_then(|v| v.get("t").and_then(|t| t.as_str()).map(str::to_owned))
            .unwrap_or_default();
        if t == "replaced" {
            say(
                err,
                &format!("goat2-pen service: {name} was replaced by a newer registration\n"),
            );
            return Some(REPLACED);
        }
        say(out, &String::from_utf8_lossy(&line));
        if matches!(
            t.as_str(),
            "clients" | "refused" | "invite" | "invite-cancelled"
        ) {
            c.answered.fetch_add(1, Ordering::SeqCst);
        }
    }
}

/// `RunService` with its home, stdin and outputs given.
pub(super) fn register(
    args: &[String],
    home: impl FnOnce() -> Result<Home, String>,
    stdin: Box<dyn Read + Send>,
    out: &Out,
    err: &Out,
) -> i32 {
    let usage = "usage: goat2-pen service register <name> --port <port>   (the key comes on stdin)";
    let die = |e: &str| {
        say(err, &format!("goat2-pen service: {e}\n"));
        FAILED
    };
    if args.first().map(String::as_str) != Some("register") {
        return die(usage);
    }
    let mut f = Flags::new("service register").string(
        "port",
        "",
        "the loopback port the program listens on",
    );
    let Ok(pos) = f.parse(&args[1..]) else {
        return FAILED;
    };
    let port_text = f.get_str("port");
    let port = match port_text.as_str() {
        "" => 0,
        p => match p.parse::<i64>() {
            Ok(p) => p,
            Err(_) => {
                say(
                    err,
                    &format!("invalid value {} for flag -port: parse error\n", quote(p)),
                );
                let _ = Flags::new("service register")
                    .string("port", "", "the loopback port the program listens on")
                    .parse(&["-h".to_owned()]);
                return FAILED;
            }
        },
    };
    if pos.len() != 1 {
        return die(usage);
    }
    let name = &pos[0];
    if !valid_service_name(name) {
        return die(&format!("bad service name {}", quote(name)));
    }
    if !(1..=65535).contains(&port) {
        return die("--port must be 1 to 65535");
    }
    let mut stdin = BufReader::with_capacity(OP_CAP, stdin);
    let key = match read_key_line(&mut stdin) {
        Ok(k) => k,
        Err(e) => return die(&e),
    };
    let home = match home() {
        Ok(h) => h,
        Err(e) => return die(&e),
    };
    let mut conn = match dial_rust(&home) {
        Ok(Some(c)) => c,
        Ok(None) => return die(ERR_NOT_RUNNING),
        Err(e) => return die(&e),
    };
    let req = format!(
        "{{\"op\":\"service.register\",\"name\":\"{name}\",\"port\":{port},\"key\":\"{key}\"}}\n"
    );
    if let Err(e) = conn.send(req.as_bytes()) {
        return die(&e.to_string());
    }
    let first = match conn.line(ANSWER_CAP, None) {
        Ok(l) => l,
        Err(e) => return die(&e.to_string()),
    };
    let v: serde_json::Value = serde_json::from_slice(&first).unwrap_or_default();
    let t = v.get("t").and_then(|t| t.as_str()).unwrap_or_default();
    if t != "registered" {
        return die(&format!("unexpected answer {}", quote(t)));
    }
    let id = v.get("id").and_then(|t| t.as_str()).unwrap_or_default();
    say(out, &format!("pen-service v1 registered {name} {id}\n"));
    let writer = match conn.stream.try_clone() {
        Ok(w) => w,
        Err(e) => return die(&e.to_string()),
    };
    let counts = Arc::new(Counts::default());
    let (tx, ended) = mpsc::channel();
    {
        let (c, err, tx) = (Arc::clone(&counts), Arc::clone(err), tx.clone());
        std::thread::spawn(move || {
            if let Some(code) = forward_ops(&mut stdin, &writer, &c, &err) {
                let _ = tx.send(code);
            }
        });
    }
    {
        let (c, out, err, name) = (
            Arc::clone(&counts),
            Arc::clone(out),
            Arc::clone(err),
            name.clone(),
        );
        std::thread::spawn(move || {
            if let Some(code) = node_lines(conn, &name, &c, &out, &err) {
                let _ = tx.send(code);
            }
        });
    }
    let code = ended.recv().unwrap_or(DAEMON_GONE);
    counts.done.store(true, Ordering::SeqCst);
    code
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
        let mut o = Options::new(s.home.clone());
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

#[cfg(all(test, unix))]
mod tests {
    use std::io::Write as _;
    use std::os::unix::net::UnixStream;

    use goat2_pen_node::services::ServicesLane;

    use super::fixture::*;
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    /// The test's end of stdin, the verb's thread, stdout and stderr.
    type Spawned = (
        UnixStream,
        std::thread::JoinHandle<i32>,
        Arc<Mutex<Vec<u8>>>,
        Arc<Mutex<Vec<u8>>>,
    );

    /// Runs the verb on a thread with stdin from a socket pair.
    fn spawn(s: &Scratch, a: &[&str]) -> Spawned {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let ((out, ob), (err, eb)) = (capture(), capture());
        let (home, a) = (s.home.clone(), args(a));
        let t = std::thread::spawn(move || {
            register(&a, move || Ok(home), Box::new(theirs), &out, &err)
        });
        (ours, t, ob, eb)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_registration_forwards_ops_and_ends_when_stdin_does() {
        let (s, _) = scratch();
        let lane = ServicesLane::default();
        start(&s, &[&lane]).await;
        let (mut stdin, t, out, err) = spawn(&s, &["register", "echo", "--port", "4000"]);
        stdin.write_all(format!("{KEY}\n").as_bytes()).unwrap();
        until(|| text(&out).starts_with("pen-service v1 registered echo ")).await;
        assert_eq!(lane.services().registrations(), 1);
        stdin
            .write_all(b"{\"op\":\"service.invite.cancel\",\"id\":\"AAAAAAAAAAAAAAAA\"}\n")
            .unwrap();
        until(|| text(&out).contains("\"t\":\"refused\"")).await;
        drop(stdin);
        assert_eq!(
            tokio::task::spawn_blocking(move || t.join().unwrap())
                .await
                .unwrap(),
            0,
            "{}",
            text(&err)
        );
        until(|| lane.services().registrations() == 0).await;
        let lines: Vec<String> = text(&out).lines().map(str::to_owned).collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].split(' ').count(), 5);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_replaced_registration_exits_3() {
        let (s, _) = scratch();
        let lane = ServicesLane::default();
        start(&s, &[&lane]).await;
        let (mut a, ta, aout, aerr) = spawn(&s, &["register", "--port=4000", "echo"]);
        a.write_all(format!("{KEY}\n").as_bytes()).unwrap();
        until(|| text(&aout).starts_with("pen-service v1 registered")).await;
        let (mut b, _tb, bout, _) = spawn(&s, &["register", "echo", "--port", "4001"]);
        b.write_all(format!("{KEY}\n").as_bytes()).unwrap();
        until(|| text(&bout).starts_with("pen-service v1 registered")).await;
        assert_eq!(
            tokio::task::spawn_blocking(move || ta.join().unwrap())
                .await
                .unwrap(),
            3
        );
        assert_eq!(
            text(&aerr),
            "goat2-pen service: echo was replaced by a newer registration\n"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn setup_failures_exit_2() {
        let (s, _) = scratch();
        let run = |a: &[&str], stdin: &[u8]| {
            let (mut ours, t, _, err) = spawn(&s, a);
            ours.write_all(stdin).unwrap();
            drop(ours);
            (t.join().unwrap(), text(&err))
        };
        let usage = "goat2-pen service: usage: goat2-pen service register <name> --port <port>   (the key comes on stdin)\n";
        assert_eq!(run(&["list"], b""), (2, usage.to_owned()));
        assert_eq!(
            run(&["register", "Bad", "--port", "1"], b""),
            (
                2,
                "goat2-pen service: bad service name \"Bad\"\n".to_owned()
            )
        );
        assert_eq!(
            run(&["register", "echo"], b""),
            (
                2,
                "goat2-pen service: --port must be 1 to 65535\n".to_owned()
            )
        );
        assert_eq!(
            run(&["register", "echo", "--port", "4000"], b""),
            (
                2,
                "goat2-pen service: stdin ended before the key line\n".to_owned()
            )
        );
        assert_eq!(
            run(&["register", "echo", "--port", "4000"], b"short\n"),
            (2, "goat2-pen service: the key line must be 32 bytes as 43 base64url characters and LF\n".to_owned())
        );
        // nothing listens
        assert_eq!(
            run(
                &["register", "echo", "--port", "4000"],
                format!("{KEY}\n").as_bytes()
            ),
            (2, format!("goat2-pen service: {ERR_NOT_RUNNING}\n"))
        );
    }
}
