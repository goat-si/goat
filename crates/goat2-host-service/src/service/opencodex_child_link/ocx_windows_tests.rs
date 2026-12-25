//! Windows: what a stopped `ocx-child` leaves running. A command file stands in for it and starts this test binary
//! again ([fake_ocx_child]), as a launcher on PATH starts the real program.

use std::io;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::opencodex_child_link::OpenCodexLinkKey;
use goat2_engine_api::windows_process::{is_alive, terminate_if};

use super::{Connect, End, attach, connect_status, detach};
use crate::service::windows_detached::CREATE_BREAKAWAY_FROM_JOB;

const DIR: &str = "OCX_FAKE_DIR";
const VERB: &str = "OCX_FAKE_VERB";
/// The process the stand-in started, or REFUSED.
const STARTED: &str = "started";
const REFUSED: &str = "refused";
/// A file that makes the stand-in's attach start an ordinary process and stay, as every other command does.
const STAY: &str = "stay";

fn ping(flags: u32) -> io::Result<std::process::Child> {
    Command::new("ping")
        .args(["-n", "60", "127.0.0.1"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(flags)
        .spawn()
}

struct Fake {
    dir: tempfile::TempDir,
}

impl Fake {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let script = format!(
            "@echo off\r\nset {DIR}={}\r\nset {VERB}=%1\r\n\"{}\" {}::fake_ocx_child --exact --ignored --test-threads=1 >nul\r\n",
            dir.path().display(),
            crate::test_self_exe().display(),
            module_path!().split_once("::").unwrap().1,
        );
        std::fs::write(dir.path().join("ocx-child.cmd"), script).unwrap();
        Self { dir }
    }

    fn program(&self) -> PathBuf {
        self.dir.path().join("ocx-child.cmd")
    }

    fn answer(&self) -> Option<String> {
        std::fs::read_to_string(self.dir.path().join(STARTED)).ok()
    }

    /// Blocks until the stand-in's own process runs (at most 30 s) and answers its process id.
    fn started(&self) -> u32 {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(answer) = self.answer() {
                return answer.parse().unwrap();
            }
            // discipline-allow: test-wall-clock bounded wait for a real child to show that it runs
            assert!(Instant::now() < deadline, "the stand-in did not start");
            // discipline-allow: test-fixed-sleep poll interval of the bounded wait for a real child
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Fake {
    /// A failed test leaves nothing behind.
    fn drop(&mut self) {
        if let Some(pid) = self.answer().and_then(|answer| answer.parse().ok()) {
            end(pid);
        }
    }
}

fn end(pid: u32) {
    terminate_if(pid, |process| {
        (process.image.file_name()).is_some_and(|name| name.eq_ignore_ascii_case("ping.exe"))
    });
}

/// Whether process pid ends within 5 s.
fn ends(pid: u32) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while is_alive(pid) {
        if Instant::now() >= deadline {
            return false;
        }
        // discipline-allow: test-fixed-sleep poll interval of the bounded wait for a real child
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

async fn started(fake: &Arc<Fake>) -> u32 {
    let fake = Arc::clone(fake);
    tokio::task::spawn_blocking(move || fake.started())
        .await
        .unwrap()
}

#[test]
#[ignore = "the program the other tests start as ocx-child"]
fn fake_ocx_child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let attach = std::env::var(VERB).expect(VERB) == "attach" && !dir.join(STAY).exists();
    // As the real attach starts its daemon.
    let child = ping(if attach { CREATE_BREAKAWAY_FROM_JOB } else { 0 });
    let answer = match &child {
        Ok(child) => child.id().to_string(),
        Err(_) => REFUSED.to_owned(),
    };
    std::fs::write(dir.join("next"), answer).unwrap();
    std::fs::rename(dir.join("next"), dir.join(STARTED)).unwrap();
    if !attach {
        let _ = child.unwrap().wait();
    }
}

/// The clock stands still until the process was seen, so the limit cannot pass before that.
#[tokio::test(start_paused = true)]
async fn a_status_past_its_limit_leaves_nothing_running() {
    let fake = Arc::new(Fake::new());
    let limit = Duration::from_secs(3600);
    let asked = tokio::spawn({
        let program = fake.program();
        async move { connect_status(&program, limit).await }
    });
    let pid = started(&fake).await;
    assert!(is_alive(pid));
    let began = Instant::now();
    tokio::time::advance(limit).await;
    assert_eq!(asked.await.unwrap(), Connect::Unknown);
    assert!(ends(pid), "a process outlived the status question");
    assert!(began.elapsed() < Duration::from_secs(20));
}

#[tokio::test(start_paused = true)]
async fn a_detach_past_its_limit_leaves_nothing_running() {
    let fake = Arc::new(Fake::new());
    let limit = Duration::from_secs(3600);
    let asked = tokio::spawn({
        let program = fake.program();
        async move { detach(&program, "lnk_00000000000000ab", limit).await }
    });
    let pid = started(&fake).await;
    assert!(is_alive(pid));
    let began = Instant::now();
    tokio::time::advance(limit).await;
    assert_eq!(asked.await.unwrap(), End::TimedOut);
    assert!(ends(pid), "a process outlived the detach");
    assert!(began.elapsed() < Duration::from_secs(20));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_detach_leaves_nothing_running() {
    let fake = Arc::new(Fake::new());
    let asked = tokio::spawn({
        let program = fake.program();
        async move {
            let limit = Duration::from_secs(60);
            detach(&program, "lnk_00000000000000ab", limit).await
        }
    });
    let pid = started(&fake).await;
    asked.abort();
    let _ = asked.await;
    assert!(ends(pid), "a process outlived the dropped detach");
}

/// Holds whatever job is around the test: a job of GOAT's would end the process with the dropped call.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn attach_runs_in_no_job_of_its_own() {
    let fake = Arc::new(Fake::new());
    std::fs::write(fake.dir.path().join(STAY), "").unwrap();
    let asked = tokio::spawn({
        let program = fake.program();
        async move { attach_with(&program).await }
    });
    let pid = started(&fake).await;
    asked.abort();
    let _ = asked.await;
    assert!(!ends(pid), "a job ended what attach had started");
}

async fn attach_with(program: &std::path::Path) -> End {
    let key = OpenCodexLinkKey::parse(format!("ocx_data_{}", "0".repeat(40))).unwrap();
    let limit = Duration::from_secs(60);
    attach(program, "lnk_00000000000000ab", "key_1", &key, 4510, limit).await
}

/// The daemon asks to leave every job, and a job that does not allow it refuses the start. So attach runs in no job
/// of its own: a job of GOAT's here would make every attach fail. cargo test runs tests in such a job, so this one says
/// something only when the test program is started directly. attach_runs_in_no_job_of_its_own holds under cargo too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn attach_lets_the_daemon_start_and_stay() {
    // What a job around the test itself refuses says nothing about attach.
    match ping(CREATE_BREAKAWAY_FROM_JOB) {
        Ok(mut allowed) => {
            allowed.kill().unwrap();
            allowed.wait().unwrap();
        }
        Err(error) => {
            eprintln!("NOT RUN: the job of this test refuses breakaway ({error})");
            return;
        }
    }
    let fake = Fake::new();
    assert_eq!(attach_with(&fake.program()).await, End::Exited(Some(0)));
    let answer = fake.answer().unwrap();
    assert_ne!(
        answer, REFUSED,
        "attach runs in a job that keeps its daemon"
    );
    assert!(
        !ends(answer.parse().unwrap()),
        "the daemon ended with attach"
    );
}
