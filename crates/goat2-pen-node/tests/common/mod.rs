//! Scratch homes and a daemon in this process for the node's integration tests. Every home is a fresh temporary
//! folder (removed with the guard), never a live data home; the daemon's ready callback is awaited before any test
//! deadline starts (AGENTS.md fake-child rule).
#![allow(dead_code)]
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_pen_node::runtime::{ControlLimits, Core, Daemon, Lane, Options, StopReason};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::record;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;
use goat2_pen_store::config::Config;
use goat2_pen_store::mesh_file::MeshFile;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::UnixStream;
use tokio::task::JoinHandle;

pub const CHECK: &[u8] = b"{\"op\":\"status\",\"continue\":true}\n";
pub const UNVERIFIED: &[u8] =
    b"{\"error\":\"pen impl: unverified client\",\"code\":\"impl_unverified\"}\n";
/// Bound on any wait in these tests (only after the daemon reported ready).
pub const WAIT: Duration = Duration::from_secs(10);

/// A scratch home with an identity, a config and a founded mesh.
pub struct Scratch {
    pub dir: tempfile::TempDir,
    pub home: Home,
    pub id: PenIdentity,
}

pub fn scratch(relays: &[&str]) -> Scratch {
    let dir = tempfile::Builder::new()
        .prefix("p2a-")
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
    pub fn path(&self, name: &str) -> PathBuf {
        self.home.path(name)
    }

    pub fn sock(&self) -> PathBuf {
        self.home.path("control.sock")
    }

    pub fn options(&self) -> Options {
        let mut o = Options::new(self.home.clone());
        o.log = Arc::new(|_| {});
        o
    }
}

/// A running daemon.
pub struct Running {
    pub core: Arc<Core>,
    pub task: JoinHandle<Result<StopReason, String>>,
}

/// Starts a daemon on `_home` (the home `opts` names) and waits for its ready callback.
pub async fn start(_home: &Scratch, opts: Options, lanes: &[&dyn Lane]) -> Running {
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

pub fn limits(f: impl FnOnce(&mut ControlLimits)) -> ControlLimits {
    let mut l = ControlLimits::default();
    f(&mut l);
    l
}

/// One client connection.
pub struct Client {
    r: BufReader<tokio::net::unix::OwnedReadHalf>,
    w: tokio::net::unix::OwnedWriteHalf,
}

impl Client {
    pub async fn connect(sock: &Path) -> Client {
        let (r, w) = UnixStream::connect(sock).await.unwrap().into_split();
        Client {
            r: BufReader::new(r),
            w,
        }
    }

    pub async fn send(&mut self, line: &[u8]) {
        self.w.write_all(line).await.unwrap();
    }

    /// Sends what the daemon may already have stopped reading.
    pub async fn send_late(&mut self, line: &[u8]) {
        let _ = self.w.write_all(line).await;
    }

    /// The next line (empty at EOF).
    pub async fn line(&mut self) -> Vec<u8> {
        let mut b = Vec::new();
        tokio::time::timeout(WAIT, self.r.read_until(b'\n', &mut b))
            .await
            .unwrap()
            .unwrap();
        b
    }

    pub async fn json(&mut self) -> serde_json::Value {
        serde_json::from_slice(&self.line().await).unwrap()
    }

    /// A connection on which the check passed.
    pub async fn verified(sock: &Path) -> Client {
        let mut c = Client::connect(sock).await;
        c.send(CHECK).await;
        let l = c.line().await;
        assert!(
            l.starts_with(b"{\"impl\":\"rust\","),
            "{}",
            String::from_utf8_lossy(&l)
        );
        c
    }
}

/// One request on a fresh connection; its first answer line.
pub async fn call(sock: &Path, line: &[u8]) -> Vec<u8> {
    let mut c = Client::connect(sock).await;
    c.send(line).await;
    c.line().await
}

/// One request on a verified connection; its answer line.
pub async fn call_verified(sock: &Path, line: &[u8]) -> Vec<u8> {
    let mut c = Client::verified(sock).await;
    c.send(line).await;
    c.line().await
}

/// Waits (bounded, polling) until `f` holds.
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
