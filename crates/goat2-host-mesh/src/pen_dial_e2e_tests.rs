//! End to end against real Pen nodes (run by hand: it needs a built goat2-pen-rust):
//!
//!     cargo build -p goat2-pen-cli --bin goat2-pen-rust
//!     GOAT_PEN_IMPL=rust GOAT2_PEN_E2E_BIN=$PWD/target/debug/goat2-pen-rust \
//!         cargo test -p goat2-host-mesh pen_dial::e2e -- --ignored
//!
//! On Windows the same with a goat2-pen-rust.exe (the nodes listen on AF_UNIX control sockets there too).
//!
//! A local plain relay, node a with service goat2 registered by goat2-mesh (the host's own registration and delivery
//! proof), and node b joined to it. b's host opens the stream through b's node with op service.dial: the bytes echo,
//! the path is the relay, b's node counts them, and the goat2-pen given for a pipe is never started.

use std::io::{BufRead as _, BufReader as StdBufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use goat2_mesh::pen::{
    DeliveryPin, PenChannel, PenNode, PenPath, ServiceKey, ServiceTarget, listen_deliveries,
    register,
};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use super::*;

struct Nodes {
    bin: PathBuf,
    root: tempfile::TempDir,
    relay: Child,
}

impl Nodes {
    fn home(&self, n: &str) -> PathBuf {
        self.root.path().join(n)
    }

    /// Runs goat2-pen for node n with a scrubbed environment (AGENTS.md self-hosting isolation).
    fn pen(&self, n: &str, args: &[&str]) -> String {
        let home = self.home(n);
        let out = scrubbed(Command::new(&self.bin))
            .args(args)
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("GOAT2_PEN_HOME", &home)
            .env("GOAT2_PEN_SERVICE", "none")
            .env("GOAT2_PEN_HOSTKEYS", "none")
            .env("GOAT2_PEN_SSH_DIR", home.join("ssh"))
            .output()
            .expect("goat2-pen runs");
        assert!(
            out.status.success(),
            "goat2-pen {args:?} for {n}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    fn node(&self, n: &str) -> PenNode {
        PenNode {
            dir: self.home(n),
            channel: PenChannel::Release,
        }
    }
}

impl Drop for Nodes {
    fn drop(&mut self) {
        for n in ["a", "b"] {
            let _ = scrubbed(Command::new(&self.bin))
                .arg("down")
                .env("GOAT2_PEN_HOME", self.home(n))
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = self.relay.kill();
        let _ = self.relay.wait();
    }
}

fn ls(nodes: &Nodes, n: &str) -> serde_json::Value {
    serde_json::from_str(&nodes.pen(n, &["ls", "--json"])).unwrap()
}

/// An empty environment (AGENTS.md self-hosting isolation); Windows keeps SystemRoot, which networking needs.
fn scrubbed(mut cmd: Command) -> Command {
    cmd.env_clear();
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", root);
    }
    cmd
}

/// A goat2-pen that records a start and fails; on Windows one that does not exist (a pipe could not start).
#[cfg(windows)]
fn fake_pen(dir: &Path) -> PathBuf {
    dir.join("never-pen.exe")
}

#[cfg(unix)]
fn fake_pen(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let p = dir.join("never-pen");
    std::fs::write(
        &p,
        format!(
            "#!/bin/sh\necho start >> '{}/spawns'\nexit 1\n",
            dir.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

#[tokio::test]
#[ignore = "needs GOAT2_PEN_E2E_BIN, a built goat2-pen-rust"]
async fn a_real_node_carries_the_hosts_service_stream_with_no_pipe() {
    let bin = PathBuf::from(std::env::var("GOAT2_PEN_E2E_BIN").expect("GOAT2_PEN_E2E_BIN"));
    // Short: control sockets live under it.
    #[cfg(unix)]
    let root = tempfile::Builder::new()
        .prefix("g2e")
        .tempdir_in("/tmp")
        .unwrap();
    #[cfg(windows)]
    let root = tempfile::Builder::new().prefix("g2e").tempdir().unwrap();
    let mut relay = scrubbed(Command::new(&bin))
        .args(["relay", "serve", "--plain", "--listen", "127.0.0.1:0"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut first = String::new();
    StdBufReader::new(relay.stdout.take().unwrap())
        .read_line(&mut first)
        .unwrap();
    let addr = first
        .split_whitespace()
        .nth(4)
        .expect("relay address")
        .to_owned();
    let relay_url = format!("http://{addr}");
    let nodes = Nodes { bin, root, relay };
    nodes.pen("a", &["up", "--relay", &relay_url, "--name", "a"]);
    let invite = nodes.pen("a", &["invite", "--auto"]);
    nodes.pen("b", &["up", "--relay", &relay_url, "--name", "b"]);
    nodes.pen("b", &["join", invite.trim(), "--name", "b"]);

    let a_ls = ls(&nodes, "a");
    let pin = DeliveryPin {
        channel: PenChannel::Release,
        key: ServiceKey::random(),
        name: "goat2".into(),
        mesh: a_ls["meshId"].as_str().unwrap().into(),
        self_id: a_ls["self"].as_str().unwrap().into(),
    };
    let key = pin.key.clone();
    let (_pin_tx, pin_rx) = tokio::sync::watch::channel(pin);
    let mut listener = listen_deliveries(pin_rx).await.unwrap();
    let _registration = register(&nodes.node("a"), "goat2", listener.port, &key)
        .await
        .unwrap();
    tokio::spawn(async move {
        while let Some(mut d) = listener.deliveries.recv().await {
            tokio::spawn(async move {
                let _ = d.stream.write_all(&d.rest).await;
                let mut buf = vec![0u8; 65536];
                loop {
                    match d.stream.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if d.stream.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                        }
                    }
                }
                let _ = d.stream.shutdown().await;
            });
        }
    });

    let b_ls = ls(&nodes, "b");
    let a = b_ls["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["name"] == "a")
        .unwrap();
    let target = ServiceTarget {
        node_id: a["nodeId"].as_str().unwrap().into(),
        noise_pub: a["noisePub"].as_str().unwrap().into(),
    };
    let never = fake_pen(nodes.root.path());
    let s = tokio::time::timeout(
        Duration::from_secs(30),
        open_pen_service(&nodes.node("b"), &never, &target, "goat2"),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(!s.is_pipe());
    assert_eq!(
        *s.path().borrow(),
        Some(PenPath::Relay(Some(relay_url.clone())))
    );
    let payload: Vec<u8> = (0..200_000u32).map(|i| (i % 253) as u8).collect();
    let (mut rd, mut wr) = tokio::io::split(s);
    let n = payload.len();
    let read = tokio::spawn(async move {
        let mut back = Vec::with_capacity(n);
        rd.read_to_end(&mut back).await.unwrap();
        back
    });
    wr.write_all(&payload).await.unwrap();
    wr.shutdown().await.unwrap();
    let back = tokio::time::timeout(Duration::from_secs(30), read)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(back, payload);
    drop(wr);
    assert!(
        !nodes.root.path().join("spawns").exists(),
        "a goat2-pen pipe was started"
    );
    // b's node counted the stream itself (a pipe would have reported it with traffic.report).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let counted = ls(&nodes, "b")["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == "a")
            .and_then(|m| m["traffic24h"].as_object().cloned());
        if let Some(t) = counted
            && t["in"].as_u64() == Some(n as u64)
            && t["out"].as_u64() == Some(n as u64)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "b's node did not count {n} bytes each way with a"
        );
        // discipline-allow: test-fixed-sleep bounded poll step (10 s deadline) for the node's traffic count
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // PERF-P1-08: a runs no direct listener (the default), so a direct-only dial to it is answered at once with
    // nothing dialed, and never through the relay or a pipe.
    let direct = tokio::time::timeout(
        Duration::from_secs(30),
        open_pen_service_direct(&nodes.node("b"), &target, "goat2"),
    )
    .await
    .unwrap();
    assert!(
        matches!(&direct, Err(PenOpenError::Dial(e)) if e.contains("no direct address")),
        "direct-only dial answered {:?}",
        direct.as_ref().map(|s| s.as_ref().map(|s| s.is_pipe()))
    );
    assert!(
        !nodes.root.path().join("spawns").exists(),
        "a goat2-pen pipe was started"
    );
}
