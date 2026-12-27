//! Go versus Rust for host keys: one founded home copied to two folders, a Go daemon on one and a Rust node with the
//! dashboard lane on the other, both reading the same sshd key folder (one key readable, one not) and publishing the
//! ssh login `ubuntu`. Each signs a `hostkeys` record; `ls` then shows the same keys, login and `hostKeysError`, the
//! `known_hosts` files are byte-equal, and the ssh config each found in place is rewritten to the same text (homes
//! masked). Every folder is scratch; nothing touches the user's `~/.ssh` or `/etc/ssh`.
#![cfg(unix)]

mod common;
#[path = "p2i_support.rs"]
mod p2i_support;

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use common::*;
use goat2_pen_node::dashboard::{DashboardLane, DashboardOptions, SshEnv};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::record;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;
use goat2_pen_store::config::Config;
use goat2_pen_store::mesh_file::MeshFile;
use p2i_support::*;
use serde_json::Value;

fn ls(line: &[u8]) -> Value {
    serde_json::from_slice(line).unwrap()
}

fn has_keys(v: &Value) -> bool {
    v["members"][0]["hostKeys"]
        .as_array()
        .is_some_and(|k| !k.is_empty())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_keys_and_known_hosts_match_go() {
    // SAFETY: getuid has no preconditions.
    let read_both = std::env::var_os("PEN_GO_RECORD_READABLE").is_some();
    let root_user = unsafe { libc::getuid() } == 0 || read_both;
    let keys = tempfile::Builder::new()
        .prefix("p2i-keys-")
        .tempdir_in("/tmp")
        .unwrap();
    std::fs::write(
        keys.path().join("ssh_host_ed25519_key.pub"),
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIHk host\n",
    )
    .unwrap();
    std::fs::write(
        keys.path().join("ssh_host_rsa_key.pub"),
        "ssh-rsa AAAAB3NzaC1yc2E host\n",
    )
    .unwrap();
    std::fs::set_permissions(
        keys.path().join("ssh_host_rsa_key.pub"),
        std::fs::Permissions::from_mode(if read_both { 0o644 } else { 0o000 }),
    )
    .unwrap();
    let glob = format!("{}/ssh_host_*_key.pub", keys.path().display());

    let g = tempfile::Builder::new()
        .prefix("p2i-hg-")
        .tempdir_in("/tmp")
        .unwrap();
    let r = tempfile::Builder::new()
        .prefix("p2i-hr-")
        .tempdir_in("/tmp")
        .unwrap();
    let home =
        Home::open_dir_with(ChannelTag::Release, &g.path().join("pen"), Some(g.path())).unwrap();
    let suite = if root_user {
        "p2i_hostkeys_root"
    } else {
        "p2i_hostkeys"
    };
    if let Some(seed) = previous_recording(suite) {
        restore_home(&g.path().join("pen"), &seed["home"]);
    } else {
        let (id, _) = home.ensure_identity().unwrap();
        let mut c = Config {
            name: "hk".into(),
            ..Config::default()
        };
        c.set_relays(&["https://relay.example".to_owned()]);
        home.save_config(&c).unwrap();
        MeshFile::found(&home, record::EPOCH_SHARED, &id, "hk", 1_700_000_000_000).unwrap();
    }
    let before = capture_home(&g.path().join("pen"));
    std::fs::create_dir_all(r.path().join("pen")).unwrap();
    for f in ["channel", "identity.json", "config.json", "mesh.json"] {
        std::fs::copy(g.path().join("pen").join(f), r.path().join("pen").join(f)).unwrap();
    }
    for root in [g.path(), r.path()] {
        std::fs::create_dir_all(root.join("ssh/goat2-pen")).unwrap();
        std::fs::write(root.join("ssh/goat2-pen/config"), "# old\n").unwrap();
    }

    let _go = GoDaemon::start(
        g.path(),
        &[],
        &[
            ("GOAT2_PEN_HOSTKEYS", glob.clone()),
            ("GOAT2_PEN_SSH_USER", "ubuntu".into()),
        ],
    );
    let rhome =
        Home::open_dir_with(ChannelTag::Release, &r.path().join("pen"), Some(r.path())).unwrap();
    let rid: PenIdentity = rhome.load_identity().unwrap().unwrap();
    let s = Scratch {
        dir: r,
        home: rhome,
        id: rid,
    };
    let ssh = s.dir.path().join("ssh");
    let mut opts = DashboardOptions::new();
    opts.host_key_glob = glob;
    opts.ssh_user = "ubuntu".into();
    opts.known_hosts = Some(ssh.join("known_hosts"));
    opts.ssh_config = Some(SshEnv {
        channel: ChannelTag::Release,
        dir: ssh.to_str().unwrap().to_owned(),
        known_hosts: ssh.join("known_hosts").to_str().unwrap().to_owned(),
        home_env: s.dir.path().join("pen").to_str().unwrap().to_owned(),
        exe: go_pen().to_str().unwrap().to_owned(),
    });
    let lane = DashboardLane::new(opts);
    let rust = start(&s, s.options(), &[&lane]).await;
    assert_eq!(lane.ssh_user().as_deref(), Some("ubuntu"));

    let gsock = g.path().join("pen/control.sock");
    until(|| has_keys(&ls(&ask_go(&gsock, b"{\"op\":\"ls\"}\n")))).await;
    until(|| has_keys(&ls(&goat2_pen_node::control::status::ls_line(&rust.core)))).await;
    let (gl, rl) = (
        ls(&ask_go(&gsock, b"{\"op\":\"ls\"}\n")),
        ls(&goat2_pen_node::control::status::ls_line(&rust.core)),
    );
    for k in ["hostKeys", "user", "name", "nodeId"] {
        assert_eq!(rl["members"][0][k], gl["members"][0][k], "{k}");
    }
    assert_eq!(rl["members"][0]["user"], "ubuntu");
    assert_eq!(rl["hostKeysError"], gl["hostKeysError"]);
    if !root_user {
        let e = gl["hostKeysError"].as_str().unwrap();
        assert!(
            e.starts_with("cannot read ") && e.contains("(permission denied)"),
            "{e}"
        );
    }

    let kh =
        |root: &Path| std::fs::read_to_string(root.join("ssh/known_hosts")).unwrap_or_default();
    until(|| !kh(g.path()).is_empty() && !kh(s.dir.path()).is_empty()).await;
    assert_eq!(kh(s.dir.path()), kh(g.path()));
    let node = rust.core.keys().node_id.clone();
    let ed = format!("goat2-pen-hk,goat2-pen-{node} ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIHk\n");
    if root_user {
        // root reads the 000 key too
        assert!(kh(g.path()).contains(&ed), "{}", kh(g.path()));
    } else {
        assert_eq!(kh(g.path()), ed);
    }

    let cfg = |root: &Path| {
        std::fs::read_to_string(root.join("ssh/goat2-pen/config"))
            .unwrap_or_default()
            .replace(root.to_str().unwrap(), "ROOT")
    };
    until(|| cfg(g.path()).contains("User ubuntu") && cfg(s.dir.path()).contains("User ubuntu"))
        .await;
    assert_eq!(cfg(s.dir.path()), cfg(g.path()));
    let mode = std::fs::metadata(ssh.join("known_hosts"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    let expected = |key| gl["members"][0][key].clone();
    let mask = |s: String| {
        s.replace(go_pen().to_str().unwrap(), "EXE")
            .replace(keys.path().to_str().unwrap(), "KEYS")
    };
    save_recording(
        suite,
        &serde_json::json!({"home": before,
        "hostKeys": expected("hostKeys"), "user": expected("user"), "name": expected("name"),
        "nodeId": expected("nodeId"), "hostKeysError": gl["hostKeysError"].as_str().map(|s| mask(s.to_owned())),
        "knownHosts": kh(g.path()), "config": mask(cfg(g.path()))}),
    );
    rust.core.stop(goat2_pen_node::StopReason::Signal);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invalid_ssh_user_refuses_the_start_and_none_publishes_none() {
    let s = scratch(&[]);
    let mut opts = DashboardOptions::new();
    opts.ssh_user = "Bad User".into();
    let mut d = goat2_pen_node::Daemon::new(s.options()).unwrap();
    assert_eq!(
        d.install(&DashboardLane::new(opts)),
        Err("invalid ssh user \"Bad User\"".into())
    );
    let lane = DashboardLane::new(DashboardOptions::new());
    let r = start(&s, s.options(), &[&lane]).await;
    assert_eq!(lane.ssh_user().as_deref(), Some(""));
    // host keys "none": no record is signed and nothing is written outside the home
    assert!(
        r.core
            .view()
            .members
            .values()
            .all(|m| m.host_keys.is_none())
    );
    r.core.stop(goat2_pen_node::StopReason::Signal);
}

/// `GOAT2_PEN_SSH_DIR=<a>/link/..` with `link` a symlink elsewhere: the daemon's `known_hosts` is `<a>/known_hosts`,
/// the file the ssh config's `UserKnownHostsFile` names (both joined lexically, as Go's `filepath.Join`), and a file
/// beside the symlink's target is never replaced.
#[test]
fn known_hosts_follow_the_ssh_dir_lexically_as_the_config_does() {
    let tmp = tempfile::Builder::new()
        .prefix("p2i-khl-")
        .tempdir_in("/tmp")
        .unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let (a, b) = (root.join("a"), root.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(b.join("sub")).unwrap();
    std::os::unix::fs::symlink(b.join("sub"), a.join("link")).unwrap();
    std::fs::write(b.join("known_hosts"), "precious\n").unwrap();
    let ssh_dir = format!("{}/link/..", a.display());
    let path = goat2_pen_node::dashboard::hostkeys::known_hosts_in(
        Some(ssh_dir.clone().into()),
        ChannelTag::Release,
    )
    .unwrap();
    assert_eq!(path, a.join("known_hosts"));
    let var =
        |k: &str| (k == "GOAT2_PEN_SSH_DIR").then(|| std::ffi::OsString::from(ssh_dir.clone()));
    let env = SshEnv::paths_from(ChannelTag::Release, &var, Some(root.clone())).unwrap();
    assert_eq!(
        env.known_hosts,
        path.to_str().unwrap(),
        "the daemon writes the file the config names"
    );
    goat2_pen_node::dashboard::hostkeys::write_known_hosts(&path, "goat2-pen-x,goat2-pen-y k\n")
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(b.join("known_hosts")).unwrap(),
        "precious\n"
    );
    assert_eq!(
        std::fs::read_to_string(a.join("known_hosts")).unwrap(),
        "goat2-pen-x,goat2-pen-y k\n"
    );
}
