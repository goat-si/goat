//! P2-F: the signed addrs record across the two implementations on one home. The Rust node signs its list; the Go
//! binary (built from this checkout) loads that `mesh.json`, which verifies every record, and lists the addresses;
//! the Go daemon then withdraws them (it runs with no listener) and records its signing in `addrs.json`; the Rust node
//! loads Go's record and Go's `addrs.json`, and signs its next list after Go's counter, which Go lists again.
//!
//! The Go daemon runs with `GOAT2_PEN_DIRECT=off` (so it opens no listener and no mDNS socket), no host keys, a
//! scratch `HOME` and a scrubbed environment, and is waited for through its ready descriptor before any deadline
//! (AGENTS.md fake-child rule).
#![cfg(unix)]

mod common;

use std::io::{BufRead as _, BufReader};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use common::*;
use goat2_pen_node::StopReason;
use goat2_pen_node::discovery::{
    ADDRS_FILE, DiscoveryLane, DiscoveryOptions, MdnsMode, SignedAddrs,
};
use goat2_pen_node::runtime::direct::DirectRequest;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::mesh_file::MeshFile;
use serde_json::{Value, json};

const READY_WAIT: Duration = Duration::from_secs(60);

fn go() -> &'static Path {
    static GO: OnceLock<PathBuf> = OnceLock::new();
    GO.get_or_init(|| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("pen-oracle-p2f/release");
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

/// The Go binary on the scratch home: a clean environment that names the home and turns every side channel off.
fn go_cmd(s: &Scratch) -> Command {
    let mut c = Command::new(go());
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

fn go_out(s: &Scratch, args: &[&str]) -> Output {
    let o = go_cmd(s).args(args).output().unwrap();
    assert!(
        o.status.success(),
        "go {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    o
}

/// This node's `addrs` and `addrsN` as Go's offline `ls --json` lists them.
fn go_lists(s: &Scratch, node: &str) -> (Value, u64) {
    let ls: Value = serde_json::from_slice(&go_out(s, &["ls", "--json"]).stdout).unwrap();
    let me = ls["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["nodeId"] == node)
        .unwrap_or_else(|| panic!("{ls}"))
        .clone();
    (me["addrs"].clone(), me["addrsN"].as_u64().unwrap_or(0))
}

/// Runs `goat2-pen up --foreground` until `done` holds, then stops it with Go's own `down`.
fn go_daemon(s: &Scratch, done: impl Fn() -> bool) {
    let mut fds = [0i32; 2];
    // SAFETY: fds holds two descriptors for pipe to fill.
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    let (r, w) = (fds[0], fds[1]);
    for fd in fds {
        // SAFETY: fd is a descriptor this function owns.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    let mut cmd = go_cmd(s);
    cmd.args(["up", "--foreground"])
        .env("GOAT2_PEN_READY_FD", "3")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: only dup2 between fork and exec; the write end becomes fd 3 (dup2 clears close-on-exec there).
    unsafe {
        cmd.pre_exec(move || {
            if libc::dup2(w, 3) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = cmd.spawn().unwrap();
    // killed and reaped if any step below fails, so a failing test leaves no Go daemon behind
    let mut guard = KillOnDrop(Some(child));
    // SAFETY: the parent's write end closes so EOF comes when the child is gone; r is owned by the File.
    unsafe { libc::close(w) };
    let ready = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(r) };
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(ready).read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = rx
        .recv_timeout(READY_WAIT)
        .expect("the Go daemon reported ready");
    assert_eq!(line, "ready\n");
    let deadline = std::time::Instant::now() + WAIT;
    while !done() {
        assert!(
            std::time::Instant::now() < deadline,
            "the Go daemon did not sign in time"
        );
        // discipline-allow: test-fixed-sleep bounded poll of a file the ready child writes, never a sleep then read
        std::thread::sleep(Duration::from_millis(20));
    }
    go_out(s, &["down"]);
    // the guard keeps the child until it is seen gone, so a timeout here still kills and reaps it
    let deadline = std::time::Instant::now() + READY_WAIT;
    let status = loop {
        let child = guard.0.as_mut().expect("the child is held");
        if let Some(st) = child.try_wait().unwrap() {
            break st;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the Go daemon did not end after down"
        );
        // discipline-allow: test-fixed-sleep bounded poll of a child's exit after its own down, never a sleep then read
        std::thread::sleep(Duration::from_millis(20));
    };
    guard.0 = None;
    assert!(status.success(), "{status}");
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

fn capture(s: &Scratch) -> Value {
    let mut files = serde_json::Map::new();
    for f in [
        "channel",
        "identity.json",
        "config.json",
        "mesh.json",
        ADDRS_FILE,
    ] {
        if let Ok(contents) = std::fs::read_to_string(s.path(f)) {
            files.insert(f.into(), contents.into());
        }
    }
    files.into()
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
    let mut s = scratch(&[]);
    let record = std::env::var_os("PEN_GO_RECORD").map(PathBuf::from);
    if let Some(previous) = record.as_ref().and_then(|p| std::fs::read(p).ok()) {
        let previous: Value = serde_json::from_slice(&previous).unwrap();
        install(&s, &previous["home"]);
        s.id = s.home.load_identity().unwrap().unwrap();
    }
    let home = capture(&s);
    let node = s.id.node_id();
    let me = s.id.sign_pub_b64();

    // Rust signs; Go loads (verifying every record) and lists it.
    let (addr, n) = rust_signs(&s).await;
    assert!(addr.starts_with("127.0.0.1:"));
    let first_list = go_lists(&s, &node);
    assert_eq!(first_list, (Value::from(vec![addr.clone()]), n));
    let rust_first = capture(&s);
    assert_eq!(recorded(&s).n, n);

    // Go runs with no listener: it withdraws the list (counter n+1) and records that in addrs.json.
    go_daemon(&s, || {
        SignedAddrs::from_value(
            &s.home
                .read_json(ADDRS_FILE)
                .ok()
                .flatten()
                .unwrap_or(goat2_pen_proto::strictjson::Value::Null),
        )
        .is_some_and(|r| r.n > n)
    });
    let go_rec = recorded(&s);
    let withdrawal = capture(&s);
    assert_eq!(
        (go_rec.addrs.is_empty(), go_rec.n, go_rec.key.as_str()),
        (true, n + 1, me.as_str())
    );
    // Rust loads Go's withdrawal: the record verified, the view shows an empty list at Go's counter.
    let mut mf = MeshFile::load(&s.home).unwrap().unwrap();
    let v = mf.set.view().clone();
    assert_eq!(
        (v.members[&me].addrs.clone(), v.members[&me].addrs_n),
        (None, n + 1)
    );

    // Rust signs its next list after Go's counter; Go lists it.
    let (addr2, n2) = rust_signs(&s).await;
    assert_eq!(n2, n + 2);
    assert_eq!(
        recorded(&s),
        SignedAddrs {
            mesh: v.mesh_id.clone(),
            addrs: vec![addr2.clone()],
            n: n2,
            key: me
        }
    );
    let second_list = go_lists(&s, &node);
    assert_eq!(second_list, (Value::from(vec![addr2]), n2));
    if let Some(path) = record {
        let recording = json!({"home": home, "rustFirst": rust_first, "goWithdrawal": withdrawal,
            "rustSecond": capture(&s), "goFirstList": first_list, "goSecondList": second_list});
        std::fs::write(path, serde_json::to_vec_pretty(&recording).unwrap()).unwrap();
    }
}

/// A child killed and reaped when dropped (a failed assertion or deadline in the test).
struct KillOnDrop(Option<std::process::Child>);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if let Some(mut c) = self.0.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}
