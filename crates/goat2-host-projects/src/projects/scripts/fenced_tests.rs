use goat2_engine_api::vault_fence::{FenceStartError, fence_for_this_thread};
use goat2_host_kit::fenced_start::test_support::FakeFence;

use super::*;

/// Lets the launcher wait for a file. The question for pnpm's folder is answered at once.
const WAITS: &str = "case \"$*\" in *' store path') ;; \
    *) touch \"$here/waits\"; while [ ! -e \"$here/go\" ]; do sleep 0.05; done;; esac";

struct Place {
    dir: tempfile::TempDir,
    scripts: ProjectScripts,
}

impl Place {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("data")).unwrap();
        std::fs::create_dir_all(dir.path().join("work")).unwrap();
        let off = crate::sandbox::HostSandboxConfig::default();
        let scripts = ProjectScripts::open(&dir.path().join("data")).with_sandbox(off);
        Self { dir, scripts }
    }

    fn work(&self) -> PathBuf {
        self.dir.path().join("work")
    }

    async fn start(
        &self,
        command: &str,
        stop_on_settle: bool,
    ) -> std::io::Result<TrackedScriptHandle> {
        let work = self.work();
        self.scripts
            .spawn_tracked_script(
                self.scripts.script_epochs(&thread()),
                thread(),
                work.to_str().unwrap(),
                "dev",
                Path::new("/bin/sh"),
                command,
                &work,
                stop_on_settle,
            )
            .await
    }

    fn ran(&self) -> bool {
        self.work().join("ran").exists()
    }
}

impl Drop for Place {
    /// Each start makes the scratch folder of its worktree in the person's home folder.
    fn drop(&mut self) {
        let home = goat2_engine_api::home::home_dir();
        let worktrees = self.dir.path().join("data/worktrees");
        let work = self.work();
        let scratch = crate::worktree::directory::resolve_worktree_scratch_dir(
            home.as_deref(),
            &worktrees,
            &work,
        );
        if let Ok(scratch) = scratch {
            let _ = std::fs::remove_dir(scratch);
        }
    }
}

fn thread() -> ThreadId {
    ThreadId::new("t1")
}

async fn until(what: &str, is_so: impl Fn() -> bool) {
    let limit = Instant::now() + Duration::from_secs(20);
    while !is_so() {
        // discipline-allow: test-wall-clock upper limit of a poll for a sign from the child
        assert!(Instant::now() < limit, "{what}");
        // discipline-allow: test-fixed-sleep pause between two polls, bounded by the deadline above
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn is_gone(pid: u32) -> bool {
    // SAFETY: signal zero only asks whether the process exists.
    unsafe { libc::kill(pid as libc::pid_t, 0) == -1 }
}

#[tokio::test]
async fn a_project_script_runs_behind_the_fence() {
    let place = Place::new();
    let (fence, _seen) = FakeFence::working().on_this_thread();
    let command = "echo noise; [ \"$TEST_BEHIND_THE_FENCE\" = 1 ] && touch ran; exit 5";
    let running = place.start(command, false).await.unwrap();
    assert_eq!(running.wait_exit().await, Some(5));
    assert!(place.ran());
    let asked = fence.asked();
    let work = asked.iter().filter(|scope| scope.contains("Work")).count();
    assert_eq!(work, 1, "{asked:?}");
}

#[tokio::test]
async fn a_refused_project_script_leaves_nothing_behind() {
    for fence in [
        FakeFence::refusing("installation_unusable"),
        FakeFence::launcher_refuses(),
    ] {
        let place = Place::new();
        let (_fence, _seen) = fence.on_this_thread();
        let error = place.start("touch ran", false).await.err().unwrap();
        assert!(FenceStartError::of(&error).is_some(), "{error}");
        assert!(place.scripts.running_scripts().is_empty());
        assert!(!place.ran());
    }
}

/// The ways a thread's scripts are stopped.
#[derive(Debug, Clone, Copy)]
enum Stop {
    Thread,
    Settle,
    Delete,
    /// The registry forgot the script already, and only the count says that the thread was stopped.
    CountOnly,
}

#[tokio::test]
async fn a_script_that_is_stopped_while_the_launcher_waits_never_runs_on() {
    for how in [Stop::Thread, Stop::Settle, Stop::Delete, Stop::CountOnly] {
        let place = Place::new();
        let (fence, _seen) = FakeFence::with_launcher(WAITS).on_this_thread();
        let stop = async {
            until("the launcher never started", || {
                fence.folder().join("waits").exists()
            })
            .await;
            // Listed while it waits, also after somebody looked for scripts that ended.
            assert_eq!(place.scripts.reap_finished_scripts(), 0);
            let running = place.scripts.running_scripts();
            assert_eq!(running.len(), 1, "{how:?}");
            match how {
                Stop::Thread => {
                    place.scripts.stop_all_for_thread(&thread()).await;
                }
                Stop::Settle => {
                    let work = place.work();
                    let none = HashSet::new();
                    (place.scripts)
                        .stop_scripts_on_settle(&thread(), work.to_str().unwrap(), &none)
                        .await;
                }
                Stop::Delete => place.scripts.forget_thread(&thread()),
                Stop::CountOnly => {
                    place.scripts.script_epochs.bump(&thread(), false);
                    std::fs::write(fence.folder().join("go"), "").unwrap();
                }
            }
            running[0].pid
        };
        let (started, pid) = tokio::join!(place.start("sleep 600", true), stop);
        let error = started.err().unwrap_or_else(|| panic!("{how:?} started"));
        assert!(error.to_string().contains("stopped"), "{how:?}: {error}");
        assert!(place.scripts.running_scripts().is_empty(), "{how:?}");
        until("the script still runs", || is_gone(pid)).await;
    }
}

#[tokio::test]
async fn a_start_that_nobody_waits_for_any_more_is_ended_and_forgotten() {
    let place = Place::new();
    let (fence, _seen) = FakeFence::with_launcher(WAITS).on_this_thread();
    let waits = fence.folder().join("waits");
    let pid = tokio::select! {
        _ = place.start("touch ran", false) => panic!("the launcher did not wait"),
        pid = async {
            until("the launcher never started", || waits.exists()).await;
            place.scripts.running_scripts()[0].pid
        } => pid,
    };
    until("the launcher still runs", || is_gone(pid)).await;
    assert!(place.scripts.running_scripts().is_empty() && !place.ran());
}

#[tokio::test]
async fn the_older_sandbox_and_the_fence_are_not_mixed() {
    let mut place = Place::new();
    let enforced = crate::sandbox::HostSandboxConfig {
        mode: crate::sandbox::SandboxExecutionMode::Enforce,
        ..Default::default()
    };
    place.scripts = ProjectScripts::open(&place.dir.path().join("data")).with_sandbox(enforced);
    let (fence, _seen) = FakeFence::working().on_this_thread();
    let error = place.start("touch ran", false).await.err().unwrap();
    assert!(error.to_string().contains("Vault fence"), "{error}");
    assert!(!fence.starts().iter().any(|line| line.contains("touch ran")));
}

/// The runner of the check after a run and of the script for a settled thread.
async fn run(
    place: &Place,
    command: &str,
    limit: Duration,
) -> (std::io::Result<ScriptOutcome>, Vec<String>) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let seen = lines.clone();
    let work = place.work();
    let outcome = run_shell_script(
        Path::new("/bin/sh"),
        command,
        &work,
        Some(&work),
        &work,
        &place.dir.path().join("data"),
        Some(Arc::new(move |line: &str| {
            seen.lock().unwrap().push(line.to_owned())
        })),
        Some(limit),
        false,
    )
    .await;
    let lines = lines.lock().unwrap().clone();
    (outcome, lines)
}

#[tokio::test]
async fn a_check_runs_behind_the_fence_and_its_limit_starts_with_it() {
    let place = Place::new();
    let slow = "case \"$*\" in *' store path') ;; *) sleep 3;; esac";
    let (_fence, _seen) = FakeFence::with_launcher(slow).on_this_thread();
    let command = "echo \"fence:$TEST_BEHIND_THE_FENCE\"; echo two >&2; echo three; exit 6";
    let (outcome, lines) = run(&place, command, Duration::from_millis(2500)).await;
    match outcome.unwrap() {
        ScriptOutcome::Completed { exit_code, .. } => assert_eq!(exit_code, Some(6)),
        ScriptOutcome::TimedOut { .. } => panic!("the wait for the launcher counted"),
    }
    assert_eq!(lines, ["fence:1", "two", "three"]);
}

#[tokio::test]
async fn a_refused_check_is_an_error_and_no_outcome() {
    for fence in [
        FakeFence::refusing("installation_unusable"),
        FakeFence::launcher_refuses(),
    ] {
        let place = Place::new();
        let (_fence, _seen) = fence.on_this_thread();
        let (outcome, _) = run(&place, "touch ran", Duration::from_secs(20)).await;
        let error = outcome.err().unwrap();
        assert!(FenceStartError::of(&error).is_some(), "{error}");
        assert!(!place.ran());
    }
}

/// Its environment, input and process group, without a value of the environment.
const FACTS: &str = "env | sort | cksum; [ -c /dev/stdin ] && echo null; \
    [ \"$(/bin/ps -o pgid= -p $$ | tr -d ' ')\" = $$ ] && echo leads; echo 1";

/// What `before` says when it starts as GOAT started scripts before there was a fence.
fn facts_of(mut before: std::process::Command, place: &Place) -> Vec<String> {
    use std::os::unix::process::CommandExt;
    let work = place.work();
    let home = goat2_engine_api::home::home_dir();
    let scratch = crate::worktree::directory::resolve_worktree_scratch_dir(
        home.as_deref(),
        &place.dir.path().join("data/worktrees"),
        &work,
    )
    .ok();
    let options = crate::worktree::setup_script::SetupScriptEnvOptions {
        scratch_dir: scratch.as_deref(),
        home: home.as_deref(),
    };
    goat2_engine_api::process::scrub_host_runtime_env(&mut before);
    before
        .current_dir(&work)
        .stdin(Stdio::null())
        .process_group(0);
    before.envs(
        crate::worktree::setup_script::setup_script_env_with_options(&work, Some(&work), &options),
    );
    goat2_engine_api::node_inspector::remove_inspector_node_options(&mut before, true);
    let output = before.output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.ends_with("null\nleads\n1\n"), "{text}");
    text.lines().map(str::to_owned).collect()
}

#[tokio::test]
async fn without_a_fence_scripts_start_as_they_did_before() {
    let _none = fence_for_this_thread(None);
    let place = Place::new();
    let mut before = std::process::Command::new("/bin/sh");
    before.args(["-l", "-c", FACTS]);
    let (outcome, lines) = run(&place, FACTS, Duration::from_secs(20)).await;
    assert!(outcome.is_ok());
    assert_eq!(lines, facts_of(before, &place));

    let to_file = format!("exec 3>facts; {{ {FACTS}; }} >&3; [ -c /dev/stdout ] && touch ran");
    let running = place.start(&to_file, false).await.unwrap();
    assert_eq!(running.wait_exit().await, Some(0));
    assert!(place.ran(), "its output goes nowhere");
    let lines = std::fs::read_to_string(place.work().join("facts")).unwrap();
    let both = format!("exec 3>&1; {{ {FACTS}; }} >&3; true");
    let mut before = std::process::Command::new("/bin/sh");
    before.args(["-c", &both]);
    assert_eq!(lines.lines().collect::<Vec<_>>(), facts_of(before, &place));
}
