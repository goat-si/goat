//! `goat2_engine_api::spawn_guard::tokio_output` / `tokio_status` against tokio's own
//! `Command::output` / `status` (tokio 1.54.1 process/mod.rs:1002-1072). Its own test binary: every
//! spawn here goes through the lock, so no child of another test inherits a descriptor these tests watch.
//! Every bounded wait starts after the child proved it started (a ready file), per AGENTS.md.
#![cfg(unix)]

use std::io::Write;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use goat2_engine_api::spawn_guard::{create_locked, spawn_locked, tokio_output, tokio_status};
use tokio::process::Command;

const BOUND: Duration = Duration::from_secs(10);

/// A scratch directory for ready files, removed on drop.
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "goat2-spawn-guard-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        std::fs::create_dir_all(&path).unwrap();
        Scratch(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sh(script: &str, ready: &Path) -> Command {
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c").arg(script).arg("sh").arg(ready);
    cmd
}

/// Waits (bounded) for the child to create `ready`; a missing file is inconclusive. Blocking sleeps:
/// the children run on their own, and this crate's tokio has no timer.
fn wait_ready(ready: &Path) {
    let deadline = Instant::now() + BOUND;
    while !ready.exists() {
        assert!(
            Instant::now() < deadline,
            "inconclusive: the child never started"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Writes the shell's pid into the ready file (atomically), the proof it started.
const PID_FIRST: &str = "echo $$ > \"$1.tmp\" && mv \"$1.tmp\" \"$1\"; ";

/// Awaits `fut`, whose single-process child writes its pid into `ready` first. If it has not finished
/// [BOUND] after the child proved it started, a watchdog SIGKILLs that pid and the run counts as blocked.
/// The child is unreaped while `fut` waits, so the pid is still its own; the watchdog fires only then.
async fn bounded<T>(ready: &Path, fut: impl Future<Output = T>) -> (T, bool) {
    wait_ready(ready);
    let pid: libc::pid_t = std::fs::read_to_string(ready)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let watchdog = std::thread::spawn(move || {
        let blocked = done_rx.recv_timeout(BOUND).is_err();
        if blocked {
            // SAFETY: kill(2) on the child's own pid (see above).
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        blocked
    });
    let out = fut.await;
    let _ = done_tx.send(());
    (out, watchdog.join().unwrap())
}

#[tokio::test]
async fn tokio_output_matches_tokio() {
    let dir = Scratch::new("output");
    let script = format!("{PID_FIRST}echo out; echo err >&2; exit 3");
    let mut outputs = Vec::new();
    for (name, ours) in [("ours", true), ("tokio", false)] {
        let ready = dir.path().join(name);
        let mut cmd = sh(&script, &ready);
        cmd.stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let output: std::pin::Pin<Box<dyn Future<Output = std::io::Result<std::process::Output>>>> =
            if ours {
                Box::pin(tokio_output(&mut cmd))
            } else {
                Box::pin(spawn_locked(|| cmd.output()))
            };
        let (output, blocked) = bounded(&ready, output).await;
        assert!(!blocked, "{name}: output() did not finish");
        outputs.push(output.unwrap());
    }
    assert_eq!(
        (&outputs[0].stdout, &outputs[0].stderr, outputs[0].status),
        (&outputs[1].stdout, &outputs[1].stderr, outputs[1].status)
    );
    assert_eq!(outputs[0].stderr, b"err\n");
}

#[tokio::test]
async fn tokio_status_drops_the_child_stdio_like_tokio() {
    use std::os::unix::process::ExitStatusExt;
    let dir = Scratch::new("status");
    // One process, the shell itself, writes without end to a stdout nobody reads: a kept handle
    // would block it forever; a dropped one ends it with SIGPIPE, as tokio's status() does. Only a
    // shell builtin writes: an external writer of a fixed size can grow the pipe past its output
    // (uutils head sets 256 KiB) and exit 0 before the handle is dropped.
    let script = format!(
        "{PID_FIRST}s=xxxxxxxxxxxxxxxx; for i in 1 2 3 4 5 6 7 8; do s=$s$s; done; \
         while printf %s \"$s\"; do :; done"
    );
    let mut statuses = Vec::new();
    for (name, ours) in [("ours", true), ("tokio", false)] {
        let ready = dir.path().join(name);
        let mut cmd = sh(&script, &ready);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        let status: std::pin::Pin<
            Box<dyn Future<Output = std::io::Result<std::process::ExitStatus>>>,
        > = if ours {
            Box::pin(tokio_status(&mut cmd))
        } else {
            Box::pin(spawn_locked(|| cmd.status()))
        };
        let (status, blocked) = bounded(&ready, status).await;
        assert!(!blocked, "{name}: the child blocked on its stdout");
        statuses.push(status.unwrap());
    }
    assert_eq!(statuses[0], statuses[1]);
    assert_eq!(
        statuses[0].signal(),
        Some(libc::SIGPIPE),
        "ended by SIGPIPE"
    );
}

#[tokio::test]
async fn dropping_the_output_future_kills_the_child() {
    let dir = Scratch::new("kill");
    let ready = dir.path().join("ready");
    // The child's stdin is the read end of a pipe only it holds; once it is gone a write fails with
    // EPIPE (SIGPIPE is ignored in Rust programs).
    let (reader, mut writer) = create_locked(std::io::pipe).unwrap();
    let mut cmd = sh("touch \"$1\"; exec sleep 60", &ready);
    cmd.stdin(Stdio::from(reader)).kill_on_drop(true);
    let output = tokio_output(&mut cmd);
    drop(cmd);
    wait_ready(&ready);
    writer
        .write_all(b"x")
        .expect("the child holds the read end while it runs");
    drop(output);
    let deadline = Instant::now() + BOUND;
    loop {
        match writer.write_all(b"x") {
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => break,
            Err(e) => panic!("unexpected write error: {e}"),
            Ok(()) => {
                assert!(
                    Instant::now() < deadline,
                    "the child outlived its dropped output future"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}
