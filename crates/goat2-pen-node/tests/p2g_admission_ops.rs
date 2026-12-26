//! Go versus Rust for the admission ops on a node whose mesh is not bound (the state D7a lets the Rust node serve): one
//! home founded by the Go oracle (built from this checkout's `pen/`) and a copy served by a Rust node in this process
//! with the membership and account lanes; the same op lines on both, answers compared byte for byte (pids masked):
//! `pending`, `account.pending`, `approve`, `account.approve`, `deny`, `account.deny`, `account.qr.inspect`,
//! `account.qr.approve`, `login-bind` (refusals), `account-unbind` from a remote caller, and the first line of
//! `pending.watch` / `account.pending.watch`.
//!
//! The Go daemon is a child with a scratch `HOME` and a cleared environment, started with a ready pipe (fd 3) whose
//! `ready` line is awaited before any deadline (AGENTS.md fake-child rule), and killed by its guard if a test fails.
#![cfg(unix)]

mod common;

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use common::*;
use goat2_pen_node::account::{AccountLane, AccountOptions};
use goat2_pen_node::membership::{MembershipLane, MembershipOptions};
use goat2_pen_node::runtime::Daemon;
use goat2_pen_node::runtime::ports::{LinkDriver, RelayPlan};
use goat2_pen_node::{Core, Install, Lane};
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;

const READY_WAIT: Duration = Duration::from_secs(60);
const RELAY: &str = "https://relay.example";

struct NoLinks;
impl LinkDriver for NoLinks {
    fn start(&self, _: &Arc<Core>, _: &RelayPlan) {}
    fn stop(&self, _: &Arc<Core>, _: &str) {}
}
impl Lane for NoLinks {
    fn name(&self) -> &'static str {
        "nolinks"
    }
    fn install(&self, at: &mut Install<'_>) -> Result<(), String> {
        at.links(Arc::new(NoLinks))
    }
}

fn go() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("pen-oracle-p2g/goat2-pen");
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
}

/// A Go daemon child, killed and reaped on drop through its kept `Child` handle (never by pid).
struct GoDaemon {
    child: std::process::Child,
}

impl Drop for GoDaemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl GoDaemon {
    fn start(bin: &Path, root: &Path, args: &[&str]) -> GoDaemon {
        let mut fds = [0i32; 2];
        // SAFETY: fds holds two descriptors for pipe to fill.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let (r, w) = (fds[0], fds[1]);
        for fd in fds {
            // SAFETY: fd is a descriptor this function owns.
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        }
        let mut cmd = Command::new(bin);
        cmd.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", root)
            .env("GOAT2_PEN_HOME", root.join("pen"))
            .env("GOAT2_PEN_HOSTKEYS", "none")
            .env("GOAT2_PEN_SSH_USER", "none")
            .env("GOAT2_PEN_SSH_DIR", root.join("ssh"))
            .env("GOAT2_PEN_RELAY_RECOVERY", "off")
            .env("GOAT2_PEN_DIRECT", "off")
            .env("GOAT2_PEN_READY_FD", "3")
            .args(["up", "--foreground"])
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: only async-signal-safe calls between fork and exec: the write end becomes fd 3.
        unsafe {
            cmd.pre_exec(move || {
                if libc::dup2(w, 3) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = cmd.spawn().unwrap();
        // SAFETY: the parent's copies: w closed so EOF comes when the child is gone; r owned by the File.
        unsafe { libc::close(w) };
        let ready = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(r) };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = BufReader::new(ready).read_line(&mut s);
            let _ = tx.send(s);
        });
        let d = GoDaemon { child };
        assert_eq!(rx.recv_timeout(READY_WAIT).unwrap(), "ready\n");
        d
    }
}

fn ask_go(sock: &Path, line: &[u8]) -> Vec<u8> {
    let mut s = UnixStream::connect(sock).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    s.write_all(line).unwrap();
    let mut out = Vec::new();
    BufReader::new(s).read_until(b'\n', &mut out).unwrap();
    out
}

fn mask(b: &[u8], key: &str) -> String {
    let pat = format!("\"{key}\":");
    let (mut out, mut rest) = (Vec::new(), b);
    while let Some(i) = rest.windows(pat.len()).position(|w| w == pat.as_bytes()) {
        out.extend_from_slice(&rest[..i + pat.len()]);
        rest = &rest[i + pat.len()..];
        let n = rest.iter().take_while(|c| c.is_ascii_digit()).count();
        out.push(b'0');
        rest = &rest[n..];
    }
    out.extend_from_slice(rest);
    String::from_utf8(out).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn admission_ops_answer_as_go_does_on_an_unbound_mesh() {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let bin = go();
    let g = tempfile::Builder::new()
        .prefix("p2g-go-")
        .tempdir_in("/tmp")
        .unwrap();
    let r = tempfile::Builder::new()
        .prefix("p2g-rs-")
        .tempdir_in("/tmp")
        .unwrap();
    let recording = std::env::var_os("PEN_GO_RECORD").is_some();
    if recording {
        let seed: serde_json::Value =
            serde_json::from_str(include_str!("go_recorded/p2b_membership.json")).unwrap();
        std::fs::create_dir_all(g.path().join("pen")).unwrap();
        std::fs::set_permissions(g.path().join("pen"), std::fs::Permissions::from_mode(0o700))
            .unwrap();
        for (name, contents) in seed["home"].as_object().unwrap() {
            let path = g.path().join("pen").join(name);
            std::fs::write(&path, contents.as_str().unwrap()).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
    let args: &[&str] = if recording {
        &["--name", "t3node", "--relay", RELAY]
    } else {
        &["--name", "t3node", "--relay", RELAY, "--owner", "T3 Owner"]
    };
    let _godaemon = GoDaemon::start(&bin, g.path(), args);
    std::fs::create_dir_all(r.path().join("pen")).unwrap();
    let mut recorded_home = serde_json::Map::new();
    for f in ["channel", "identity.json", "config.json", "mesh.json"] {
        std::fs::copy(g.path().join("pen").join(f), r.path().join("pen").join(f)).unwrap();
        if recording {
            recorded_home.insert(
                f.to_owned(),
                std::fs::read_to_string(g.path().join("pen").join(f))
                    .unwrap()
                    .into(),
            );
        }
    }
    let home =
        Home::open_dir_with(ChannelTag::Release, &r.path().join("pen"), Some(r.path())).unwrap();
    let id = home.load_identity().unwrap().unwrap();
    let s = Scratch { dir: r, home, id };
    // the lanes, with the account lane's membership handle set between the two installs
    let membership = MembershipLane::new(MembershipOptions::default());
    let account = AccountLane::new(AccountOptions::default());
    let mut opts = s.options();
    let (tx, rx) = tokio::sync::oneshot::channel();
    opts.ready = Some(Box::new(move || {
        let _ = tx.send(());
    }));
    let mut d = Daemon::new(opts).unwrap();
    d.install(&membership).unwrap();
    d.install(&NoLinks).unwrap();
    account
        .hooks()
        .set_membership(membership.node().unwrap())
        .unwrap();
    d.install(&account).unwrap();
    let task = tokio::spawn(async move {
        d.run(std::future::pending())
            .await
            .map_err(|e| e.to_string())
    });
    tokio::time::timeout(WAIT, rx).await.unwrap().unwrap();
    let (gsock, rsock) = (g.path().join("pen/control.sock"), s.sock());
    let sig86 = "A".repeat(86);
    let lines: Vec<String> = vec![
        r#"{"op":"pending"}"#.into(),
        r#"{"op":"account.pending"}"#.into(),
        r#"{"op":"approve"}"#.into(),
        r#"{"op":"approve","subject":"abcdefgh"}"#.into(),
        r#"{"op":"account.approve","id":"ABCD EF01"}"#.into(),
        r#"{"op":"deny","subject":"x\"y"}"#.into(),
        r#"{"op":"deny","id":"abcdefgh"}"#.into(),
        r#"{"op":"account.deny","id":"abcdefgh"}"#.into(),
        r#"{"op":"account.qr.inspect"}"#.into(),
        r#"{"op":"account.qr.inspect","requestId":"r","joinChallenge":"c","newDevicePubKeyHash":"h"}"#.into(),
        r#"{"op":"account.qr.approve"}"#.into(),
        r#"{"op":"account.qr.approve","requestId":"r","joinChallenge":"c","verifyCode":"1","approverPhoneId":"p","approvedAtMs":1,"signature":"short"}"#.into(),
        format!(r#"{{"op":"account.qr.approve","requestId":"r","joinChallenge":"c","verifyCode":"1","approverPhoneId":"p","approvedAtMs":1,"signature":"{}"}}"#, "*".repeat(86)),
        format!(r#"{{"op":"account.qr.approve","requestId":"r","joinChallenge":"c","verifyCode":"1","approverPhoneId":"p","approvedAtMs":1,"signature":"{sig86}"}}"#),
        r#"{"op":"login-bind"}"#.into(),
        r#"{"op":"login-bind","caller":"remote"}"#.into(),
        r#"{"op":"account-unbind","caller":"remote"}"#.into(),
        r#"{"op":"pending.watch"}"#.into(),
        r#"{"op":"account.pending.watch"}"#.into(),
    ];
    let mut answers = Vec::new();
    let mut normalized = Vec::new();
    for line in &lines {
        let line = format!("{line}\n");
        let (go, rs) = (
            ask_go(&gsock, line.as_bytes()),
            call_verified(&rsock, line.as_bytes()).await,
        );
        assert_eq!(mask(&rs, "pid"), mask(&go, "pid"), "{line}");
        normalized.push(mask(&go, "pid"));
        answers.push(String::from_utf8(go).unwrap());
    }
    // what was compared: real answers
    assert_eq!(answers[0], "{\"pending\":null}\n");
    assert_eq!(answers[1], "{\"requests\":[]}\n");
    assert_eq!(
        answers[2],
        "{\"error\":\"give the request id (8 characters) or the full fingerprint (40)\"}\n"
    );
    assert_eq!(
        answers[9],
        "{\"error\":\"this mesh is not bound to an account\"}\n"
    );
    assert_eq!(
        answers[13],
        "{\"error\":\"qr_approval_timestamp_skew: approvedAtMs outside +/-60s window\"}\n"
    );
    assert_eq!(answers[14], "{\"error\":\"login-bind needs an account\"}\n");
    assert_eq!(answers[15], "{\"error\":\"remote_self_lockout_blocked\"}\n");
    assert_eq!(answers[17], "{\"requests\":[],\"t\":\"account-pending\"}\n");
    if recording {
        let result =
            serde_json::json!({"home": recorded_home, "lines": lines, "answers": normalized});
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/go_recorded/p2g_admission_ops.json");
        std::fs::write(path, serde_json::to_vec_pretty(&result).unwrap()).unwrap();
    }
    drop(task);
}
