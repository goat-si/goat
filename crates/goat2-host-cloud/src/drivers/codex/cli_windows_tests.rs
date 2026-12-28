//! Windows: a stopped program ends with everything it started, and its folder goes. git on PATH is a wrapper that
//! starts the real git, so ending only the program that was started leaves the rest running.

use std::os::windows::fs::OpenOptionsExt;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_engine_api::windows_process::is_alive;
use goat2_host_testkit::held_git::HeldGit;

use super::{RunError, Scratch, command, run};
use crate::drivers::codex::follow;

fn git(held: &HeldGit) -> Command {
    let args = held.args().map(str::to_owned);
    command("git".as_ref(), &args, held.dir())
}

/// The process below git, once it runs.
async fn started(held: &Arc<HeldGit>) -> u32 {
    let held = Arc::clone(held);
    tokio::task::spawn_blocking(move || held.started())
        .await
        .unwrap()
}

/// The clock stands still until the process below git was seen, so the limit cannot pass before that.
#[tokio::test(start_paused = true)]
async fn a_run_past_its_limit_ends_what_the_program_started() {
    let held = Arc::new(HeldGit::waiting());
    let limit = Duration::from_secs(3600);
    let running = tokio::spawn(run(git(&held), None, limit));
    let pid = started(&held).await;
    assert!(is_alive(pid));
    // discipline-allow: test-wall-clock real children: the run must end long before they would by themselves
    let began = Instant::now();
    tokio::time::advance(limit).await;
    assert_eq!(running.await.unwrap().unwrap_err(), RunError::TimedOut);
    assert!(held.ends(pid), "a process outlived the run");
    // discipline-allow: test-wall-clock same bound
    assert!(began.elapsed() < Duration::from_secs(20));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_run_ends_what_the_program_started() {
    let held = Arc::new(HeldGit::waiting());
    let running = tokio::spawn(run(git(&held), None, Duration::from_secs(60)));
    let pid = started(&held).await;
    running.abort();
    let _ = running.await;
    assert!(held.ends(pid), "a process outlived the dropped run");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_program_leaves_running_goes_on_after_a_normal_exit() {
    let held = Arc::new(HeldGit::leaving(false));
    let output = run(git(&held), None, Duration::from_secs(60))
        .await
        .unwrap();
    assert_eq!(output.code, Some(0));
    let pid = started(&held).await;
    assert!(
        !held.ends(pid),
        "a normal exit ended what the program left running"
    );
}

/// The task that follows a program is dropped when the host's runtime ends.
#[test]
fn a_followed_program_ends_with_the_hosts_runtime() {
    let held = HeldGit::waiting();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let start = follow::Start {
        command: git(&held),
        input: String::new(),
        folder: Scratch::new().unwrap(),
        account: "windows-tree".into(),
        reserved: None,
        record: None,
        read_only: false,
    };
    let starting = runtime.spawn(follow::start(start));
    let pid = held.started();
    assert!(!starting.is_finished());
    // Bounded: a process that is left behind would hold a reader of the runtime.
    runtime.shutdown_timeout(Duration::from_secs(5));
    assert!(held.ends(pid), "a process outlived the host's runtime");
}

/// As git holds a pack it writes, and still does for a moment after it was ended.
#[test]
fn a_folder_with_a_file_in_use_goes_once_the_file_is_closed() {
    let scratch = Scratch::new().unwrap();
    let path = scratch.path().to_path_buf();
    let held = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(path.join("pack"))
        .unwrap();
    drop(scratch);
    assert!(path.join("pack").exists(), "Windows removed a file in use");
    drop(held);
    // discipline-allow: test-wall-clock bounded wait for the removal, which gives up after 5 s
    let deadline = Instant::now() + Duration::from_secs(10);
    while path.exists() {
        // discipline-allow: test-wall-clock same bounded wait
        assert!(Instant::now() < deadline, "the folder stayed");
        // discipline-allow: test-fixed-sleep poll interval of the bounded wait
        std::thread::sleep(Duration::from_millis(20));
    }
}
