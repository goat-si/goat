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

use std::io::{BufRead, BufReader, Write as _};
use std::net::TcpListener;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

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
        // owned (and killed on drop) before anything below can panic
        self.child = Some(cmd.spawn().expect("spawn goat2-pen relay serve"));
        let stdout = self.child.as_mut().unwrap().stdout.take().unwrap();
        let lines = line_reader(stdout);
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
            // discipline-allow: test-wall-clock bound of a poll after the child proved it started
            assert!(Instant::now() < deadline, "port {} stayed busy", self.port);
            // discipline-allow: test-fixed-sleep bounded poll of a condition after the child proved it started, never a sleep then read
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
/// A daemon child this harness owns and reaps itself (never by its raw pid, so a pid the system reused is never hit).
struct Daemon {
    child: Child,
    code: Option<Option<i32>>,
}

impl Daemon {
    /// Its exit code once it ended within `within` (polled; reaped here).
    fn wait(&mut self, within: Duration) -> Option<Option<i32>> {
        let deadline = Instant::now() + within;
        while self.code.is_none() {
            match self.child.try_wait() {
                Ok(Some(st)) => self.code = Some(st.code()),
                Ok(None) if Instant::now() < deadline => {
                    // discipline-allow: test-fixed-sleep bounded poll of the child's end, never a sleep then read
                    std::thread::sleep(Duration::from_millis(20));
                }
                Ok(None) | Err(_) => break,
            }
        }
        self.code
    }
    fn kill(&mut self) {
        if self.code.is_none() {
            let _ = self.child.kill();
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

    /// A node of `imp` on a copy of this node's home (its daemon stopped first by the caller): every folder and
    /// regular file but the daemon logs, so the copy runs the same identity, config and state.
    pub fn copy_as(&self, imp: Impl) -> Node {
        fn copy(from: &Path, to: &Path) {
            std::fs::create_dir_all(to).unwrap();
            for e in std::fs::read_dir(from).unwrap() {
                let e = e.unwrap();
                let (t, name) = (e.file_type().unwrap(), e.file_name());
                if t.is_dir() {
                    copy(&e.path(), &to.join(&name));
                } else if t.is_file() && !name.to_string_lossy().starts_with("daemon-") {
                    std::fs::copy(e.path(), to.join(&name)).unwrap();
                }
            }
        }
        let n = Node {
            dir: scratch("g2-"),
            imp,
            name: self.name.clone(),
            env: self.env.clone(),
            daemon: None,
            log_n: 0,
        };
        copy(self.dir.path(), n.dir.path());
        n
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
        output_within(self.cmd(self.imp).args(args), WAIT)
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
                // Another test can free fd 3 between the two pipe allocations. If the writer
                // got 3, dup2(3, 3) would leave FD_CLOEXEC set and exec would lose the signal.
                let inherited = if w == 3 {
                    libc::fcntl(w, libc::F_SETFD, 0)
                } else {
                    libc::dup2(w, 3)
                };
                if inherited < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child: Child = cmd.spawn().unwrap();
        // SAFETY: the parent's copies: w closed so EOF comes when the child is gone; r owned by the File.
        unsafe { libc::close(w) };
        let ready = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(r) };
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = BufReader::new(ready).read_line(&mut s);
            let _ = tx.send(s);
        });
        let mut d = Daemon { child, code: None };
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
            // discipline-allow: test-fixed-sleep bounded poll of a condition after the child proved it started, never a sleep then read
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
            // discipline-allow: test-fixed-sleep bounded poll of a condition after the child proved it started, never a sleep then read
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// A plain invite token (`invite --auto`), once the inviter's uplink is up (a live invite opens a signed-out
    /// node's zero-relay gate; the joiner can reach it only after that).
    pub fn invite(&self) -> String {
        let out = self.cli(&["invite", "--auto"]);
        assert!(out.status.success(), "{} invite: {}", self.name, text(&out));
        let token = String::from_utf8_lossy(&out.stdout)
            .split_whitespace()
            .find(|w| w.starts_with("goat2pen1"))
            .expect("a token")
            .to_owned();
        self.wait_status("uplink up for the invite", |s| s["uplink"] == "up");
        token
    }

    /// Joins with `token` through the running daemon.
    pub fn join(&self, token: &str) -> Output {
        self.cli(&["join", "--no-service", token])
    }
}

/// Runs `cmd` to its end within `within`; a CLI that hangs is killed and fails the test.
pub fn output_within(cmd: &mut Command, within: Duration) -> Output {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let read_all = |mut r: Box<dyn std::io::Read + Send>| {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = std::io::Read::read_to_end(&mut r, &mut b);
            b
        })
    };
    let out = read_all(Box::new(child.stdout.take().unwrap()));
    let err = read_all(Box::new(child.stderr.take().unwrap()));
    let deadline = Instant::now() + within;
    let status = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break st;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            // the program only: its arguments and environment may hold a token
            panic!(
                "{} did not end within {within:?}",
                cmd.get_program().to_string_lossy()
            );
        }
        // discipline-allow: test-fixed-sleep bounded poll of a child's end, never a sleep then read
        std::thread::sleep(Duration::from_millis(10));
    };
    Output {
        status,
        stdout: out.join().unwrap(),
        stderr: err.join().unwrap(),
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

mod programs;
pub use programs::*;
// Gate G2b (Phase 2b): the login service, background CLI children, the shared topology matrix and masking.
pub mod account;
// Gate G2b: a raw HTTP client for the dashboard page.
pub mod http;
// Gate G2b: the Rust phone over a relay client socket and the Go reference phone.
pub mod phone;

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
