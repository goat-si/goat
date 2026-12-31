// discipline-allow: test-bloat-ratio real process trees are the only proof of which processes a reclaim ends
//! What a planned idle reclaim ends (#8154): the engine's own process tree, whatever session its members moved to, and
//! never a daemon the agent started and left. An ordinary stop still ends both (#5694).

use super::await_initialize_tests::Fake;
use super::*;
use crate::process::orphans::{ProcessRegistry, owner_id};
use std::collections::BTreeMap;
use std::fs::File;

/// A CLI that has started, before it answers its first control request:
/// - `member`: its own child, in a session of its own (an MCP server's browser);
/// - `hidden`: the same without a marker anyone can read (a system binary);
/// - `job`: an orphan without a marker that the member left in its own process group;
/// - `server`: a detached server that carries the launch's marker (`nohup`, a database);
/// - `supervisor` and `helper`: a detached daemon whose marker cannot be read, restarting its marked helper up to four
///   times (OrbStack's network service).
///
/// Each holds the lock of `<name>.lock` while it runs and adds its pid to that file when it starts.
const CLI: &str = r##"#!/usr/bin/env python3
import json, os, subprocess, sys

if sys.argv[1:] == ["--version"]:
    print("2.1.260 (Claude Code)")
    sys.exit(0)
RUN = r'''
import fcntl, os, signal, subprocess, sys
name, ready, run = sys.argv[1], int(sys.argv[2]), sys.argv[3]
if name == "member":
    env = {key: value for key, value in os.environ.items() if key != "GOAT2_CLAUDE_CLI_MARKER"}
    subprocess.run([sys.executable, "-c", "@LEAVE@", str(ready), sys.executable, "-c", run, "job", str(ready), run], env=env,
                   pass_fds=[ready], check=True)
lock = open(os.path.join("@DIR@", name + ".lock"), "a")
fcntl.flock(lock, fcntl.LOCK_EX)
lock.write("%d\n" % os.getpid())
lock.flush()
os.write(ready, b"%d\n" % os.getpid())
if name == "supervisor":
    marked = dict(os.environ, GOAT2_CLAUDE_CLI_MARKER=os.environ["HELPER_MARKER"])
    for _ in range(5):
        subprocess.Popen([sys.executable, "-c", run, "helper", str(ready), run], env=marked,
                         pass_fds=[ready]).wait()
signal.pause()
'''
DETACH = "@LEAVE@".replace("pass_fds", "start_new_session=True, pass_fds")
quiet = dict(stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
started, ready = os.pipe()
def command(name):
    return [sys.executable, "-c", RUN, name, str(ready), RUN]
def detach(name, env):
    subprocess.run([sys.executable, "-c", DETACH, str(ready)] + command(name), env=env, pass_fds=[ready], check=True,
                   **quiet)
unmarked = dict(os.environ, HELPER_MARKER=os.environ["GOAT2_CLAUDE_CLI_MARKER"])
del unmarked["GOAT2_CLAUDE_CLI_MARKER"]
subprocess.Popen(command("member"), start_new_session=True, pass_fds=[ready], **quiet)
subprocess.Popen(command("hidden"), start_new_session=True, pass_fds=[ready], env=unmarked, **quiet)
detach("server", None)
detach("supervisor", unmarked)
os.close(ready)
with os.fdopen(started) as lines:
    for _ in range(6):
        lines.readline()
    for raw in sys.stdin:
        frame = json.loads(raw)
        if frame.get("type") == "control_request":
            print(json.dumps({"type": "control_response", "response": {
                "subtype": "success", "request_id": frame["request_id"], "response": {}}}), flush=True)
"##;

/// Starts the program in its arguments and exits, so that program is an orphan.
const LEAVE: &str =
    "import subprocess, sys; subprocess.Popen(sys.argv[2:], pass_fds=[int(sys.argv[1])])";

const NAMES: [&str; 6] = ["member", "hidden", "job", "server", "supervisor", "helper"];

struct Launched {
    fake: Fake,
    registry: ProcessRegistry,
}

impl Launched {
    fn new() -> Self {
        let mut fake = Fake::with_script(CLI);
        let dir = fake.dir.path().to_string_lossy().into_owned();
        let script = CLI.replace("@DIR@", &dir).replace("@LEAVE@", LEAVE);
        crate::test_script::write_script(&fake.options.launch.binary, &script);
        let registry = ProcessRegistry::install(fake.dir.path().join("processes")).unwrap();
        fake.options.launch.processes = Some(registry.clone());
        Self { fake, registry }
    }

    /// A session whose CLI answered, so everything it starts runs.
    async fn session(&self) -> ClaudeSession {
        let factory = ClaudeEngineFactory::new(self.fake.options.clone());
        let (session, _events, _) = factory
            .start_claude_session(self.fake.spec(None))
            .await
            .expect("start");
        session
    }

    /// The CLI alone, without a session, once everything it starts runs; and its input, which it exits at the end of.
    async fn cli(&self) -> (ChildProcess, tokio::process::ChildStdin) {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        let marker = util::uuid();
        self.registry.register(&marker).unwrap();
        let mut launch = crate::process::Launch::new(&self.fake.options.launch.binary)
            .with_detached_marker(marker);
        launch.registry = Some(self.registry.clone());
        let mut child = ChildProcess::spawn(&launch).unwrap();
        let mut stdin = child.take_stdin().unwrap();
        let frame = b"{\"type\": \"control_request\", \"request_id\": \"1\"}\n";
        stdin.write_all(frame).await.unwrap();
        let mut answers = tokio::io::BufReader::new(child.take_stdout().unwrap()).lines();
        let answer = tokio::time::timeout(Duration::from_secs(20), answers.next_line()).await;
        assert!(answer.expect("the CLI answers").unwrap().is_some());
        (child, stdin)
    }

    fn lock(&self, name: &str) -> std::path::PathBuf {
        self.fake.dir.path().join(format!("{name}.lock"))
    }

    /// The pids a process was started with, oldest first.
    fn starts(&self, name: &str) -> Vec<i32> {
        std::fs::read_to_string(self.lock(name))
            .unwrap_or_default()
            .lines()
            .map(|pid| pid.parse().unwrap())
            .collect()
    }

    fn all_starts(&self) -> BTreeMap<&'static str, Vec<i32>> {
        NAMES.map(|name| (name, self.starts(name))).into()
    }

    fn runs(&self, name: &str) -> bool {
        File::open(self.lock(name))
            .is_ok_and(|file| matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock)))
    }

    /// Returns once the process ended: the kernel then drops its lock.
    async fn ended(&self, name: &str) {
        let file = File::open(self.lock(name)).unwrap();
        let lock = tokio::task::spawn_blocking(move || file.lock());
        tokio::time::timeout(Duration::from_secs(10), lock)
            .await
            .unwrap_or_else(|_| panic!("{name} still runs"))
            .unwrap()
            .unwrap();
    }

    fn assert_daemons_untouched(&self, before: &BTreeMap<&str, Vec<i32>>) {
        assert_eq!(
            &self.all_starts(),
            before,
            "a daemon was ended and restarted"
        );
        for name in ["job", "server", "supervisor", "helper"] {
            assert!(self.runs(name), "{name} was ended");
        }
    }

    fn records(&self) -> usize {
        std::fs::read_dir(self.registry.root().join("live"))
            .unwrap()
            .count()
    }
}

impl Drop for Launched {
    fn drop(&mut self) {
        for name in ["supervisor", "helper", "server", "job", "hidden", "member"] {
            if self.runs(name)
                && let Some(pid) = self.starts(name).last()
            {
                // SAFETY: a process this test started, which still holds its lock.
                unsafe {
                    libc::kill(*pid, libc::SIGKILL);
                }
            }
        }
    }
}

#[tokio::test]
async fn an_idle_reclaim_ends_the_engines_tree_and_leaves_a_daemon_the_agent_started() {
    let launched = Launched::new();
    let session = launched.session().await;
    let before = launched.all_starts();
    session.shutdown_for_idle_reclaim().await;
    launched.assert_daemons_untouched(&before);
    launched.ended("member").await;
    launched.ended("hidden").await;
    assert_eq!(
        launched.records(),
        0,
        "the reclaimed launch's record stayed"
    );
    // What the reaper or the next host would do afterwards.
    assert_eq!(launched.registry.sweep_owned(owner_id(), 0), 0);
    launched.assert_daemons_untouched(&before);
}

#[tokio::test]
async fn an_ordinary_stop_still_ends_what_the_launch_left_running() {
    let launched = Launched::new();
    let session = launched.session().await;
    session.shutdown().await;
    for name in ["member", "server"] {
        launched.ended(name).await;
    }
}

/// The host gives an idle stop a few seconds, then drops it.
#[tokio::test]
async fn a_reclaim_that_is_given_up_halfway_leaves_the_daemon_too() {
    let launched = Launched::new();
    let (mut cli, _input) = launched.cli().await;
    let before = launched.all_starts();
    cli.begin_idle_reclaim();
    drop(cli);
    launched.ended("member").await;
    launched.ended("hidden").await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while launched.records() > 0 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep bounded poll interval inside a deadline loop
    }
    assert_eq!(launched.records(), 0, "the sweep did not finish");
    launched.assert_daemons_untouched(&before);
}

/// A host that dies during the reclaim leaves the record to its reaper or the next host.
#[tokio::test]
async fn a_crash_sweep_of_a_reclaimed_launch_ends_the_engines_tree_only() {
    let launched = Launched::new();
    let (mut cli, _input) = launched.cli().await;
    let before = launched.all_starts();
    cli.begin_idle_reclaim();
    assert!(launched.registry.sweep_owned(owner_id(), 0) > 0);
    launched.ended("member").await;
    launched.ended("hidden").await;
    assert_eq!(launched.records(), 0);
    launched.assert_daemons_untouched(&before);
}

/// The idle timer can come before the reader's notice that the CLI is gone: a job that holds its stdout keeps that open.
#[tokio::test]
async fn a_cli_that_already_exited_is_cleaned_up_after_as_before() {
    let launched = Launched::new();
    let (mut cli, _input) = launched.cli().await;
    let pid = cli.pid();
    tokio::task::spawn_blocking(move || {
        // SAFETY: the test's own child; WNOWAIT leaves it to be reaped by its owner, and a zeroed siginfo is a valid
        // output buffer.
        unsafe {
            libc::kill(pid as i32, libc::SIGKILL);
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let options = libc::WEXITED | libc::WNOWAIT;
            assert_eq!(libc::waitid(libc::P_PID, pid, &mut info, options), 0);
        }
    })
    .await
    .unwrap();
    cli.begin_idle_reclaim();
    cli.shutdown().await;
    for name in ["member", "server"] {
        launched.ended(name).await;
    }
    assert_eq!(launched.records(), 0);
}
