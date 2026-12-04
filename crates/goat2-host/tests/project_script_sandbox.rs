//! Sandboxed project scripts and their start: the script is spawned and registered in one step, so a
//! stop, delete or settle of its thread while the sandbox launcher has not answered yet stops it; a
//! cancelled start leaves nothing running; a script that ends on its own during the wait is a start.
#![cfg(unix)]

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::ThreadId;
use goat2_host::projects::scripts::{ProjectScripts, ScriptEpochs, TrackedScriptHandle};
use goat2_host::sandbox::{HostSandboxConfig, SandboxExecutionMode};
// Links the testkit's pre-main git isolation (goat2-host-testkit tests/links.rs).
use goat2_host_testkit as _;

struct Fixture {
    _dir: tempfile::TempDir,
    worktree: PathBuf,
    ready: PathBuf,
    go: PathBuf,
    /// Touched by a helper of the fake launcher's (`HELPER_DONE` in the body) when it ends normally.
    done: PathBuf,
    scripts: Arc<ProjectScripts>,
}

/// A fake launcher running `body` (after it proves it started: its pid in `ready`), with `go`
/// as the file it may wait for.
fn fixture(body: &str) -> Fixture {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (data, worktree) = (dir.path().join("data"), dir.path().join("wt"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    let (ready, go) = (dir.path().join("ready"), dir.path().join("go"));
    let done = dir.path().join("helper-done");
    let launcher = dir.path().join("fake-launcher");
    let wait_go = format!(
        "i=0; while [ ! -e '{g}' ] && [ $i -lt 1000 ]; do sleep 0.01; i=$((i+1)); done",
        g = go.display()
    );
    let script = format!(
        "#!/bin/sh\necho $$ > '{r}.tmp' && mv '{r}.tmp' '{r}'\n{}\n",
        body.replace("WAIT_GO", &wait_go)
            .replace("HELPER_DONE", &done.display().to_string()),
        r = ready.display()
    );
    std::fs::write(&launcher, script).unwrap();
    std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
    let scripts = Arc::new(ProjectScripts::open(&data).with_sandbox(HostSandboxConfig {
        mode: SandboxExecutionMode::Enforce,
        launcher_bin: Some(launcher),
        ..Default::default()
    }));
    Fixture {
        _dir: dir,
        worktree,
        ready,
        go,
        done,
        scripts,
    }
}

impl Fixture {
    fn start(&self) -> tokio::task::JoinHandle<std::io::Result<TrackedScriptHandle>> {
        self.start_since(self.scripts.script_epochs(&ThreadId::new("t1")), false)
    }

    fn start_since(
        &self,
        since: ScriptEpochs,
        stop_on_settle: bool,
    ) -> tokio::task::JoinHandle<std::io::Result<TrackedScriptHandle>> {
        let (scripts, worktree) = (self.scripts.clone(), self.worktree.clone());
        tokio::spawn(async move {
            let path = worktree.display().to_string();
            scripts
                .spawn_tracked_script(
                    since,
                    ThreadId::new("t1"),
                    path,
                    "dev",
                    Path::new("/bin/sh"),
                    "exit 0",
                    &worktree,
                    stop_on_settle,
                )
                .await
        })
    }

    /// The launcher's pid, once it has proved it started (bounded wait).
    async fn started(&self) -> libc::pid_t {
        let since = std::time::Instant::now();
        while !self.ready.exists() {
            assert!(
                since.elapsed() < Duration::from_secs(10),
                "fake launcher never started"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        std::fs::read_to_string(&self.ready)
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }

    /// Whether `pid` is gone, waiting (bounded) for a background reap.
    async fn gone(pid: libc::pid_t) -> bool {
        let since = std::time::Instant::now();
        // SAFETY: signal 0 only asks whether the pid is in use.
        while unsafe { libc::kill(pid, 0) } == 0 {
            if since.elapsed() > Duration::from_secs(10) {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        true
    }
}

/// Held before its answer, then becomes a long-running program (closing the status descriptor as
/// an exec would; in an `exec` of its own: macOS /bin/sh, bash 3.2, keeps a copy of fd 4 on fd 10
/// that the program inherits when the close is a redirection of `exec sleep`).
const HELD_THEN_RUNS: &str = "WAIT_GO\nprintf 'exec\\n' >&4\nexec 4>&-\nexec sleep 30";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_deleting_or_settling_a_thread_while_its_script_starts_leaves_nothing_running() {
    for stop in ["stop", "delete", "settle"] {
        let f = fixture(HELD_THEN_RUNS);
        let thread = ThreadId::new("t1");
        let start = f.start();
        let pid = f.started().await;
        match stop {
            "stop" => assert_eq!(f.scripts.stop_all_for_thread(&thread).await, 1, "untracked"),
            "delete" => f.scripts.forget_thread(&thread),
            _ => {
                let ids = HashSet::from(["dev".to_owned()]);
                let path = f.worktree.display().to_string();
                assert_eq!(
                    f.scripts.stop_scripts_on_settle(&thread, &path, &ids).await,
                    1
                );
            }
        }
        std::fs::write(&f.go, "").unwrap();
        let Err(error) = start.await.unwrap() else {
            panic!("{stop}: a script stopped while starting was reported as started");
        };
        assert!(
            error.to_string().contains("sandbox did not start"),
            "{stop}: {error}"
        );
        assert!(f.scripts.running_scripts().is_empty(), "{stop}");
        assert!(
            Fixture::gone(pid).await,
            "{stop}: the script outlived the stop"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_start_leaves_nothing_running() {
    let f = fixture(HELD_THEN_RUNS);
    let start = f.start();
    let pid = f.started().await;
    start.abort();
    assert!(start.await.err().is_some_and(|e| e.is_cancelled()));
    std::fs::write(&f.go, "").unwrap();
    assert!(f.scripts.running_scripts().is_empty());
    assert!(
        Fixture::gone(pid).await,
        "the script outlived its cancelled start"
    );
}

/// The program exits at once and another caller reaps it while the start still waits for the
/// status pipe (held open by a helper until `go`): still a start, not "stopped while starting".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_script_that_ends_on_its_own_during_the_wait_is_a_start() {
    let f = fixture("(WAIT_GO) &\nprintf 'exec\\n' >&4\nexit 0");
    let start = f.start();
    f.started().await;
    let since = std::time::Instant::now();
    while f.scripts.reap_finished_scripts() == 0 {
        assert!(
            since.elapsed() < Duration::from_secs(10),
            "the fast script never exited"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    std::fs::write(&f.go, "").unwrap();
    let handle = start
        .await
        .unwrap()
        .expect("a script that ended on its own was not a start");
    assert!(handle.is_reaped());
}

/// A start whose thread was checked before a stop, delete or settle of that thread (the epochs
/// read first, as Host::run_project_script reads them before the thread card) is refused when it
/// reaches the registry, and its launcher never runs. A settlement refuses only a
/// `stop_on_settle` script.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_authorized_before_a_stop_delete_or_settle_of_its_thread_is_refused() {
    let cases = [
        ("stop", false, true),
        ("delete", false, true),
        ("settle", true, true),
        ("settle", false, false),
    ];
    for (stop, stop_on_settle, refused) in cases {
        let f = fixture("printf 'exec\\n' >&4\nexec 4>&-\nexec sleep 30");
        let thread = ThreadId::new("t1");
        let since = f.scripts.script_epochs(&thread);
        match stop {
            "stop" => assert_eq!(f.scripts.stop_all_for_thread(&thread).await, 0),
            "delete" => f.scripts.forget_thread(&thread),
            _ => {
                let path = f.worktree.display().to_string();
                let none = HashSet::new();
                assert_eq!(
                    f.scripts
                        .stop_scripts_on_settle(&thread, &path, &none)
                        .await,
                    0
                );
            }
        }
        let result = f.start_since(since, stop_on_settle).await.unwrap();
        let case = format!("{stop} (stop_on_settle {stop_on_settle})");
        if refused {
            let Err(error) = result else {
                panic!("{case}: a start authorized before it was started");
            };
            assert!(
                error.to_string().contains("while it was starting"),
                "{case}: {error}"
            );
            assert!(!f.ready.exists(), "{case}: the launcher ran");
        } else {
            let handle = result.unwrap_or_else(|e| panic!("{case}: refused: {e}"));
            assert!(handle.stop_and_reap().await, "{case}");
        }
        assert!(f.scripts.running_scripts().is_empty(), "{case}");
    }
}

/// The launcher ends on its own and another caller reaps it while a helper in its process group
/// still holds the status descriptor; then the start is cancelled. The cancel must not signal the
/// group (its leader is reaped, so the id may already belong to someone else): the helper lives on
/// and ends normally when told to.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_start_signals_no_group_after_its_child_was_reaped() {
    let f = fixture("(WAIT_GO; touch 'HELPER_DONE') &\nprintf 'exec\\n' >&4\nexit 0");
    let start = f.start();
    f.started().await;
    let since = std::time::Instant::now();
    while f.scripts.reap_finished_scripts() == 0 {
        assert!(
            since.elapsed() < Duration::from_secs(10),
            "the launcher never exited"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    start.abort();
    assert!(start.await.err().is_some_and(|e| e.is_cancelled()));
    assert!(f.scripts.running_scripts().is_empty());
    std::fs::write(&f.go, "").unwrap();
    let since = std::time::Instant::now();
    while !f.done.exists() {
        assert!(
            since.elapsed() < Duration::from_secs(10),
            "the cancelled start killed the group of a child that was already reaped"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
