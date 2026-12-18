//! Test harness of part `codes`: scratch homes (temporary folders, never a live data home), a daemon in this process
//! with the membership, sessions and account lanes and the test port, a direct listener in front of it, control
//! clients, and the Go `goat2-pen` oracle built from this checkout (its ready line awaited before any deadline, its
//! environment cleared, killed and reaped by its guard; AGENTS.md fake-child rule).
//!
//! Owner: lane P2-G (account), part `codes` (tests only).
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_pen_net::clock::Cancel;
use goat2_pen_net::direct::{DirectOptions, DirectServer};
use goat2_pen_net::socket::NetEnv;
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::record;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;
use goat2_pen_store::config::Config;
use goat2_pen_store::mesh_file::MeshFile;
use tokio::task::JoinHandle;

use super::testport::{ScratchBook, TestPort};
use crate::account::{Account, AccountLane, AccountOptions};
use crate::membership::{Membership, MembershipLane, MembershipOptions};
use crate::runtime::ports::{LinkDriver, RelayPlan};
use crate::runtime::{Core, Daemon, Install, Lane, Options, StopReason};
use crate::sessions::{Sessions, SessionsLane};

/// Bound on any wait once a daemon reported ready.
pub(crate) const WAIT: Duration = Duration::from_secs(20);
pub(crate) const CHECK: &[u8] = b"{\"op\":\"status\",\"continue\":true}\n";

/// A scratch folder: under /tmp on Unix, so a control socket's path stays within the platform's limit; the system's
/// temporary folder elsewhere.
pub(crate) fn short_tempdir(prefix: &str) -> tempfile::TempDir {
    let mut b = tempfile::Builder::new();
    b.prefix(prefix);
    if cfg!(unix) {
        b.tempdir_in("/tmp").unwrap()
    } else {
        b.tempdir().unwrap()
    }
}

/// A scratch home with an identity, a config and a founded mesh.
pub(crate) struct Scratch {
    pub(crate) dir: tempfile::TempDir,
    pub(crate) home: Home,
    pub(crate) id: PenIdentity,
}

pub(crate) fn scratch(name: &str, relays: &[String]) -> Scratch {
    let dir = short_tempdir("p2g-");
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
    MeshFile::found(&home, record::EPOCH_SHARED, &id, name, 1_700_000_000_000).unwrap();
    Scratch { dir, home, id }
}

/// A home Go made (copied identity, config and mesh), or one this test made.
pub(crate) fn open(root: &Path) -> Scratch {
    let dir = short_tempdir("p2g-copy-");
    std::fs::create_dir_all(dir.path().join("pen")).unwrap();
    for f in [
        "channel",
        "identity.json",
        "config.json",
        "mesh.json",
        "offers.json",
    ] {
        let from = root.join("pen").join(f);
        if from.exists() {
            std::fs::copy(&from, dir.path().join("pen").join(f)).unwrap();
        }
    }
    let home = Home::open_dir_with(
        ChannelTag::Release,
        &dir.path().join("pen"),
        Some(dir.path()),
    )
    .unwrap();
    let id = home.load_identity().unwrap().unwrap();
    Scratch { dir, home, id }
}

/// No uplinks.
pub(crate) struct NoLinks;

impl LinkDriver for NoLinks {
    fn start(&self, _: &Arc<Core>, _: &RelayPlan) {}
    fn stop(&self, _: &Arc<Core>, _: &str) {}
}

impl Lane for NoLinks {
    fn name(&self) -> &'static str {
        "nolinks"
    }
    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        at.links(Arc::new(NoLinks))
    }
}

/// A running daemon with the lanes of this part.
pub(crate) struct Node {
    pub(crate) core: Arc<Core>,
    pub(crate) acct: Arc<Account>,
    pub(crate) m: Arc<Membership>,
    pub(crate) sx: Option<Arc<Sessions>>,
    pub(crate) book: Arc<ScratchBook>,
    pub(crate) sock: PathBuf,
    pub(crate) task: JoinHandle<Result<StopReason, String>>,
    pub(crate) direct: Option<std::net::SocketAddr>,
    life: Cancel,
}

impl Drop for Node {
    fn drop(&mut self) {
        self.life.cancel();
        self.core.stop(StopReason::Stopped);
    }
}

impl Node {
    /// Stops the daemon and waits until it ended.
    pub(crate) async fn stop(mut self) {
        self.life.cancel();
        self.core.stop(StopReason::Stopped);
        let t = &mut self.task;
        tokio::time::timeout(WAIT, t)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }
}

/// How a test node runs.
#[derive(Default)]
pub(crate) struct Setup {
    pub(crate) sessions: bool,
    pub(crate) direct: bool,
    pub(crate) no_port: bool,
    /// Loopback `join.code` targets refused, as in production.
    pub(crate) strict: bool,
    pub(crate) codes: Option<super::Options>,
}

/// Starts a daemon on `s` and waits for its ready callback.
pub(crate) async fn start(s: &Scratch, setup: Setup) -> Node {
    let mut opts = Options::new(s.home.clone());
    opts.log = Arc::new(|_| {});
    let (tx, rx) = tokio::sync::oneshot::channel();
    opts.ready = Some(Box::new(move || {
        let _ = tx.send(());
    }));
    let mut d = Daemon::new(opts).unwrap();
    d.install(&NoLinks).unwrap();
    let ml = MembershipLane::new(MembershipOptions::default());
    d.install(&ml).unwrap();
    let m = ml.node().unwrap();
    let sl = setup.sessions.then(SessionsLane::new);
    if let Some(sl) = &sl {
        d.install(sl).unwrap();
    }
    let book = ScratchBook::new(&s.home);
    book.follow(&m);
    let mut codes = setup.codes.unwrap_or_default();
    codes.allow_loopback_code_join = !setup.strict;
    if !setup.no_port {
        codes.port = Some(Arc::new(TestPort {
            book: Arc::clone(&book),
        }));
    }
    let lane = AccountLane::new(AccountOptions {
        codes,
        ..AccountOptions::default()
    });
    lane.hooks().set_membership(Arc::clone(&m)).unwrap();
    if let Some(sl) = &sl {
        lane.hooks().set_sessions(sl.sessions()).unwrap();
    }
    d.install(&lane).unwrap();
    let core = Arc::clone(d.core());
    let task = tokio::spawn(async move {
        d.run(std::future::pending())
            .await
            .map_err(|e| e.to_string())
    });
    tokio::time::timeout(WAIT, rx).await.unwrap().unwrap();
    let life = Cancel::new();
    let sx = sl.map(|l| l.sessions());
    let mut direct = None;
    if setup.direct {
        let sx = sx
            .as_ref()
            .expect("a direct listener needs the sessions lane");
        let srv = DirectServer::new(
            NetEnv::system(),
            DirectOptions {
                node_id: core.keys().node_id.clone(),
                noise_pub: core.keys().noise_pub.clone(),
                accept: sx.accept_queue(),
                life: life.clone(),
                logf: None,
                private_peers_only: false,
                ping_interval: Duration::ZERO,
                pong_timeout: Duration::ZERO,
            },
        );
        let ln = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        direct = Some(ln.local_addr().unwrap());
        tokio::spawn(async move { srv.serve(ln).await });
    }
    Node {
        acct: lane.node().unwrap(),
        core,
        m,
        sx,
        book,
        sock: s.home.path("control.sock"),
        task,
        direct,
        life,
    }
}

/// Waits (bounded, polling) until `f` holds.
pub(crate) async fn until(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !f() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "{what}: not reached in time"
        );
        // discipline-allow: test-fixed-sleep bounded poll of a condition after ready, never a sleep then read
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// --- Unix only: the control client (a Unix socket) and the Go oracle (its ready pipe on fd 3) ---------------------

#[cfg(unix)]
pub(crate) use unix_only::*;

#[cfg(unix)]
mod unix_only {
    use std::io::{BufRead as _, BufReader as StdBufReader, Write as _};
    use std::os::unix::process::CommandExt as _;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::OnceLock;
    use std::time::Duration;

    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
    use tokio::net::UnixStream;

    use super::{CHECK, WAIT};

    /// One control connection.
    pub(crate) struct Client {
        r: BufReader<tokio::net::unix::OwnedReadHalf>,
        w: tokio::net::unix::OwnedWriteHalf,
    }

    impl Client {
        /// A connection on which the check passed.
        pub(crate) async fn verified(sock: &Path) -> Client {
            let (r, w) = UnixStream::connect(sock).await.unwrap().into_split();
            let mut c = Client {
                r: BufReader::new(r),
                w,
            };
            c.send(CHECK).await;
            let l = c.line().await;
            assert!(
                l.starts_with(b"{\"impl\":\"rust\","),
                "{}",
                String::from_utf8_lossy(&l)
            );
            c
        }

        pub(crate) async fn send(&mut self, line: &[u8]) {
            self.w.write_all(line).await.unwrap();
        }

        /// The next line (empty at EOF).
        pub(crate) async fn line(&mut self) -> Vec<u8> {
            let mut b = Vec::new();
            tokio::time::timeout(WAIT, self.r.read_until(b'\n', &mut b))
                .await
                .unwrap()
                .unwrap();
            b
        }

        /// The next line within `d`, none when nothing came.
        pub(crate) async fn line_within(&mut self, d: Duration) -> Option<Vec<u8>> {
            let mut b = Vec::new();
            match tokio::time::timeout(d, self.r.read_until(b'\n', &mut b)).await {
                Ok(r) => {
                    r.unwrap();
                    Some(b)
                }
                Err(_) => None,
            }
        }

        pub(crate) async fn json(&mut self) -> serde_json::Value {
            serde_json::from_slice(&self.line().await).unwrap()
        }

        pub(crate) async fn close(self) {
            drop(self);
        }
    }

    /// One request on a verified connection; its first answer line.
    pub(crate) async fn call(sock: &Path, line: &[u8]) -> Vec<u8> {
        let mut c = Client::verified(sock).await;
        c.send(line).await;
        c.line().await
    }

    // --- the Go oracle -------------------------------------------------------------------------------------------------

    /// This test binary's scratch build folder (`target/tmp`, as Cargo's `CARGO_TARGET_TMPDIR` for integration tests).
    fn target_tmp() -> PathBuf {
        let exe = std::env::current_exe().unwrap();
        exe.ancestors().nth(3).unwrap().join("tmp")
    }

    /// The Go `goat2-pen` of this checkout, built once per test binary.
    pub(crate) fn go_bin() -> PathBuf {
        static BIN: OnceLock<PathBuf> = OnceLock::new();
        BIN.get_or_init(|| {
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let out = target_tmp().join("pen-oracle-p2g/goat2-pen");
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
            assert!(ok, "Go build failed");
            out
        })
        .clone()
    }

    /// A Go child process with a scratch `HOME`, killed and reaped on drop unless it ended. The `Child` handle is kept
    /// until it is reaped, so a kill can never reach a reused pid.
    pub(crate) struct GoChild {
        child: std::process::Child,
    }

    impl Drop for GoChild {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn go_command(root: &Path) -> Command {
        let mut cmd = Command::new(go_bin());
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", root)
            .env("GOAT2_PEN_HOME", root.join("pen"))
            .env("GOAT2_PEN_HOSTKEYS", "none")
            .env("GOAT2_PEN_SSH_USER", "none")
            .env("GOAT2_PEN_SSH_DIR", root.join("ssh"))
            .env("GOAT2_PEN_RELAY_RECOVERY", "off")
            .env("GOAT2_PEN_DIRECT", "off");
        cmd
    }

    impl GoChild {
        /// `goat2-pen up --foreground` on `root` with a ready pipe (fd 3), returned once it wrote `ready`.
        pub(crate) fn daemon(root: &Path, args: &[&str]) -> GoChild {
            let mut fds = [0i32; 2];
            // SAFETY: fds holds two descriptors for pipe to fill.
            assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
            let (r, w) = (fds[0], fds[1]);
            for fd in fds {
                // SAFETY: fd is a descriptor this function owns.
                unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
            }
            let mut cmd = go_command(root);
            cmd.env("GOAT2_PEN_READY_FD", "3")
                .args(["up", "--foreground"])
                .args(args)
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            // SAFETY: only async-signal-safe calls between fork and exec: the write end becomes fd 3.
            unsafe {
                cmd.pre_exec(move || {
                    if libc::dup2(w, 3) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let child = cmd.spawn().unwrap();
            // SAFETY: the parent's copies: w closed so EOF comes when the child is gone; r owned by the File.
            unsafe { libc::close(w) };
            let ready = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(r) };
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut s = String::new();
                let _ = StdBufReader::new(ready).read_line(&mut s);
                let _ = tx.send(s);
            });
            let d = GoChild { child };
            assert_eq!(
                rx.recv_timeout(Duration::from_secs(120)).unwrap(),
                "ready\n"
            );
            d
        }

        /// `goat2-pen relay serve --plain` on loopback; its URL once it listens.
        pub(crate) fn relay(root: &Path) -> (GoChild, String) {
            let mut cmd = go_command(root);
            cmd.args(["relay", "serve", "--plain", "--listen", "127.0.0.1:0"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            let mut child = cmd.spawn().unwrap();
            let stdout = child.stdout.take().unwrap();
            let g = GoChild { child };
            let (tx, rx) = std::sync::mpsc::channel::<String>();
            std::thread::spawn(move || {
                let mut r = StdBufReader::new(stdout);
                let mut line = String::new();
                if r.read_line(&mut line).is_ok() {
                    let _ = tx.send(line.clone());
                }
                line.clear();
                while matches!(r.read_line(&mut line), Ok(n) if n > 0) {
                    line.clear();
                }
            });
            let line = rx.recv_timeout(Duration::from_secs(120)).unwrap();
            let addr = line
                .strip_prefix("goat2-pen relay listening on ")
                .and_then(|r| r.split_whitespace().next())
                .unwrap_or_else(|| panic!("unexpected relay line {line:?}"))
                .to_owned();
            (g, format!("http://{addr}"))
        }

        /// Waits (up to 60 s, polling) for the child to end by itself; its exit code.
        pub(crate) fn wait_end(&mut self) -> Option<i32> {
            let until = std::time::Instant::now() + Duration::from_secs(60);
            loop {
                if let Some(s) = self.child.try_wait().unwrap() {
                    return s.code();
                }
                assert!(
                    std::time::Instant::now() < until,
                    "the Go child did not end"
                );
                // discipline-allow: test-fixed-sleep bounded poll of the child's exit (60 s), never a sleep then read
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    /// One request line on a fresh connection to a Go daemon; its first answer line.
    pub(crate) fn ask_go(sock: &Path, line: &[u8]) -> Vec<u8> {
        let mut s = std::os::unix::net::UnixStream::connect(sock).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        s.write_all(line).unwrap();
        let mut out = Vec::new();
        StdBufReader::new(s).read_until(b'\n', &mut out).unwrap();
        out
    }

    /// A Go connection kept open (streams, waits).
    pub(crate) struct GoConn {
        r: StdBufReader<std::os::unix::net::UnixStream>,
        w: std::os::unix::net::UnixStream,
    }

    impl GoConn {
        pub(crate) fn open(sock: &Path, line: &[u8]) -> GoConn {
            let mut w = std::os::unix::net::UnixStream::connect(sock).unwrap();
            w.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
            w.write_all(line).unwrap();
            GoConn {
                r: StdBufReader::new(w.try_clone().unwrap()),
                w,
            }
        }
        pub(crate) fn line(&mut self) -> Vec<u8> {
            let mut out = Vec::new();
            self.r.read_until(b'\n', &mut out).unwrap();
            out
        }
        pub(crate) fn send(&mut self, line: &[u8]) {
            self.w.write_all(line).unwrap();
        }
    }
}

/// Replaces the digits after each `"<key>":` with 0.
pub(crate) fn mask_num(b: &str, key: &str) -> String {
    let pat = format!("\"{key}\":");
    let (mut out, mut rest) = (String::new(), b);
    while let Some(i) = rest.find(&pat) {
        out.push_str(&rest[..i + pat.len()]);
        rest = &rest[i + pat.len()..];
        let n = rest.bytes().take_while(u8::is_ascii_digit).count();
        out.push('0');
        rest = &rest[n..];
    }
    out.push_str(rest);
    out
}

/// Replaces the string value of each `"<key>":"..."` with `<key>`.
pub(crate) fn mask_str(b: &str, key: &str) -> String {
    let pat = format!("\"{key}\":\"");
    let (mut out, mut rest) = (String::new(), b);
    while let Some(i) = rest.find(&pat) {
        out.push_str(&rest[..i + pat.len()]);
        rest = &rest[i + pat.len()..];
        let n = rest.find('"').unwrap_or(rest.len());
        out.push_str(key);
        rest = &rest[n..];
    }
    out.push_str(rest);
    out
}
