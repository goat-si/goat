//! Test harness of part `codes`: scratch homes (temporary folders, never a live data home), a daemon in this process
//! with the membership, sessions and account lanes and the test port, a direct listener in front of it, control
//! clients, and a Rust `goat2-pen-rust` peer (its ready line awaited before any deadline, its
//! environment cleared, killed and reaped by its guard; AGENTS.md fake-child rule).
//!
//! Owner: lane P2-G (account), part `codes` (tests only).
#![allow(dead_code)]

use std::path::PathBuf;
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
    pub(crate) now: Option<crate::runtime::options::Clock>,
}

/// Starts a daemon on `s` and waits for its ready callback.
pub(crate) async fn start(s: &Scratch, setup: Setup) -> Node {
    let mut opts = Options::new(s.home.clone());
    opts.log = Arc::new(|_| {});
    if let Some(now) = setup.now {
        opts.now = now;
    }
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

// --- Unix only: the control client (a Unix socket) and the relay peer (its ready pipe on fd 3) ---------------------

#[cfg(unix)]
pub(crate) use unix_only::*;

#[cfg(unix)]
mod unix_only {
    use std::io::{BufRead as _, BufReader as StdBufReader};
    use std::path::Path;
    use std::process::{Command, Stdio};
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

    // --- the relay peer -------------------------------------------------------------------------------------------------

    /// A relay child process with a scratch `HOME`, killed and reaped on drop unless it ended. The `Child` handle is kept
    /// until it is reaped, so a kill can never reach a reused pid.
    pub(crate) struct RelayChild {
        child: std::process::Child,
    }

    impl Drop for RelayChild {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    fn relay_command(root: &Path) -> Command {
        let mut cmd = Command::new(goat2_pen_testkit::pen_binary());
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

    impl RelayChild {
        /// `goat2-pen relay serve --plain` on loopback; its URL once it listens.
        pub(crate) fn relay(root: &Path) -> (RelayChild, String) {
            let mut cmd = relay_command(root);
            cmd.args(["relay", "serve", "--plain", "--listen", "127.0.0.1:0"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            let mut child = cmd.spawn().unwrap();
            let stdout = child.stdout.take().unwrap();
            let g = RelayChild { child };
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
