//! Live IPv4 multicast on 224.0.0.251:5353 between this crate and a Go child (`TestDiscoveryLiveHelper` in
//! `pen/conformance-vectors/host/discovery_test.go`, built from this checkout), both ways: a Go advertiser found by
//! the Rust browser and withdrawn by its goodbye, and the Rust runtime found by a Go browser and withdrawn the same
//! way. Both ends turn multicast loopback on so one host hears itself (Go's own `ListenMulticastUDP` turns it off).
//!
//! Ignored by default: it needs Go, port 5353 shareable with `SO_REUSEADDR` and a multicast route. Run it with
//! `cargo test -p goat2-pen-discovery --test discovery_live -- --ignored` on Linux or macOS (Go does not run these on
//! Windows either). Each child is awaited for its ready line (bounded) before any deadline starts, and its
//! environment is scrubbed of the host's runtime variables.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use goat2_pen_discovery::mdns::{
    Browser, BrowserOptions, Cache, Discovery, DiscoveryOptions, MulticastOptions,
    MulticastTransport, Record,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::Instant;

const READY_WITHIN: Duration = Duration::from_secs(60);

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Builds the Go test binary of `pen/conformance-vectors/host` once per run, into this test's target scratch folder.
fn go_helper() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("discovery-host.test");
        let mut cmd = std::process::Command::new("go");
        cmd.args(["test", "-c", "-o"])
            .arg(&out)
            .arg("./conformance-vectors/host")
            .current_dir(repo_root().join("pen"));
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
        let status = cmd
            .status()
            .expect("go is needed for the live multicast test");
        assert!(status.success(), "go test -c failed: {status}");
        out
    })
}

struct GoChild {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Lines<BufReader<ChildStdout>>,
}

impl GoChild {
    fn spawn(envs: &[(&str, String)]) -> Self {
        let mut cmd = std::process::Command::new(go_helper());
        cmd.args(["-test.run", "^TestDiscoveryLiveHelper$", "-test.count=1"]);
        goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let mut cmd = Command::from(cmd);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd.spawn().expect("spawn the Go helper");
        let stdin = child.stdin.take();
        let lines = BufReader::new(child.stdout.take().expect("stdout")).lines();
        Self {
            child,
            stdin,
            lines,
        }
    }

    /// The next stdout line that starts with prefix, within the bound.
    async fn expect(&mut self, prefix: &str, within: Duration) -> String {
        let read = async {
            loop {
                match self.lines.next_line().await.expect("read the Go helper") {
                    Some(line) if line.starts_with(prefix) => return line,
                    Some(_) => {}
                    None => panic!("the Go helper exited before printing {prefix:?}"),
                }
            }
        };
        tokio::time::timeout(within, read)
            .await
            .unwrap_or_else(|_| panic!("no {prefix:?} from the Go helper"))
    }

    async fn exits_cleanly(mut self) {
        let status = tokio::time::timeout(Duration::from_secs(20), self.child.wait())
            .await
            .expect("exit")
            .expect("wait");
        assert!(status.success(), "Go helper exited with {status}");
    }
}

fn run_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{}-{}", std::process::id(), nanos % 1_000_000_000)
}

fn loopback_transport() -> Arc<MulticastTransport> {
    Arc::new(
        MulticastTransport::listen_v4_with(MulticastOptions {
            interface: None,
            loopback: true,
        })
        .expect("open 224.0.0.251:5353"),
    )
}

#[tokio::test]
#[ignore = "live multicast: needs Go and a multicast route; run with --ignored"]
async fn go_advertiser_to_rust_browser_and_goodbye() {
    go_helper();
    let id = run_id();
    let (node, mesh, instance) = (
        format!("n-go-{id}"),
        format!("m-go-{id}"),
        format!("live-go-{id}"),
    );
    let record = json!({
        "instance": instance, "node": node, "mesh": mesh, "host": "", "port": 47001, "ver": "go-live",
        "caps": ["direct", "v2"], "addrs": ["192.168.231.7", "fd00::7"], "txt": {"x": "1"}, "ttl": 120,
    });
    let mut go = GoChild::spawn(&[
        ("GOAT2_PEN_DISCOVERY_HELPER", "advertise".into()),
        ("GOAT2_PEN_DISCOVERY_RECORD", record.to_string()),
    ]);
    go.expect("ready", READY_WITHIN).await;

    let browser = Browser::new(
        loopback_transport(),
        Arc::new(Cache::with_mesh_filter(&mesh)),
        BrowserOptions::default(),
    );
    let find = |peers: Vec<Record>| peers.into_iter().find(|p| p.node_id == node);
    let deadline = Instant::now() + Duration::from_secs(20);
    let found = loop {
        if let Some(rec) = find(browser.browse(Duration::from_secs(1), &mesh).await.unwrap()) {
            break rec;
        }
        assert!(
            Instant::now() < deadline,
            "the Rust browser never heard the Go advertiser"
        );
    };
    assert_eq!(found.instance, instance);
    assert_eq!(found.mesh_id, mesh);
    assert_eq!(found.port, 47001);
    assert_eq!(found.version, "go-live");
    assert_eq!(found.caps, vec!["direct", "v2"]);
    assert_eq!(found.host_name, format!("{instance}.local."));
    assert_eq!(
        found.addresses,
        vec![
            "192.168.231.7".parse::<std::net::IpAddr>().unwrap(),
            "fd00::7".parse().unwrap()
        ]
    );
    assert_eq!(found.ttl, 120);

    // Closing stdin makes the Go advertiser stop and multicast its goodbye; the entry leaves after the 1 s hold.
    drop(go.stdin.take());
    go.expect("stopped", Duration::from_secs(20)).await;
    let deadline = Instant::now() + Duration::from_secs(10);
    while find(
        browser
            .browse(Duration::from_millis(500), &mesh)
            .await
            .unwrap(),
    )
    .is_some()
    {
        assert!(
            Instant::now() < deadline,
            "the Go goodbye never removed the record"
        );
    }
    go.exits_cleanly().await;
}

#[tokio::test]
#[ignore = "live multicast: needs Go and a multicast route; run with --ignored"]
async fn rust_runtime_to_go_browser_and_goodbye() {
    go_helper();
    let id = run_id();
    let (node, mesh, instance) = (
        format!("n-rs-{id}"),
        format!("m-rs-{id}"),
        format!("live-rs-{id}"),
    );
    let rec = Record {
        instance: instance.clone(),
        node_id: node.clone(),
        mesh_id: mesh.clone(),
        port: 47002,
        version: "rust-live".into(),
        caps: vec!["direct".into()],
        addresses: vec!["192.168.231.8".parse().unwrap()],
        ttl: 120,
        ..Default::default()
    };
    let discovery = Discovery::start(loopback_transport(), rec, DiscoveryOptions::default())
        .await
        .unwrap();
    let mut go = GoChild::spawn(&[
        ("GOAT2_PEN_DISCOVERY_HELPER", "browse".into()),
        ("GOAT2_PEN_DISCOVERY_NODE", node.clone()),
        ("GOAT2_PEN_DISCOVERY_MESH", mesh.clone()),
    ]);
    go.expect("ready", READY_WITHIN).await;
    let line = go.expect("found ", Duration::from_secs(40)).await;
    let got: Value = serde_json::from_str(&line["found ".len()..]).unwrap();
    assert_eq!(got["instance"], instance.as_str());
    assert_eq!(got["node"], node.as_str());
    assert_eq!(got["mesh"], mesh.as_str());
    assert_eq!(got["port"], 47002);
    assert_eq!(got["ver"], "rust-live");
    assert_eq!(got["caps"], json!(["direct"]));
    assert_eq!(got["addrs"], json!(["192.168.231.8"]));
    assert_eq!(got["host"], format!("{instance}.local."));
    // The runtime hears its own announcements over loopback, and never lists itself.
    assert!(discovery.peers(&node, &mesh).is_empty());

    discovery.stop().await.unwrap();
    go.expect("gone", Duration::from_secs(20)).await;
    go.exits_cleanly().await;
}
