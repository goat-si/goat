//! Shared helpers of the P2-C live tests (included with `#[path]` by `p2c_links.rs` and `p2c_recovery.rs`): the Go
//! `goat2-pen` oracle built from this checkout, `relay serve --plain` children in scratch homes (each proves it
//! started by its listening line before any test deadline is armed, AGENTS.md fake-child rule), scratch Pen homes, an
//! in-process daemon with the links lane, and test entitlements. Nothing here touches a live data home.
#![allow(dead_code)]
#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use goat2_pen_net::clock::SharedClock;
use goat2_pen_net::socket::NetEnv;
use goat2_pen_node::links::{Entitlement, LinkOptions, LinksLane};
use goat2_pen_node::runtime::{Core, Daemon, Lane, Options, StopReason};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::record;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;
use goat2_pen_store::config::Config;
use goat2_pen_store::mesh_file::MeshFile;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _};
use tokio::task::JoinHandle;

/// Bound on any wait (only after every child and daemon reported ready).
pub const WAIT: Duration = Duration::from_secs(15);

/// Builds `goat2-pen` from this checkout once per test binary.
pub fn goat2_pen() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("goat2-pen-p2c");
        let status = Command::new("go")
            .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../pen"))
            .args(["build", "-o", out.to_str().expect("utf8 path"), "."])
            .status()
            .expect("invoke go build for goat2-pen");
        assert!(status.success(), "go build goat2-pen failed");
        out
    })
    .clone()
}

/// One `goat2-pen relay serve --plain` child in a scratch home, killed and reaped on drop.
pub struct GoRelay {
    child: Child,
    pub addr: String,
    _home: tempfile::TempDir,
}

impl GoRelay {
    pub fn spawn(extra: &[&str]) -> Self {
        let home = tempfile::tempdir().expect("scratch home");
        let mut args = vec!["relay", "serve", "--plain", "--listen", "127.0.0.1:0"];
        args.extend_from_slice(extra);
        let mut cmd = Command::new(goat2_pen());
        // The relay never inherits this process's host identity (AGENTS.md self-hosting rule).
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
        cmd.args(&args)
            .env("HOME", home.path())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let child = cmd.spawn().expect("spawn goat2-pen relay serve");
        let mut relay = Self {
            child,
            addr: String::new(),
            _home: home,
        };
        let stdout = relay.child.stdout.take().expect("relay stdout");
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok() {
                let _ = tx.send(line.clone());
            }
            line.clear();
            while matches!(reader.read_line(&mut line), Ok(n) if n > 0) {
                line.clear();
            }
        });
        let line = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("relay did not report its address within 10 s");
        relay.addr = line
            .strip_prefix("goat2-pen relay listening on ")
            .and_then(|r| r.split_whitespace().next())
            .unwrap_or_else(|| panic!("unexpected relay line {line:?}"))
            .to_owned();
        relay
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }
}

impl Drop for GoRelay {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A loopback relay URL nothing listens on (the port was bound and released).
pub fn dead_url() -> String {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    format!("http://{}", l.local_addr().unwrap())
}

/// A scratch Pen home with an identity, a config naming `relays` and a founded mesh.
pub struct Scratch {
    pub dir: tempfile::TempDir,
    pub home: Home,
}

pub fn scratch(relays: &[String]) -> Scratch {
    let dir = tempfile::Builder::new()
        .prefix("p2c-")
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
    c.set_relays(relays);
    home.save_config(&c).unwrap();
    MeshFile::found(
        &home,
        record::EPOCH_SHARED,
        &id,
        "node-a",
        1_700_000_000_000,
    )
    .unwrap();
    Scratch { dir, home }
}

impl Scratch {
    pub fn identity(&self) -> PenIdentity {
        self.home.load_identity().unwrap().unwrap()
    }

    pub fn sock(&self) -> PathBuf {
        self.home.path("control.sock")
    }
}

/// The daemon's log lines.
#[derive(Clone, Default)]
pub struct Logs(pub Arc<Mutex<Vec<String>>>);

impl Logs {
    pub fn has(&self, needle: &str) -> bool {
        self.0.lock().unwrap().iter().any(|l| l.contains(needle))
    }
}

/// Daemon options: uplinks open (`zero_relay_anonymous` as given), the log captured.
pub fn options(s: &Scratch, zero_relay_anonymous: bool, logs: &Logs) -> Options {
    let mut o = Options::new(s.home.clone());
    let l = Arc::clone(&logs.0);
    o.log = Arc::new(move |m: &str| l.lock().unwrap().push(m.to_owned()));
    o.zero_relay_anonymous = zero_relay_anonymous;
    o
}

/// Link options for tests: recovery off, short 4409 backoff, real uplink clock, the given loop clock.
pub fn link_options(clock: Option<SharedClock>) -> LinkOptions {
    let mut o = LinkOptions::new(ChannelTag::Release, false);
    o.replaced_backoff = Duration::from_millis(500);
    o.replaced_max_backoff = Duration::from_secs(1);
    o.net = NetEnv::system();
    if let Some(c) = clock {
        o.clock = c;
    }
    o
}

/// A running daemon.
pub struct Running {
    pub core: Arc<Core>,
    pub task: JoinHandle<Result<StopReason, String>>,
}

impl Running {
    /// Stops it and waits for its end.
    pub async fn stop(self) {
        self.core.stop(StopReason::Stopped);
        tokio::time::timeout(WAIT, self.task)
            .await
            .expect("the daemon stopped in time")
            .unwrap()
            .unwrap();
    }
}

/// Starts a daemon with `lanes` and waits for its ready callback.
pub async fn start(opts: Options, lanes: &[&dyn Lane]) -> Running {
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

/// Waits (bounded, polling) until `f` holds.
pub async fn until(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !f() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "{what}: not reached in time"
        );
        // discipline-allow: test-fixed-sleep bounded poll of state a real socket settles, after every child is ready
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Waits (bounded) until a watch counter reaches `n`.
pub async fn count(rx: &mut tokio::sync::watch::Receiver<u64>, n: u64) {
    tokio::time::timeout(WAIT, rx.wait_for(|v| *v >= n))
        .await
        .expect("counter reached in time")
        .unwrap();
}

/// (url, uplink, source) of every relay as `status` lists them.
pub fn relays(core: &Core) -> Vec<(String, String, String)> {
    core.relays()
        .states(&core.config().relay_list())
        .into_iter()
        .map(|r| (r.url, r.uplink, r.source))
        .collect()
}

pub fn state_of(core: &Core, url: &str) -> String {
    relays(core)
        .into_iter()
        .find(|r| r.0 == url)
        .map(|r| r.1)
        .unwrap_or_default()
}

/// One request on a connection that passed the implementation check; its answer.
pub async fn call(sock: &Path, line: &str) -> serde_json::Value {
    let s = tokio::net::UnixStream::connect(sock).await.unwrap();
    let (r, mut w) = s.into_split();
    let mut r = tokio::io::BufReader::new(r);
    w.write_all(b"{\"op\":\"status\",\"continue\":true}\n")
        .await
        .unwrap();
    let mut b = String::new();
    r.read_line(&mut b).await.unwrap();
    assert!(b.starts_with("{\"impl\":\"rust\","), "{b}");
    w.write_all(format!("{line}\n").as_bytes()).await.unwrap();
    b.clear();
    tokio::time::timeout(WAIT, r.read_line(&mut b))
        .await
        .unwrap()
        .unwrap();
    serde_json::from_str(&b).unwrap()
}

/// One `watch.snapshot` frame: its LAN advice and its relays' (url, uplink).
pub type Frame = (String, Vec<(String, String)>);

/// Every `watch.snapshot` frame, collected until the stream ends (the task returns whether every frame parsed).
pub async fn watch_relays(sock: &Path) -> (Arc<Mutex<Vec<Frame>>>, JoinHandle<bool>) {
    let s = tokio::net::UnixStream::connect(sock).await.unwrap();
    let (r, mut w) = s.into_split();
    let mut r = tokio::io::BufReader::new(r);
    w.write_all(b"{\"op\":\"status\",\"continue\":true}\n")
        .await
        .unwrap();
    let mut b = String::new();
    r.read_line(&mut b).await.unwrap();
    w.write_all(b"{\"op\":\"watch.snapshot\"}\n").await.unwrap();
    let frames = Arc::new(Mutex::new(Vec::new()));
    let f = Arc::clone(&frames);
    let h = tokio::spawn(async move {
        let _w = w;
        loop {
            let mut b = String::new();
            if !matches!(r.read_line(&mut b).await, Ok(n) if n > 0) {
                return true;
            }
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&b) else {
                return false;
            };
            let rs = v["relays"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|x| {
                            (
                                x["url"].as_str().unwrap_or_default().to_owned(),
                                x["uplink"].as_str().unwrap_or_default().to_owned(),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            let advice = v["lanAdvice"].as_str().unwrap_or_default().to_owned();
            f.lock().unwrap().push((advice, rs));
        }
    });
    (frames, h)
}

/// Waits (bounded) until at least `n` sleeps wait on the manual clock.
pub async fn sleepers(clock: &goat2_pen_net::clock::ManualClock, n: usize) {
    tokio::time::timeout(WAIT, clock.wait_for_sleepers(n))
        .await
        .expect("the loops wait on the clock in time");
}

/// An entitlement the test changes.
#[derive(Default)]
pub struct TestToken(pub Mutex<String>);

impl Entitlement for TestToken {
    fn token(&self) -> String {
        self.0.lock().unwrap().clone()
    }
}

/// A test entitlement signer (`relayserver.SignEntitlement`) and the `--entitlement-key` flag that trusts it.
pub struct Signer(PenIdentity);

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

impl Signer {
    pub fn new() -> Self {
        Signer(PenIdentity::from_seeds([7; 32], [8; 32]).unwrap())
    }

    pub fn key_flag(&self) -> String {
        format!("k1={}", b64(self.0.sign_pub()))
    }

    /// A relay-allowed uplink entitlement for `node_id` that expires `secs` from now.
    pub fn token(&self, node_id: &str, secs: u64) -> String {
        let exp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + secs;
        let hdr = b64(br#"{"alg":"EdDSA","typ":"JWT","kid":"k1"}"#);
        let pay = b64(
            serde_json::json!({"accountId": "acct-p2c", "scopes": ["relay:uplink"], "relayAllowed": true, "nodeId": node_id, "exp": exp})
                .to_string()
                .as_bytes(),
        );
        let input = format!("{hdr}.{pay}");
        let sig = self.0.sign_ed25519(input.as_bytes()).unwrap();
        format!("{input}.{}", b64(&sig))
    }
}

/// The links lane with `opts`.
pub fn lane(opts: LinkOptions) -> LinksLane {
    LinksLane::new(opts)
}
