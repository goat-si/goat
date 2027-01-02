use std::sync::Mutex;

use goat2_engine_api::vault_fence::{FenceStartError, fence_for_this_thread};
use goat2_host_kit::fenced_start::test_support::FakeFence;

use super::*;

fn script(command: &str) -> ProjectScriptSpec {
    ProjectScriptSpec {
        id: "setup".into(),
        name: "setup".into(),
        command: command.into(),
        run_on_worktree_create: true,
        run_async: Some(false),
    }
}

/// Runs `command` and returns the outcome, its lines and what was said about its start.
async fn run(
    command: &str,
    folder: &Path,
    guard: SetupScriptGuardOptions<'_>,
) -> (
    std::io::Result<SetupCompletion>,
    Vec<String>,
    std::io::Result<()>,
) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let seen = lines.clone();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let done = run_setup_script_guarded_with_started(
        Path::new("/bin/sh"),
        &script(command),
        folder,
        folder,
        &SetupScriptEnvOptions::default(),
        Arc::new(move |line: &str| seen.lock().unwrap().push(line.to_owned())),
        SetupScriptGuardOptions {
            started_tx: Some(started_tx),
            ..guard
        },
    )
    .await;
    let lines = lines.lock().unwrap().clone();
    (
        done,
        lines,
        started_rx.await.expect("an answer about the start"),
    )
}

/// Only the starts of the script. The question for pnpm's folder is a start of its own.
fn starts(fence: &FakeFence) -> usize {
    let starts = fence.starts();
    starts
        .iter()
        .filter(|line| line.contains(" -l -c "))
        .count()
}

#[tokio::test]
async fn a_setup_script_runs_behind_the_fence_with_its_output_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let (fence, _seen) = FakeFence::working().on_this_thread();
    let command = "echo \"fence:$TEST_BEHIND_THE_FENCE\"; echo two >&2; echo three; \
        echo \"$GOAT_WORKTREE_PATH\"; exit 4";
    let (done, lines, started) = run(command, dir.path(), Default::default()).await;
    assert_eq!(done.unwrap().exit_code, Some(4));
    started.unwrap();
    let folder = dir.path().display().to_string();
    assert_eq!(lines, ["fence:1", "two", "three", folder.as_str()]);
    let asked = fence.asked();
    let work = asked.iter().filter(|scope| scope.contains("Work")).count();
    assert_eq!((work, starts(&fence)), (1, 1), "{asked:?}");
}

#[tokio::test]
async fn a_refused_setup_script_did_not_start() {
    let dir = tempfile::tempdir().unwrap();
    for fence in [
        FakeFence::refusing("installation_unusable"),
        FakeFence::launcher_refuses(),
    ] {
        let (_fence, _seen) = fence.on_this_thread();
        let (done, lines, started) = run("touch ran", dir.path(), Default::default()).await;
        let error = done.unwrap_err();
        assert!(FenceStartError::of(&error).is_some(), "{error}");
        assert_eq!(started.unwrap_err().to_string(), error.to_string());
        assert!(lines.is_empty() && !dir.path().join("ran").exists());
    }
}

#[tokio::test]
async fn a_stop_ends_the_wait_for_the_launcher() {
    let dir = tempfile::tempdir().unwrap();
    // The question for pnpm's folder is answered.
    let launcher = "case \"$*\" in *' -l -c '*) touch \"$here/waits\"; exec sleep 600;; esac";
    let (fence, _seen) = FakeFence::with_launcher(launcher).on_this_thread();
    let (stop, cancel) = tokio::sync::watch::channel(false);
    let guard = SetupScriptGuardOptions {
        cancel: Some(cancel),
        ..Default::default()
    };
    let stopping = async {
        let waits = fence.folder().join("waits");
        let until = Instant::now() + Duration::from_secs(30);
        while !waits.exists() {
            // discipline-allow: test-wall-clock upper limit of a poll for the launcher's own sign that it runs
            assert!(Instant::now() < until, "the launcher never started");
            // discipline-allow: test-fixed-sleep pause between two polls, bounded by the deadline above
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        stop.send(true).unwrap();
    };
    let ((done, _, started), ()) = tokio::join!(run("touch ran", dir.path(), guard), stopping);
    assert_eq!(done.unwrap_err().kind(), std::io::ErrorKind::Interrupted);
    assert!(started.is_err() && !dir.path().join("ran").exists());
}

#[tokio::test]
async fn a_changed_repository_script_is_refused_before_the_launcher_starts() {
    let dir = tempfile::tempdir().unwrap();
    let (data, root) = (dir.path().join("data"), dir.path().join("repo"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    let file =
        r#"{"scripts":[{"name":"setup","command":"echo other","runOnWorktreeCreate":true}]}"#;
    std::fs::write(root.join("goat.json"), file).unwrap();
    let (fence, _seen) = FakeFence::working().on_this_thread();
    let guard = SetupScriptGuardOptions {
        file_policy_data_dir: Some(&data),
        ..Default::default()
    };
    let (done, _, started) = run("touch ran", &root, guard).await;
    let changed = RepositoryActionRefusal::Changed.to_string();
    assert_eq!(done.unwrap_err().to_string(), changed);
    assert!(started.is_err());
    assert_eq!(starts(&fence), 0);
}

/// Its environment, input and process group, without a value of the environment.
const FACTS: &str = "env | sort | cksum; [ -c /dev/stdin ] && echo null; \
    [ \"$(/bin/ps -o pgid= -p $$ | tr -d ' ')\" = $$ ] && echo leads; echo 1 >&2; echo 2";

#[tokio::test]
async fn without_a_fence_a_setup_script_starts_as_it_did_before() {
    let _none = fence_for_this_thread(None);
    let dir = tempfile::tempdir().unwrap();
    let (done, lines, started) = run(FACTS, dir.path(), Default::default()).await;
    assert_eq!(done.unwrap().exit_code, Some(0));
    started.unwrap();

    use std::os::unix::process::CommandExt;
    let mut before = std::process::Command::new("/bin/sh");
    goat2_engine_api::process::scrub_host_runtime_env(&mut before);
    before.args(["-l", "-c", FACTS]).current_dir(dir.path());
    before.envs(setup_script_env_with_options(
        dir.path(),
        Some(dir.path()),
        &SetupScriptEnvOptions::default(),
    ));
    goat2_engine_api::node_inspector::remove_inspector_node_options(&mut before, true);
    let output = before
        .stdin(Stdio::null())
        .process_group(0)
        .output()
        .unwrap();
    let facts = String::from_utf8(output.stdout).unwrap();
    assert!(facts.ends_with("null\nleads\n2\n"), "{facts}");
    let facts = facts.replace("\n2\n", "\n1\n2\n");
    assert_eq!(lines, facts.lines().collect::<Vec<_>>());
}

/// The pnpm of the test below. It notes each question, and answers once there is a file "answer".
const SLOW_PNPM: &str = "#!/bin/sh
echo $$ >> asked
for _ in $(seq 1200); do [ -e answer ] && echo /store && exit; sleep 0.05; done
";

/// Wait for a sign of another process. Tokio's paused clock stands still meanwhile, so no limit of GOAT runs out. Each look wakes the
/// runtime up, because on Linux it notices only then that a process it stopped has ended.
async fn until(sign: &str, is_there: impl Fn() -> bool) {
    for _ in 0..2000 {
        if is_there() {
            return;
        }
        // discipline-allow: test-fixed-sleep pause between two looks at another process, bounded by their number
        let pause = || std::thread::sleep(Duration::from_millis(5));
        tokio::task::spawn_blocking(pause).await.unwrap();
    }
    panic!("{sign}");
}

/// It runs in a process of its own, because PATH and the answer of pnpm belong to the whole process.
#[tokio::test(start_paused = true)]
async fn a_slow_pnpm_holds_up_neither_a_script_nor_its_stop() {
    const MODE: &str = "GOAT2_TEST_SLOW_PNPM";
    let Ok(mode) = std::env::var(MODE) else {
        for mode in ["answers late", "never answers"] {
            let dir = tempfile::tempdir().unwrap();
            let pnpm = dir.path().join("pnpm");
            std::fs::write(&pnpm, SLOW_PNPM).unwrap();
            let runs = std::os::unix::fs::PermissionsExt::from_mode(0o755);
            std::fs::set_permissions(&pnpm, runs).unwrap();
            let name = module_path!().split_once("::").unwrap().1.to_owned()
                + "::a_slow_pnpm_holds_up_neither_a_script_nor_its_stop";
            let output = std::process::Command::new(goat2_host_testkit::test_self_exe())
                .args(["--exact", &name, "--nocapture"])
                .current_dir(dir.path())
                .env(MODE, mode)
                .env("PATH", format!("{}:/usr/bin:/bin", dir.path().display()))
                .env_remove("npm_config_store_dir")
                .env_remove("PNPM_STORE_DIR")
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&output.stdout);
            let errors = String::from_utf8_lossy(&output.stderr);
            assert!(text.contains("1 passed"), "{mode}:\n{text}\n{errors}");
        }
        return;
    };
    let dir = std::env::current_dir().unwrap();
    let asked = || std::fs::read_to_string("asked").unwrap_or_default();
    // The store folder that the next script gets.
    let next = async || {
        let _ = std::fs::remove_file("store");
        let command = "echo \"${PNPM_STORE_DIR-none}\" > store";
        let (done, ..) = run(command, &dir, Default::default()).await;
        assert_eq!(done.unwrap().exit_code, Some(0));
        std::fs::read_to_string("store").unwrap()
    };

    let (stop, cancel) = tokio::sync::watch::channel(false);
    let guard = SetupScriptGuardOptions {
        cancel: Some(cancel),
        ..Default::default()
    };
    let stopping = async {
        until("pnpm is asked", || asked().ends_with('\n')).await;
        stop.send(true).unwrap();
    };
    let ((done, _, started), ()) = tokio::join!(run("true", &dir, guard), stopping);
    assert_eq!(done.unwrap_err().kind(), std::io::ErrorKind::Interrupted);
    assert!(started.is_err(), "the stop came before the script");

    assert_eq!(next().await, "none\n");
    let pnpm = asked().trim().parse().unwrap();
    let is_running = || goat2_engine_api::spawn_guard::process_exists(pnpm);
    assert!(is_running(), "nobody cuts it off");

    if mode == "answers late" {
        std::fs::write("answer", "").unwrap();
        let known = until("its answer", || shared_pnpm_store_dir(None).is_some());
        assert_eq!(tokio::join!(next(), known).0, "/store\n");
    } else {
        tokio::time::advance(PNPM_ANSWER_LIMIT).await;
        until("its end", || !is_running()).await;
        assert_eq!(next().await, "none\n");
    }
    assert_eq!(asked(), format!("{pnpm}\n"), "one question is enough");
}
