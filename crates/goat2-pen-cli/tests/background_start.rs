//! `join` with no daemon running (Phase 4c Part 1), through the real binary: it joins by itself, saves the mesh and starts the
//! daemon in the background, as Go's `pen/internal/cli/join.go`. A Rust relay and Rust nodes on scratch homes; no Go program
//! runs. `GOAT2_PEN_HOME` is set (or --no-service given), so no test reaches this machine's service manager.
#![cfg(unix)]

mod g2_support;

use std::io::{BufRead as _, BufReader};
use std::process::{Child, Command, Stdio};

use g2_support::*;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;

/// `goat2-pen-rust relay serve` on a free loopback port, killed and reaped on drop.
struct RustRelay {
    child: Child,
    url: String,
    _dir: tempfile::TempDir,
}

impl RustRelay {
    fn start() -> RustRelay {
        let dir = tempfile::tempdir().unwrap();
        let child = Command::new(rust())
            .env_clear()
            .env("HOME", dir.path())
            .args(["relay", "serve", "--plain", "--listen", "127.0.0.1:0"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // owned (and reaped on drop) before anything below can panic
        let mut relay = RustRelay {
            child,
            url: String::new(),
            _dir: dir,
        };
        let stdout = relay.child.stdout.take().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(stdout).read_line(&mut line);
            let _ = tx.send(line);
        });
        let line = rx.recv_timeout(WAIT).expect("the relay listens in time");
        let addr = line
            .strip_prefix("goat2-pen relay listening on ")
            .and_then(|s| s.split_whitespace().next())
            .unwrap_or_else(|| panic!("unexpected relay line {line:?}"));
        relay.url = format!("http://{addr}");
        relay
    }
}

impl Drop for RustRelay {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Stops the daemon a verb started in the background on this node's home.
struct Down<'a>(&'a Node);

impl Drop for Down<'_> {
    fn drop(&mut self) {
        let _ = self.0.cmd(self.0.imp).arg("down").output();
    }
}

fn home(n: &Node) -> Home {
    Home::open_dir_with(ChannelTag::Release, &n.pen(), Some(n.path())).unwrap()
}

#[test]
fn join_without_a_daemon_joins_and_starts_it() {
    let relay = RustRelay::start();
    let mut a = Node::new(Impl::Rust, "nodea");
    a.up(&["--relay", &relay.url]);
    let b = Node::new(Impl::Rust, "nodeb");
    // a node that left its mesh starts again with a join
    home(&b).write_atomic("left", b"", 0o600).unwrap();
    home(&b)
        .update_config(|c| {
            c.name = "before".into();
            c.download_relay = "https://dl.example".into();
        })
        .unwrap();

    let out = b.cli(&["join", "--name", "nodeb", &a.invite()]);
    let _down = Down(&b);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
    let shown = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        shown.contains("nodea") && shown.contains("nodeb"),
        "{shown}"
    );
    assert!(
        !shown.contains("fingerprint "),
        "up's own status is not printed: {shown}"
    );

    // the daemon answers, in the inviter's mesh, on the token's relay
    let mut ids = vec![a.node_id(), b.node_id()];
    ids.sort();
    let vb = b.wait_ls("both members", |v| member_ids(v) == ids);
    let va = a.wait_ls("b admitted", |v| member_ids(v) == ids);
    assert_eq!(va["meshId"], vb["meshId"]);
    b.wait_status("the uplink", |s| s["uplink"] == "up" && s["impl"] == "rust");
    let cfg = home(&b).load_config().unwrap();
    assert_eq!(cfg.name, "nodeb");
    assert_eq!(cfg.relay_list(), vec![relay.url.clone()]);
    assert_eq!(
        cfg.download_relay, "https://dl.example",
        "relay download's choice stays"
    );
    assert!(!b.pen().join("left").exists() && !b.pen().join("offers.json").exists());

    // a second join goes to the running daemon, which is in a mesh already
    let again = b.cli(&["join", "--no-service", &a.invite()]);
    assert_eq!(again.status.code(), Some(1), "{}", text(&again));
    assert!(
        text(&again)
            .contains("this node is already in a mesh with 2 members; goat2-pen leave first"),
        "{}",
        text(&again)
    );
    // and so is one with the daemon stopped, which starts nothing
    assert!(b.cli(&["down"]).status.success());
    let offline = b.cli(&["join", "--no-service", &a.invite()]);
    assert_eq!(offline.status.code(), Some(1), "{}", text(&offline));
    assert!(
        String::from_utf8_lossy(&offline.stderr)
            .contains("pen: this node is already in a mesh with 2 members; goat2-pen leave first"),
        "{}",
        text(&offline)
    );
    assert!(std::os::unix::net::UnixStream::connect(b.sock()).is_err());
}

#[test]
fn a_join_that_fails_starts_no_daemon() {
    let relay = RustRelay::start();
    let mut a = Node::new(Impl::Rust, "nodea");
    a.up(&["--relay", &relay.url]);
    let token = a.invite();
    let b = Node::new(Impl::Rust, "nodeb");
    let first = b.cli(&["join", "--no-service", &token]);
    let _down = Down(&b);
    assert_eq!(first.status.code(), Some(0), "{}", text(&first));
    // the invite is used, so another machine gets nothing with it
    let c = Node::new(Impl::Rust, "nodec");
    let used = c.cli(&["join", "--no-service", &token]);
    assert_eq!(
        (
            used.status.code(),
            String::from_utf8_lossy(&used.stderr).as_ref()
        ),
        (
            Some(1),
            "pen: the invite is unknown, expired or already used (4401)\n"
        )
    );
    assert!(!c.sock().exists() && !c.pen().join("mesh.json").exists());
}

/// A start that would be refused is refused before the join, so the one-time invite is not spent on it: here a service of
/// another program is installed for the node and --no-service keeps it from being replaced.
#[test]
fn a_join_whose_daemon_may_not_start_spends_no_invite() {
    let relay = RustRelay::start();
    let mut a = Node::new(Impl::Rust, "nodea");
    a.up(&["--relay", &relay.url]);
    let token = a.invite();
    let mut b = Node::new(Impl::Rust, "nodeb");
    let default = b.path().join(".goat2").join("pen");
    b.set_env("GOAT2_PEN_HOME", default.to_str().unwrap());
    let go = "/Users/u/.local/bin/goat2-pen";
    let (file, definition) = if cfg!(target_os = "macos") {
        (
            "Library/LaunchAgents/si.goat.goat2.pen.plist",
            format!(
                "<plist><dict><key>ProgramArguments</key><array><string>{go}</string></array></dict></plist>"
            ),
        )
    } else {
        (
            ".config/systemd/user/goat2-pen.service",
            format!("[Service]\nExecStart=\"{go}\" up --foreground --service\n"),
        )
    };
    let file = b.path().join(file);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, &definition).unwrap();
    let refused = b.cli(&["join", "--no-service", &token]);
    assert_eq!(refused.status.code(), Some(1), "{}", text(&refused));
    assert!(
        text(&refused).contains("without --no-service to replace it"),
        "{}",
        text(&refused)
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), definition);
    for name in ["identity.json", "mesh.json", "config.json"] {
        assert!(!default.join(name).exists(), "{name} was written");
    }
    // the same invite still admits a machine
    let c = Node::new(Impl::Rust, "nodec");
    let out = c.cli(&["join", "--no-service", &token]);
    let _down = Down(&c);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
}
