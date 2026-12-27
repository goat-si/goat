//! Host key publication, known_hosts and ssh config answers recorded from Go `pen/` at `2b747c0bf5`.
#![cfg(unix)]

mod common;
#[path = "p2i_support.rs"]
mod p2i_support;

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use common::*;
use goat2_pen_node::dashboard::{DashboardLane, DashboardOptions, SshEnv};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;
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
    let root_user = unsafe { libc::getuid() } == 0;
    check_host_keys(0o000, root_user).await;
    if !root_user {
        check_host_keys(0o644, true).await;
    }
}

async fn check_host_keys(rsa_permissions: u32, both_readable: bool) {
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
        std::fs::Permissions::from_mode(rsa_permissions),
    )
    .unwrap();
    let glob = format!("{}/ssh_host_*_key.pub", keys.path().display());

    let recordings: Value =
        serde_json::from_str(include_str!("go_recorded/p2i_hostkeys.json")).unwrap();
    let recording = if both_readable {
        &recordings["readable"]
    } else {
        &recordings["unreadable"]
    };
    let r = tempfile::Builder::new()
        .prefix("p2i-hr-")
        .tempdir_in("/tmp")
        .unwrap();
    restore_home(&r.path().join("pen"), &recording["home"]);
    std::fs::create_dir_all(r.path().join("ssh/goat2-pen")).unwrap();
    std::fs::write(r.path().join("ssh/goat2-pen/config"), "# old\n").unwrap();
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
        exe: "/test-bin/goat2-pen".to_owned(),
    });
    let lane = DashboardLane::new(opts);
    let rust = start(&s, s.options(), &[&lane]).await;
    assert_eq!(lane.ssh_user().as_deref(), Some("ubuntu"));

    until(|| has_keys(&ls(&goat2_pen_node::control::status::ls_line(&rust.core)))).await;
    let rl = ls(&goat2_pen_node::control::status::ls_line(&rust.core));
    for k in ["hostKeys", "user", "name", "nodeId"] {
        assert_eq!(rl["members"][0][k], recording[k], "{k}");
    }
    assert_eq!(rl["members"][0]["user"], "ubuntu");
    let error = rl["hostKeysError"]
        .as_str()
        .map(|s| s.replace(keys.path().to_str().unwrap(), "KEYS"));
    assert_eq!(serde_json::json!(error), recording["hostKeysError"]);
    if !both_readable {
        let e = error.as_deref().unwrap();
        assert!(
            e.starts_with("cannot read ") && e.contains("(permission denied)"),
            "{e}"
        );
    }

    let kh =
        |root: &Path| std::fs::read_to_string(root.join("ssh/known_hosts")).unwrap_or_default();
    until(|| !kh(s.dir.path()).is_empty()).await;
    let actual = kh(s.dir.path());
    assert_eq!(actual, recording["knownHosts"]);
    let node = rust.core.keys().node_id.clone();
    let ed = format!("goat2-pen-hk,goat2-pen-{node} ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIHk\n");
    if both_readable {
        assert!(actual.contains(&ed), "{actual}");
    } else {
        assert_eq!(actual, ed);
    }
    let cfg = || {
        std::fs::read_to_string(s.dir.path().join("ssh/goat2-pen/config"))
            .unwrap_or_default()
            .replace(s.dir.path().to_str().unwrap(), "ROOT")
            .replace("/test-bin/goat2-pen", "EXE")
    };
    until(|| cfg().contains("User ubuntu")).await;
    assert_eq!(cfg(), recording["config"]);
    let mode = std::fs::metadata(ssh.join("known_hosts"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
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
