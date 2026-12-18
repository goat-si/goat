//! Gate G2 harness (Phase 0 blueprint, "Gate G2"): live Go `goat2-pen relay serve --plain` relays, Go and Rust daemons
//! on isolated scratch homes, and the programs a mixed mesh serves (a PENSVC/1 echo program and a TCP echo).
//!
//! Every child is waited for before any deadline is armed (AGENTS.md fake-child rule): relays by their listening
//! line, daemons by the `ready` line on their ready pipe (fd 3, `GOAT2_PEN_READY_FD`), a `service register` child by
//! its `registered` line, a `pipe` by its ready line. Children run with a cleared environment and a scratch `HOME`,
//! so nothing reaches the machine's own Pen (AGENTS.md self-hosting rule), and are killed and reaped on drop. A test
//! that fails prints each daemon's log.
#![cfg(unix)]
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use goat2_pen_proto::tokens::service::{parse_answer, service_challenge_line, service_mac};
use goat2_pen_proto::wire::ChannelTag;
use serde_json::Value;

/// How long a child may take to prove it started, and a converging condition to hold.
pub const WAIT: Duration = Duration::from_secs(45);

/// The Go oracle, built once per test binary from this checkout.
pub fn go() -> &'static Path {
    static GO: OnceLock<PathBuf> = OnceLock::new();
    GO.get_or_init(|| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("pen-oracle-g2/goat2-pen");
        let mut cmd = Command::new("go");
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
        let ok = cmd
            .current_dir(root.join("pen"))
            .args(["build", "-o"])
            .arg(&out)
            .arg(".")
            .status()
            .expect("go is required")
            .success();
        assert!(ok, "Go release build failed");
        out
    })
}

pub fn rust() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_goat2-pen-rust"))
}

/// Which implementation runs a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Impl {
    Go,
    Rust,
}

impl Impl {
    pub fn bin(self) -> &'static Path {
        match self {
            Impl::Go => go(),
            Impl::Rust => rust(),
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Impl::Go => "go",
            Impl::Rust => "rust",
        }
    }
}

/// The four topologies of G2: (first node, second node).
pub const TOPOLOGIES: [(Impl, Impl); 4] = [
    (Impl::Go, Impl::Go),
    (Impl::Go, Impl::Rust),
    (Impl::Rust, Impl::Go),
    (Impl::Rust, Impl::Rust),
];

fn scratch(prefix: &str) -> tempfile::TempDir {
    // /tmp keeps control.sock under the 104-byte AF_UNIX path limit
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in("/tmp")
        .unwrap()
}

/// Reads lines from a child's pipe on a thread.
fn line_reader(r: impl std::io::Read + Send + 'static) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut r = BufReader::new(r);
        loop {
            let mut s = String::new();
            match r.read_line(&mut s) {
                Ok(0) | Err(_) => return,
                Ok(_) => {
                    if tx.send(s).is_err() {
                        return;
                    }
                }
            }
        }
    });
    rx
}

/// A Go relay that permits anonymous uplinks, killed and reaped on drop.
pub struct Relay {
    child: Option<Child>,
    dir: tempfile::TempDir,
    pub port: u16,
    pub url: String,
}

impl Relay {
    pub fn start() -> Relay {
        Self::on(0)
    }

    /// A relay on `port` (0: any free one).
    pub fn on(port: u16) -> Relay {
        let dir = scratch("g2r-");
        let mut r = Relay {
            child: None,
            dir,
            port,
            url: String::new(),
        };
        r.spawn();
        r
    }

    fn spawn(&mut self) {
        let mut cmd = Command::new(go());
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.dir.path())
            .current_dir(self.dir.path())
            .args(["relay", "serve", "--plain", "--listen"])
            .arg(format!("127.0.0.1:{}", self.port))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(self.dir.path().join("relay.log"))
                    .unwrap(),
            );
        let mut child = cmd.spawn().expect("spawn goat2-pen relay serve");
        let lines = line_reader(child.stdout.take().unwrap());
        let line = lines
            .recv_timeout(WAIT)
            .expect("the relay reported its address in time");
        let addr = line
            .strip_prefix("goat2-pen relay listening on ")
            .and_then(|s| s.split_whitespace().next())
            .unwrap_or_else(|| panic!("unexpected relay line {line:?}"))
            .to_owned();
        self.port = addr.rsplit(':').next().unwrap().parse().unwrap();
        self.url = format!("http://{addr}");
        self.child = Some(child);
    }

    /// Kills the relay (its port stays this relay's for [`Self::restart`]).
    pub fn kill(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    /// Starts it again on the same port.
    pub fn restart(&mut self) {
        self.kill();
        let deadline = Instant::now() + WAIT;
        loop {
            // the port may still be in TIME_WAIT for a moment on some systems
            if TcpListener::bind(("127.0.0.1", self.port)).is_ok() {
                break;
            }
            assert!(Instant::now() < deadline, "port {} stayed busy", self.port);
            std::thread::sleep(Duration::from_millis(100));
        }
        self.spawn();
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.kill();
        if std::thread::panicking() {
            let log =
                std::fs::read_to_string(self.dir.path().join("relay.log")).unwrap_or_default();
            eprintln!("---- relay {} log:\n{log}", self.url);
        }
    }
}

/// A running daemon child.
struct Daemon {
    pid: i32,
    exit: mpsc::Receiver<Option<i32>>,
    code: Option<Option<i32>>,
}

impl Daemon {
    fn wait(&mut self, within: Duration) -> Option<Option<i32>> {
        if self.code.is_none() {
            self.code = self.exit.recv_timeout(within).ok();
        }
        self.code
    }
    fn kill(&mut self) {
        if self.code.is_none() {
            // SAFETY: a signal to this test's own child, not yet reported reaped by its reaper thread.
            unsafe { libc::kill(self.pid, libc::SIGKILL) };
            self.wait(WAIT);
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.kill();
    }
}

/// One node: a scratch home run by Go or Rust (the CLI of the same implementation drives it).
pub struct Node {
    dir: tempfile::TempDir,
    pub imp: Impl,
    pub name: String,
    env: Vec<(String, String)>,
    daemon: Option<Daemon>,
    log_n: usize,
}

impl Drop for Node {
    fn drop(&mut self) {
        if let Some(d) = &mut self.daemon {
            d.kill();
        }
        if std::thread::panicking() {
            for i in 0..self.log_n {
                let p = self.dir.path().join(format!("daemon-{i}.log"));
                let log = std::fs::read_to_string(&p).unwrap_or_default();
                eprintln!(
                    "---- {} ({}) daemon log {i}:\n{log}",
                    self.name,
                    self.imp.label()
                );
            }
        }
    }
}

impl Node {
    pub fn new(imp: Impl, name: &str) -> Node {
        Node {
            dir: scratch("g2-"),
            imp,
            name: name.to_owned(),
            env: Vec::new(),
            daemon: None,
            log_n: 0,
        }
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }
    pub fn pen(&self) -> PathBuf {
        self.dir.path().join("pen")
    }
    pub fn sock(&self) -> PathBuf {
        self.pen().join("control.sock")
    }

    /// Sets a variable for every later command and daemon of this node.
    pub fn set_env(&mut self, k: &str, v: &str) {
        self.env.retain(|(a, _)| a != k);
        self.env.push((k.to_owned(), v.to_owned()));
    }

    pub fn cmd(&self, imp: Impl) -> Command {
        let mut c = Command::new(imp.bin());
        c.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.dir.path())
            .env("GOAT2_PEN_HOME", self.pen())
            .env("GOAT2_PEN_HOSTKEYS", "none")
            .env("GOAT2_PEN_SSH_USER", "none")
            .env("GOAT2_PEN_SSH_DIR", self.dir.path().join("ssh"))
            .env("GOAT2_PEN_RELAY_RECOVERY", "off")
            .env("GOAT2_PEN_DIRECT", "off");
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c.stdin(Stdio::null());
        c
    }

    /// A CLI run of this node's implementation.
    pub fn cli(&self, args: &[&str]) -> Output {
        self.cmd(self.imp).args(args).output().unwrap()
    }

    /// Starts `up --foreground` and waits for its ready line; Err(stderr) when it ended before.
    pub fn try_up(&mut self, args: &[&str]) -> Result<(), (Option<i32>, String)> {
        assert!(self.daemon.is_none(), "{} already runs", self.name);
        let mut fds = [0i32; 2];
        // SAFETY: fds holds two descriptors for pipe to fill.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let (r, w) = (fds[0], fds[1]);
        for fd in fds {
            // SAFETY: fd is a descriptor this function owns; close-on-exec so other tests' children inherit neither.
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        }
        let log = self.dir.path().join(format!("daemon-{}.log", self.log_n));
        self.log_n += 1;
        let mut cmd = self.cmd(self.imp);
        cmd.args(["up", "--foreground", "--name", &self.name])
            .args(args)
            .env("GOAT2_PEN_READY_FD", "3")
            .stdout(std::fs::File::create(&log).unwrap())
            .stderr(std::fs::OpenOptions::new().append(true).open(&log).unwrap());
        // SAFETY: only async-signal-safe calls between fork and exec: the write end becomes fd 3.
        unsafe {
            cmd.pre_exec(move || {
                if libc::dup2(w, 3) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child: Child = cmd.spawn().unwrap();
        // SAFETY: the parent's copies: w closed so EOF comes when the child is gone; r owned by the File.
        unsafe { libc::close(w) };
        let ready = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(r) };
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = BufReader::new(ready).read_line(&mut s);
            let _ = tx.send(s);
        });
        let pid = i32::try_from(child.id()).unwrap();
        let (etx, exit) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = etx.send(child.wait().ok().and_then(|s| s.code()));
        });
        let mut d = Daemon {
            pid,
            exit,
            code: None,
        };
        let got = rx.recv_timeout(WAIT).unwrap_or_default();
        if got == "ready\n" {
            self.daemon = Some(d);
            return Ok(());
        }
        let code = d.wait(WAIT).flatten();
        Err((code, std::fs::read_to_string(&log).unwrap_or_default()))
    }

    /// [`Self::try_up`] that must succeed.
    pub fn up(&mut self, args: &[&str]) {
        if let Err((code, log)) = self.try_up(args) {
            panic!(
                "{} ({}) did not start: exit {code:?}\n{log}",
                self.name,
                self.imp.label()
            );
        }
    }

    /// Whether the daemon still runs.
    pub fn running(&mut self) -> bool {
        match &mut self.daemon {
            Some(d) => d.wait(Duration::ZERO).is_none(),
            None => false,
        }
    }

    /// Waits for the daemon to end by itself (a leave, a stop), returning its exit code.
    pub fn wait_exit(&mut self) -> Option<i32> {
        let mut d = self.daemon.take().expect("a daemon");
        d.wait(WAIT).expect("the daemon ended in time")
    }

    /// `down` with this node's CLI, then the daemon's end.
    pub fn down(&mut self) {
        let out = self.cli(&["down"]);
        assert!(out.status.success(), "{} down: {}", self.name, text(&out));
        if let Some(mut d) = self.daemon.take() {
            assert!(d.wait(WAIT).is_some(), "{} stopped in time", self.name);
        }
    }

    /// Kills the daemon (no `down` marker).
    pub fn kill(&mut self) {
        if let Some(mut d) = self.daemon.take() {
            d.kill();
        }
    }

    /// `identity --json`.
    pub fn identity(&self) -> Value {
        let out = self.cli(&["identity", "--json"]);
        assert!(out.status.success(), "{}", text(&out));
        serde_json::from_slice(&out.stdout).unwrap()
    }
    pub fn node_id(&self) -> String {
        self.identity()["nodeId"].as_str().unwrap().to_owned()
    }
    pub fn noise_pub(&self) -> String {
        self.identity()["noisePub"].as_str().unwrap().to_owned()
    }

    /// `ls --json` (from the daemon when one runs).
    pub fn ls(&self) -> Value {
        let out = self.cli(&["ls", "--json"]);
        assert!(out.status.success(), "{} ls: {}", self.name, text(&out));
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// Polls `ls --json` until `pred` holds (bounded by [`WAIT`]).
    pub fn wait_ls(&self, what: &str, pred: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + WAIT;
        loop {
            let v = self.ls();
            if pred(&v) {
                return v;
            }
            assert!(
                Instant::now() < deadline,
                "{} ({}): {what} did not happen; last ls:\n{v:#}",
                self.name,
                self.imp.label()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// One control op, answered by one line: on a verified connection for Rust (the switch check first), plain for Go.
    pub fn op(&self, request: &Value) -> Value {
        let mut s = UnixStream::connect(self.sock()).expect("control socket");
        s.set_read_timeout(Some(WAIT)).unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        if self.imp == Impl::Rust {
            s.write_all(b"{\"op\":\"status\",\"continue\":true}\n")
                .unwrap();
            let mut l = String::new();
            r.read_line(&mut l).unwrap();
            assert!(l.starts_with("{\"impl\":\"rust\""), "{l}");
        }
        let mut line = serde_json::to_vec(request).unwrap();
        line.push(b'\n');
        s.write_all(&line).unwrap();
        let mut l = String::new();
        r.read_line(&mut l).unwrap();
        serde_json::from_str(&l).unwrap_or_else(|e| panic!("{e}: {l:?}"))
    }

    /// Polls op `status` until `pred` holds (bounded by [`WAIT`]).
    pub fn wait_status(&self, what: &str, pred: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + WAIT;
        loop {
            let v = self.op(&serde_json::json!({"op": "status"}));
            if pred(&v) {
                return v;
            }
            assert!(
                Instant::now() < deadline,
                "{} ({}): {what} did not happen; last status:\n{v:#}",
                self.name,
                self.imp.label()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// A plain invite token (`invite --auto`).
    pub fn invite(&self) -> String {
        let out = self.cli(&["invite", "--auto"]);
        assert!(out.status.success(), "{} invite: {}", self.name, text(&out));
        String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .find(|w| w.starts_with("goat2pen1"))
            .expect("a token")
            .to_owned()
    }

    /// Joins with `token` through the running daemon.
    pub fn join(&self, token: &str) -> Output {
        self.cli(&["join", "--no-service", token])
    }
}

/// Every member's node id in an `ls --json` view, sorted.
pub fn member_ids(v: &Value) -> Vec<String> {
    let mut ids: Vec<String> = v["members"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|m| m["nodeId"].as_str().unwrap_or_default().to_owned())
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids
}

/// The member with `node_id` in an `ls --json` view.
pub fn member<'a>(v: &'a Value, node_id: &str) -> Option<&'a Value> {
    v["members"]
        .as_array()?
        .iter()
        .find(|m| m["nodeId"] == node_id)
}

/// Revoked node ids in an `ls --json` view.
pub fn revoked_ids(v: &Value) -> Vec<String> {
    let mut ids: Vec<String> = v["revoked"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|m| m["nodeId"].as_str().unwrap_or_default().to_owned())
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids
}

pub fn text(o: &Output) -> String {
    format!(
        "exit {:?}\nstdout: {}\nstderr: {}",
        o.status.code(),
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// A TCP echo on loopback (a member's `tcp` stream and `forward` reach it).
pub struct TcpEcho {
    pub port: u16,
}

impl TcpEcho {
    pub fn start() -> TcpEcho {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { return };
                std::thread::spawn(move || {
                    let mut w = c.try_clone().unwrap();
                    let _ = std::io::copy(&mut c, &mut w);
                    let _ = w.shutdown(std::net::Shutdown::Write);
                });
            }
        });
        TcpEcho { port }
    }
}

/// A program that serves a Pen service: it passes the PENSVC/1 proof with its key, records the identity line the
/// node sends (line 3), then echoes the stream.
pub struct ServiceProgram {
    pub port: u16,
    pub key: [u8; 32],
    pub name: String,
    pub identities: Arc<Mutex<Vec<String>>>,
    /// Connections the node opened to the program.
    pub accepts: Arc<std::sync::atomic::AtomicUsize>,
    /// Streams that reached their end (the member's FIN) after line 3.
    pub ends: Arc<std::sync::atomic::AtomicUsize>,
}

impl ServiceProgram {
    pub fn start(name: &str, key: [u8; 32]) -> ServiceProgram {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let identities = Arc::new(Mutex::new(Vec::new()));
        let accepts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&accepts);
        let ends = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let ended = Arc::clone(&ends);
        let (ids, label) = (
            Arc::clone(&identities),
            format!("{}-svc/1 {name}", ChannelTag::Release.proto()),
        );
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(c) = c else { return };
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let (ids, label, ended) = (Arc::clone(&ids), label.clone(), Arc::clone(&ended));
                std::thread::spawn(move || {
                    if serve_program(c, &key, &label, &ids) {
                        ended.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                });
            }
        });
        ServiceProgram {
            port,
            key,
            name: name.to_owned(),
            identities,
            accepts,
            ends,
        }
    }

    /// The key line `service register` reads on stdin.
    pub fn key_line(&self) -> String {
        format!("{}\n", b64url(&self.key))
    }
}

pub fn b64url(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for ch in b.chunks(3) {
        let n = (u32::from(ch[0]) << 16)
            | (u32::from(*ch.get(1).unwrap_or(&0)) << 8)
            | u32::from(*ch.get(2).unwrap_or(&0));
        let chars = ch.len() + 1;
        for i in 0..chars {
            out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// One delivery; true when the stream reached the member's FIN.
fn serve_program(c: TcpStream, key: &[u8; 32], label: &str, ids: &Mutex<Vec<String>>) -> bool {
    c.set_read_timeout(Some(WAIT)).unwrap();
    let mut r = BufReader::new(c.try_clone().unwrap());
    let mut w = c;
    let mut l1 = String::new();
    if r.read_line(&mut l1).is_err() {
        return false;
    }
    let Some(nd) = l1
        .strip_prefix("PENSVC/1 ")
        .and_then(|s| goat2_pen_proto::tokens::service::decode_key32(s.trim_end()))
    else {
        return false;
    };
    if l1 != service_challenge_line(&nd) {
        return false;
    }
    let ng = [7u8; 32];
    let a = service_mac(key, label, &[&nd, &ng]);
    let answer = format!("{} {}\n", b64url(&ng), b64url(&a));
    assert!(parse_answer(answer.as_bytes()).is_some());
    if w.write_all(answer.as_bytes()).is_err() {
        return false;
    }
    let mut l3 = String::new();
    if r.read_line(&mut l3).is_err() || l3.is_empty() {
        return false;
    }
    ids.lock().unwrap().push(l3.trim_end().to_owned());
    let mut buf = [0u8; 4096];
    loop {
        match r.read(&mut buf) {
            Ok(0) => {
                let _ = w.shutdown(std::net::Shutdown::Write);
                return true;
            }
            Err(_) => return false,
            Ok(n) => {
                if w.write_all(&buf[..n]).is_err() {
                    return false;
                }
            }
        }
    }
}

/// A `service register` child holding a registration while its stdin stays open.
pub struct Holder {
    child: Child,
    stdin: Option<ChildStdin>,
    pub lines: mpsc::Receiver<String>,
    pub registered: String,
}

impl Holder {
    pub fn start(node: &Node, imp: Impl, prog: &ServiceProgram) -> Holder {
        let mut child = node
            .cmd(imp)
            .args([
                "service",
                "register",
                &prog.name,
                "--port",
                &prog.port.to_string(),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(prog.key_line().as_bytes()).unwrap();
        let lines = line_reader(child.stdout.take().unwrap());
        let errs = line_reader(child.stderr.take().unwrap());
        let registered = match lines.recv_timeout(WAIT) {
            Ok(l) => l,
            Err(_) => panic!(
                "no registered line from {}: {:?}",
                node.name,
                errs.try_iter().collect::<Vec<_>>()
            ),
        };
        Holder {
            child,
            stdin: Some(stdin),
            lines,
            registered,
        }
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A `pipe` child: stdin and stdout are the stream, stderr carries the ready and path lines.
pub struct Pipe {
    child: Child,
    stdin: Option<ChildStdin>,
    out: mpsc::Receiver<Vec<u8>>,
    pub err: mpsc::Receiver<String>,
}

impl Pipe {
    pub fn start(node: &Node, imp: Impl, args: &[&str]) -> Pipe {
        let mut child = node
            .cmd(imp)
            .arg("pipe")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let mut so = child.stdout.take().unwrap();
        let (tx, out) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match so.read(&mut buf) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => {
                        if tx.send(buf[..n].to_vec()).is_err() {
                            return;
                        }
                    }
                }
            }
        });
        let err = line_reader(child.stderr.take().unwrap());
        Pipe {
            child,
            stdin,
            out,
            err,
        }
    }

    /// The next stderr line.
    pub fn err_line(&self) -> String {
        self.err.recv_timeout(WAIT).unwrap_or_default()
    }

    /// Writes `b` and reads the same number of bytes back.
    pub fn echo(&mut self, b: &[u8]) -> Vec<u8> {
        self.stdin.as_mut().unwrap().write_all(b).unwrap();
        let mut got = Vec::new();
        let deadline = Instant::now() + WAIT;
        while got.len() < b.len() {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.out.recv_timeout(left) {
                Ok(c) => got.extend(c),
                Err(_) => break,
            }
        }
        got
    }

    /// Waits for the pipe to end; its exit code and the rest of stderr.
    pub fn finish(mut self) -> (Option<i32>, String) {
        drop(self.stdin.take());
        let deadline = Instant::now() + WAIT;
        let code = loop {
            if let Some(s) = self.child.try_wait().unwrap() {
                break s.code();
            }
            assert!(Instant::now() < deadline, "the pipe did not end in time");
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut rest = String::new();
        while let Ok(l) = self.err.recv_timeout(Duration::from_secs(2)) {
            rest.push_str(&l);
        }
        (code, rest)
    }

    /// Waits for the pipe to end on its own (stdin kept open).
    pub fn wait_end(mut self) -> (Option<i32>, String) {
        let deadline = Instant::now() + WAIT;
        let code = loop {
            if let Some(s) = self.child.try_wait().unwrap() {
                break s.code();
            }
            assert!(Instant::now() < deadline, "the pipe did not end in time");
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut rest = String::new();
        while let Ok(l) = self.err.recv_timeout(Duration::from_secs(2)) {
            rest.push_str(&l);
        }
        drop(self.stdin.take());
        (code, rest)
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A `forward` child; its first stdout line is the forwarding line.
pub struct Forward {
    child: Child,
    _stdin: ChildStdin,
    pub line: String,
    pub local: u16,
    pub err: mpsc::Receiver<String>,
}

impl Forward {
    pub fn start(node: &Node, imp: Impl, args: &[&str]) -> Forward {
        let mut child = node
            .cmd(imp)
            .arg("forward")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let out = line_reader(child.stdout.take().unwrap());
        let err = line_reader(child.stderr.take().unwrap());
        let line = match out.recv_timeout(WAIT) {
            Ok(l) => l,
            Err(_) => panic!(
                "no forwarding line from {}: {:?}",
                node.name,
                err.try_iter().collect::<Vec<_>>()
            ),
        };
        // "forwarding 127.0.0.1:<local> -> <name>:<port> (Ctrl-C stops)"
        let local = line
            .split_whitespace()
            .nth(1)
            .and_then(|a| a.rsplit(':').next())
            .and_then(|p| p.parse().ok())
            .unwrap_or_else(|| panic!("forwarding line {line:?}"));
        Forward {
            child,
            _stdin: stdin,
            line,
            local,
            err,
        }
    }

    /// One connection through the forward: writes `b`, half-closes, reads to the end.
    pub fn echo(&self, b: &[u8]) -> Vec<u8> {
        let mut c = TcpStream::connect(("127.0.0.1", self.local)).unwrap();
        c.set_read_timeout(Some(WAIT)).unwrap();
        c.write_all(b).unwrap();
        c.shutdown(std::net::Shutdown::Write).unwrap();
        let mut got = Vec::new();
        let _ = c.read_to_end(&mut got);
        got
    }

    /// Waits for the forward to end by itself.
    pub fn wait_end(mut self) -> (Option<i32>, String) {
        let deadline = Instant::now() + WAIT;
        let code = loop {
            if let Some(s) = self.child.try_wait().unwrap() {
                break s.code();
            }
            assert!(Instant::now() < deadline, "the forward did not end in time");
            std::thread::sleep(Duration::from_millis(50));
        };
        let mut rest = String::new();
        while let Ok(l) = self.err.recv_timeout(Duration::from_secs(2)) {
            rest.push_str(&l);
        }
        (code, rest)
    }
}

impl Drop for Forward {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Replaces each `(from, to)` in `s` (longest first), so outputs of different runs compare.
pub fn mask(s: &str, pairs: &[(String, String)]) -> String {
    let mut pairs: Vec<&(String, String)> = pairs.iter().filter(|(f, _)| !f.is_empty()).collect();
    pairs.sort_by_key(|(f, _)| std::cmp::Reverse(f.len()));
    let mut out = s.to_owned();
    for (f, t) in pairs {
        out = out.replace(f.as_str(), t);
    }
    out
}

/// This machine's address on its default route (a LAN address a direct listener can serve on), if any.
pub fn lan_ip() -> Option<std::net::IpAddr> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    // no packet is sent: connect only picks the route
    s.connect("192.0.2.1:9").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

/// A session from a stranger (a fresh identity no mesh lists) to `node_id` over `relay`, opened by the node crate's
/// own initiator and path race (`goat2_pen_node::wiring::cli_opener`, the CLI's `pipe` dial): Ok when the node
/// admitted it, else the close code and error (Go's `OpenTCP` / `openMember` with `ident.Generate`).
pub fn stranger_session(
    relay: &str,
    node_id: &str,
    noise_pub: &str,
    target: goat2_pen_node::services::Target,
) -> Result<(), (u16, String)> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let id = Arc::new(goat2_pen_proto::identity::PenIdentity::generate().unwrap());
        let opener = goat2_pen_node::wiring::cli_opener(
            ChannelTag::Release,
            id,
            goat2_pen_proto::noise::PqMode::Prefer,
        );
        let request = goat2_pen_node::services::OpenRequest {
            node_id: node_id.to_owned(),
            noise_pub: noise_pub.to_owned(),
            target,
            direct: Vec::new(),
            relays: vec![relay.to_owned()],
            fallback: Vec::new(),
        };
        match tokio::time::timeout(WAIT, opener.open(request)).await {
            Ok(Ok(o)) => {
                o.link.close(1000).await;
                Ok(())
            }
            Ok(Err(f)) => Err((f.code, f.error)),
            Err(_) => Err((0, "no answer in time".into())),
        }
    })
}
