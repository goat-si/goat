//! Address lists and a withdrawal recorded from Go `pen/` at `2b747c0bf5`.
//! The Rust binary lists the recorded Rust-signed addresses. A Rust node loads the signed Go
//! withdrawal and its local counter, then publishes its next addresses for the Rust binary to read.
#![cfg(unix)]

mod common;

use std::process::Command;
use std::sync::Arc;

use common::*;
use goat2_pen_node::StopReason;
use goat2_pen_node::discovery::{
    ADDRS_FILE, DiscoveryLane, DiscoveryOptions, MdnsMode, SignedAddrs,
};
use goat2_pen_node::runtime::direct::DirectRequest;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::mesh_file::MeshFile;
use serde_json::{Value, json};

/// The Rust binary on the scratch home: a clean environment that names the home and turns every side channel off.
fn pen_cmd(s: &Scratch) -> Command {
    let mut c = Command::new(goat2_pen_testkit::pen_binary());
    let root = s.dir.path();
    c.env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", root)
        .env("GOAT2_PEN_HOME", root.join("pen"))
        .env("GOAT2_PEN_HOSTKEYS", "none")
        .env("GOAT2_PEN_SSH_USER", "none")
        .env("GOAT2_PEN_SSH_DIR", root.join("ssh"))
        .env("GOAT2_PEN_RELAY_RECOVERY", "off")
        .env("GOAT2_PEN_DIRECT", "off");
    c
}

/// This node's `addrs` and `addrsN` as the offline CLI `ls --json` lists them.
fn pen_lists(s: &Scratch, node: &str) -> (Value, u64) {
    let output = pen_cmd(s).args(["ls", "--json"]).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let ls: Value = serde_json::from_slice(&output.stdout).unwrap();
    let me = ls["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["nodeId"] == node)
        .unwrap_or_else(|| panic!("{ls}"))
        .clone();
    (me["addrs"].clone(), me["addrsN"].as_u64().unwrap_or(0))
}

fn rust_lane() -> DiscoveryLane {
    let mut o = DiscoveryOptions::new(ChannelTag::Release);
    o.direct_addrs = vec!["127.0.0.1".into()];
    o.mdns = MdnsMode::Off;
    o.windows = false;
    o.interfaces = Some(Arc::new(Vec::new));
    o.default_route = Some(Arc::new(|| None));
    DiscoveryLane::new(o)
}

/// Runs the Rust node with a loopback listener until it signed `127.0.0.1:<port>`; the address and its counter.
async fn rust_signs(s: &Scratch) -> (String, u64) {
    let lane = rust_lane();
    let mut o = s.options();
    o.direct = DirectRequest::Listen {
        addr: "127.0.0.1:0".into(),
        private_peers_only: false,
    };
    let r = start(s, o, &[&lane]).await;
    let addr = lane.direct().direct_addr().unwrap().to_string();
    let me = r.core.keys().sign_pub.clone();
    until(|| r.core.view().members[&me].addrs.as_deref() == Some(&[addr.clone()][..])).await;
    let n = r.core.view().members[&me].addrs_n;
    r.core.stop(StopReason::Signal);
    tokio::time::timeout(WAIT, r.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    (addr, n)
}

fn recorded(s: &Scratch) -> SignedAddrs {
    SignedAddrs::from_value(&s.home.read_json(ADDRS_FILE).unwrap().unwrap()).unwrap()
}

fn install(s: &Scratch, files: &Value) {
    use std::os::unix::fs::PermissionsExt as _;
    for (name, contents) in files.as_object().unwrap() {
        let path = s.path(name);
        std::fs::write(&path, contents.as_str().unwrap()).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_signed_addrs_record_crosses_between_rust_and_go() {
    let recording: Value =
        serde_json::from_str(include_str!("go_recorded/p2f_addrs.json")).unwrap();
    let mut s = scratch(&[]);
    install(&s, &recording["home"]);
    s.id = s.home.load_identity().unwrap().unwrap();
    let node = s.id.node_id();
    let me = s.id.sign_pub_b64();
    let first: (Value, u64) = serde_json::from_value(recording["goFirstList"].clone()).unwrap();
    let (addr, n) = rust_signs(&s).await;
    assert!(addr.starts_with("127.0.0.1:"));
    assert_eq!(n, first.1);
    assert_eq!(recorded(&s).n, n);
    assert_eq!(pen_lists(&s, &node), (json!([addr]), n));

    install(&s, &recording["rustFirst"]);
    assert_eq!(pen_lists(&s, &node), first);
    assert_eq!(recorded(&s).n, n);

    // Go's signed withdrawal and its local counter file are loaded verbatim.
    install(&s, &recording["goWithdrawal"]);
    let go_rec = recorded(&s);
    assert_eq!(
        (go_rec.addrs.is_empty(), go_rec.n, go_rec.key.as_str()),
        (true, n + 1, me.as_str())
    );
    let mut mesh = MeshFile::load(&s.home).unwrap().unwrap();
    let view = mesh.set.view().clone();
    assert_eq!(
        (view.members[&me].addrs.clone(), view.members[&me].addrs_n),
        (None, n + 1)
    );

    let (addr, n2) = rust_signs(&s).await;
    assert_eq!(n2, n + 2);
    assert_eq!(
        recorded(&s),
        SignedAddrs {
            mesh: view.mesh_id,
            addrs: vec![addr.clone()],
            n: n2,
            key: me,
        }
    );
    assert_eq!(pen_lists(&s, &node), (json!([addr]), n2));

    // Go previously read the signed record at this same counter. Compare its exact address
    // and counter against the Rust binary on the original signed input.
    install(&s, &recording["rustSecond"]);
    let second: (Value, u64) = serde_json::from_value(recording["goSecondList"].clone()).unwrap();
    assert_eq!(second.1, n2);
    assert_eq!(pen_lists(&s, &node), second);
}
