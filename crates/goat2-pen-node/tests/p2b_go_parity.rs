//! Go versus Rust for the membership ops: one home founded by the Go oracle (built from this checkout's `pen/`) and
//! a copy of it served by a Rust node in this process with the membership lane; the same op lines on both, answers
//! compared byte for byte after masking pids and times (and the invite token, which is random): `name`, `owner`,
//! `revoke`, `push`, `adopt`, `join`, `lock off`, `invite` and `leave`, errors included. The Rust-only difference
//! allowed is none: these answers carry no `impl`.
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
use goat2_pen_node::membership::{MembershipLane, MembershipOptions};
use goat2_pen_node::runtime::ports::{LinkDriver, RelayPlan};
use goat2_pen_node::{Core, Install, Lane, StopReason};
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
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("pen-oracle-p2b/goat2-pen");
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

/// A Go daemon child, killed on drop unless it ended.
struct GoDaemon {
    pid: i32,
    exit: std::sync::mpsc::Receiver<Option<i32>>,
    ended: bool,
}

impl Drop for GoDaemon {
    fn drop(&mut self) {
        if !self.ended {
            // SAFETY: a signal to this test's own child, which the reaper thread has not reported reaped.
            unsafe { libc::kill(self.pid, libc::SIGKILL) };
            let _ = self.exit.recv_timeout(READY_WAIT);
        }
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
        let mut child = cmd.spawn().unwrap();
        // SAFETY: the parent's copies: w closed so EOF comes when the child is gone; r owned by the File.
        unsafe { libc::close(w) };
        let ready = unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(r) };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = BufReader::new(ready).read_line(&mut s);
            let _ = tx.send(s);
        });
        let pid = i32::try_from(child.id()).unwrap();
        let (etx, exit) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = etx.send(child.wait().ok().and_then(|s| s.code()));
        });
        let d = GoDaemon {
            pid,
            exit,
            ended: false,
        };
        assert_eq!(rx.recv_timeout(READY_WAIT).unwrap(), "ready\n");
        d
    }
}

/// One request line on a fresh connection to Go; its answer line.
fn ask_go(sock: &Path, line: &[u8]) -> Vec<u8> {
    let mut s = UnixStream::connect(sock).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    s.write_all(line).unwrap();
    let mut out = Vec::new();
    BufReader::new(s).read_until(b'\n', &mut out).unwrap();
    out
}

/// Replaces the digits after each `"<key>":` with 0.
fn mask(b: &[u8], key: &str) -> Vec<u8> {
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
    out
}

fn norm(b: &[u8]) -> String {
    let b = mask(&mask(&mask(b, "pid"), "updatedAt"), "expiresAt");
    String::from_utf8(b).unwrap()
}

/// An invite answer with its (random) token replaced everywhere.
fn norm_invite(b: &[u8]) -> String {
    let v: serde_json::Value = serde_json::from_slice(b).unwrap();
    let tok = v["token"].as_str().unwrap();
    assert!(tok.starts_with("goat2pen1_"), "{tok}");
    norm(b).replace(tok, "TOKEN")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn membership_ops_answer_as_go_does() {
    let bin = go();
    let g = tempfile::Builder::new()
        .prefix("p2b-go-")
        .tempdir_in("/tmp")
        .unwrap();
    let r = tempfile::Builder::new()
        .prefix("p2b-rs-")
        .tempdir_in("/tmp")
        .unwrap();
    let record_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/go_recorded/p2b_membership.json");
    let recording = std::env::var_os("PEN_GO_RECORD").is_some();
    let replay_home = recording && record_path.exists();
    if replay_home {
        let previous: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&record_path).unwrap()).unwrap();
        std::fs::create_dir_all(g.path().join("pen")).unwrap();
        std::fs::set_permissions(g.path().join("pen"), std::fs::Permissions::from_mode(0o700))
            .unwrap();
        for (name, contents) in previous["home"].as_object().unwrap() {
            let path = g.path().join("pen").join(name);
            std::fs::write(&path, contents.as_str().unwrap()).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
    let args: &[&str] = if replay_home {
        &["--name", "t3node", "--relay", RELAY]
    } else {
        &["--name", "t3node", "--relay", RELAY, "--owner", "T3 Owner"]
    };
    let mut godaemon = GoDaemon::start(&bin, g.path(), args);
    // the Rust node serves a copy of the node Go just founded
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
    let lane = MembershipLane::new(MembershipOptions::default());
    let rust = start(&s, s.options(), &[&lane, &NoLinks]).await;
    let (gsock, rsock) = (g.path().join("pen/control.sock"), s.sock());
    let lines: &[&[u8]] = &[
        b"{\"op\":\"name\",\"name\":\"Bad Name\"}\n",
        b"{\"op\":\"name\",\"name\":\"t3node\"}\n",
        b"{\"op\":\"name\",\"name\":\"t3renamed\"}\n",
        b"{\"op\":\"owner\",\"ownerName\":\"\"}\n",
        b"{\"op\":\"owner\",\"ownerName\":\"T3 Owner\"}\n",
        b"{\"op\":\"owner\",\"ownerName\":\"New Owner\"}\n",
        b"{\"op\":\"revoke\",\"subject\":\"nope\"}\n",
        b"{\"op\":\"revoke\",\"subject\":\"nope\",\"compromised\":true}\n",
        b"{\"op\":\"push\"}\n",
        b"{\"op\":\"adopt\"}\n",
        b"{\"op\":\"join\",\"token\":\"garbage\"}\n",
        b"{\"op\":\"join\",\"token\":\"goat2pen1_AAAA\"}\n",
        b"{\"op\":\"lock\"}\n",
        b"{\"op\":\"lock\"}\n",
        b"{\"op\":\"reconnect\"}\n",
    ];
    let mut answers = Vec::new();
    let mut recorded_answers = Vec::new();
    let mut recorded_lines = Vec::new();
    for line in lines {
        let (go, rs) = (ask_go(&gsock, line), call_verified(&rsock, line).await);
        assert_eq!(norm(&rs), norm(&go), "{}", String::from_utf8_lossy(line));
        recorded_answers.push(norm(&go));
        recorded_lines.push(String::from_utf8(line.to_vec()).unwrap());
        answers.push(String::from_utf8(go).unwrap());
    }
    // what was compared: real answers, errors and successes both
    assert_eq!(
        answers[0],
        "{\"error\":\"invalid name \\\"Bad Name\\\"\"}\n"
    );
    assert!(
        answers[2].contains("\"name\":\"t3renamed\""),
        "{}",
        answers[2]
    );
    assert!(
        answers[5].contains("\"owner\":{\"ownerName\":\"New Owner\""),
        "{}",
        answers[5]
    );
    assert_eq!(answers[8], "{\"results\":null}\n");
    assert_eq!(answers[12], "{\"locked\":false,\"results\":null}\n");
    assert!(answers[14].starts_with("{\"nodeId\":"), "{}", answers[14]);
    // a revoke of this node itself
    let me = rust.core.keys().sign_pub.clone();
    let line = format!("{{\"op\":\"revoke\",\"subject\":\"{me}\"}}\n");
    let (go, rs) = (
        ask_go(&gsock, line.as_bytes()),
        call_verified(&rsock, line.as_bytes()).await,
    );
    assert_eq!(norm(&rs), norm(&go));
    recorded_answers.push(norm(&go));
    recorded_lines.push(line.clone());
    // invites: the same answer but for the token
    let line = b"{\"op\":\"invite\",\"ttlMs\":60000}\n";
    let (go, rs) = (ask_go(&gsock, line), call_verified(&rsock, line).await);
    assert_eq!(norm_invite(&rs), norm_invite(&go));
    recorded_answers.push(norm_invite(&go));
    recorded_lines.push(String::from_utf8(line.to_vec()).unwrap());
    // leave: the same answer, the same files gone, the left marker, and both daemons end
    let line = b"{\"op\":\"leave\"}\n";
    let (go, rs) = (ask_go(&gsock, line), call_verified(&rsock, line).await);
    assert_eq!(rs, go);
    recorded_answers.push(norm(&go));
    recorded_lines.push(String::from_utf8(line.to_vec()).unwrap());
    let go_exit = godaemon.exit.recv_timeout(READY_WAIT).unwrap();
    assert_eq!(go_exit, Some(0));
    godaemon.ended = true;
    let reason = tokio::time::timeout(WAIT, rust.task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(reason, StopReason::Left);
    let listing = |root: &Path| {
        let mut v: Vec<String> = std::fs::read_dir(root.join("pen"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| {
                !matches!(
                    n.as_str(),
                    "daemon.log"
                        | "versions.json"
                        | "known_hosts"
                        | "state.lock"
                        | "daemon.lock"
                        | "pq-require"
                )
            })
            .collect();
        v.sort();
        v
    };
    assert_eq!(listing(s.dir.path()), listing(g.path()));
    if recording {
        let output = serde_json::json!({
            "home": recorded_home,
            "lines": recorded_lines,
            "answers": recorded_answers,
            "listing": listing(g.path()),
            "exit": go_exit,
        });
        std::fs::write(&record_path, serde_json::to_vec_pretty(&output).unwrap()).unwrap();
    }
}
