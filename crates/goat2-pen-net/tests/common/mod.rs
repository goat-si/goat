//! Shared helpers of the live tests: the Go `goat2-pen` oracle built from this checkout, `relay serve --plain` children
//! in scratch homes, and a node uplink on them.
#![allow(dead_code)]

use goat2_pen_net::clock::Cancel;
use goat2_pen_net::conn::BoxConn;
use goat2_pen_net::socket::NetEnv;
use goat2_pen_net::uplink::{Uplink, UplinkError, UplinkOptions};
use goat2_pen_proto::identity::PenIdentity;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::mpsc;

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Builds `goat2-pen` from this checkout once per test binary.
pub fn goat2_pen() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("goat2-pen-p1d{}", std::env::consts::EXE_SUFFIX));
        let status = Command::new("go")
            .current_dir(repo_root().join("pen"))
            .args(["build", "-o", out.to_str().expect("utf8 path"), "."])
            .status()
            .expect("invoke go build for goat2-pen");
        assert!(status.success(), "go build goat2-pen failed");
        out
    })
    .clone()
}

/// One `goat2-pen relay serve --plain` child in a scratch home, killed on drop.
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
        // The guard owns the child from here: a failed start below still kills and reaps it.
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
        // The relay proves it started (its listening line) before any test deadline is armed.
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

pub fn identity(seed: u8) -> Arc<PenIdentity> {
    Arc::new(PenIdentity::from_seeds([seed; 32], [seed.wrapping_add(100); 32]).expect("identity"))
}

/// A node uplink running in the background, its state events and its end.
pub struct Node {
    pub node_id: String,
    pub uplink: Arc<Uplink>,
    pub cancel: Cancel,
    pub states: mpsc::UnboundedReceiver<bool>,
    pub pongs: mpsc::UnboundedReceiver<Duration>,
    pub ended: Option<tokio::task::JoinHandle<UplinkError>>,
}

impl Node {
    pub fn start(
        relay_url: &str,
        id: Arc<PenIdentity>,
        env: NetEnv,
        mut opts: UplinkOptions,
    ) -> Self {
        let (tx, states) = mpsc::unbounded_channel();
        opts.on_state = Some(Arc::new(move |up| {
            let _ = tx.send(up);
        }));
        let (ptx, pongs) = mpsc::unbounded_channel();
        let inner = opts.on_pong.take();
        opts.on_pong = Some(Arc::new(move |rtt| {
            if let Some(f) = &inner {
                f(rtt);
            }
            let _ = ptx.send(rtt);
        }));
        let node_id = id.node_id();
        let uplink = Uplink::new(relay_url, id, env, opts);
        let cancel = Cancel::new();
        let (u, c) = (uplink.clone(), cancel.clone());
        let ended = Some(tokio::spawn(async move { u.run(&c).await }));
        Self {
            node_id,
            uplink,
            cancel,
            states,
            pongs,
            ended,
        }
    }

    /// Waits (bounded) for the next state event.
    pub async fn next_state(&mut self) -> bool {
        tokio::time::timeout(Duration::from_secs(10), self.states.recv())
            .await
            .expect("an uplink state change within 10 s")
            .expect("state channel open")
    }

    /// Waits (bounded) for the uplink's authentication.
    pub async fn wait_up(&mut self) {
        assert!(self.next_state().await, "the uplink authenticated");
    }

    /// Waits (bounded) until the relay has authenticated the uplink: the state goes up, then the first ping (sent right
    /// after the answer) is answered, which the relay does only after it read the answer.
    pub async fn wait_authed(&mut self) {
        self.wait_up().await;
        tokio::time::timeout(Duration::from_secs(10), self.pongs.recv())
            .await
            .expect("the relay answered the first ping within 10 s")
            .expect("pongs open");
    }

    pub async fn accept(&self) -> BoxConn {
        tokio::time::timeout(Duration::from_secs(10), self.uplink.accept())
            .await
            .expect("a session within 10 s")
            .expect("accept queue open")
    }

    /// Waits (bounded) for `run` to return.
    pub async fn ended(&mut self) -> UplinkError {
        let h = self.ended.take().expect("run still owned");
        tokio::time::timeout(Duration::from_secs(10), h)
            .await
            .expect("run ended within 10 s")
            .expect("join")
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// A first client message the relay forwards as is (its first byte is no Noise session kind).
pub fn first_message(tag: &[u8]) -> Vec<u8> {
    let mut m = vec![0x7f];
    m.extend_from_slice(tag);
    m
}

/// Bounded wait for a condition the network settles (a background probe, a pong, a freed slot): checks every 10 ms
/// for up to 10 s, the AGENTS.md bounded readiness wait. No assertion depends on how long it took.
pub async fn eventually(what: &str, mut f: impl FnMut() -> bool) {
    let settled = tokio::time::timeout(Duration::from_secs(10), async {
        while !f() {
            // discipline-allow: test-fixed-sleep bounded readiness poll of state a real socket settles, capped at 10 s
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(settled.is_ok(), "{what} did not happen within 10 s");
}

/// Bounded receive.
pub async fn recv(c: &BoxConn) -> Result<Vec<u8>, goat2_pen_net::conn::LinkError> {
    tokio::time::timeout(Duration::from_secs(10), c.recv())
        .await
        .expect("a message or close within 10 s")
}
