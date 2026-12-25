use std::process::{Command, Stdio};

use goat2_engine_api::vault_fence::fence_for_this_thread;
use goat2_host_kit::fenced_start::test_support::FakeFence;
use goat2_host_kit::process_bg::BgProcessStatus;

use super::super::tests::{RecordingSink, base_params};
use super::*;

fn thread() -> ThreadId {
    ThreadId::new("t1")
}

#[tokio::test]
async fn a_process_runs_behind_the_fence_and_is_asked_about_once() {
    let dir = tempfile::tempdir().unwrap();
    let (fence, _seen) = FakeFence::working().on_this_thread();
    let manager = BgProcessManager::new();
    let command = "echo \"fence:$TEST_BEHIND_THE_FENCE\"; echo problem >&2; cat; exit 3";
    let params = base_params(&dir, "t1", command, "k1");
    let sink = Arc::new(RecordingSink::default());
    let done = manager.start(sink, params).await.unwrap();
    assert_eq!(done.exit_code, Some(3));
    let output = done.output.unwrap();
    assert!(output.contains("fence:1") && output.contains("problem"));
    let folder = format!("{:?}", dir.path());
    assert_eq!(fence.asked().len(), 1);
    assert!(fence.asked()[0].contains(&folder), "{:?}", fence.asked());
    assert_eq!(fence.starts().len(), 1);
}

#[tokio::test]
async fn a_refused_process_is_an_error_and_never_on_the_list() {
    let dir = tempfile::tempdir().unwrap();
    let ran = dir.path().join("ran");
    for (fence, code) in [
        (
            FakeFence::refusing("installation_unusable"),
            "installation_unusable",
        ),
        (FakeFence::launcher_refuses(), "kernel_too_old"),
    ] {
        let (_fence, _seen) = fence.on_this_thread();
        let manager = BgProcessManager::new();
        for _ in 0..2 {
            // The second one shows that the first gave its key and its place back.
            let params = base_params(&dir, "t1", "touch ran", "k1");
            let sink = Arc::new(RecordingSink::default());
            let error = manager.start(sink, params).await.unwrap_err();
            assert_eq!(error.code, "spawn_failed");
            assert!(error.message.contains(code), "{}", error.message);
        }
        assert!(manager.list(&thread(), true).is_empty());
        assert!(manager.starting.lock().unwrap().is_empty());
        assert!(!ran.exists());
    }
}

#[tokio::test]
async fn a_stop_of_the_thread_reaches_a_process_that_waits_for_the_launcher() {
    for everything in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let launcher = "touch \"$here/waits\"; exec sleep 600";
        let (fence, _seen) = FakeFence::with_launcher(launcher).on_this_thread();
        let manager = BgProcessManager::new();
        let params = base_params(&dir, "t1", "touch ran", "k1");
        let start = manager.start(Arc::new(RecordingSink::default()), params);
        let stop = async {
            let waits = fence.folder().join("waits");
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !waits.exists() {
                // discipline-allow: test-wall-clock upper limit of a poll for the launcher's own sign that it runs
                assert!(
                    std::time::Instant::now() < until,
                    "the launcher never started"
                );
                // discipline-allow: test-fixed-sleep pause between two polls, bounded by the deadline above
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            if everything {
                manager.shutdown_all().await;
            } else {
                manager.end_thread(&thread()).await;
            }
        };
        let (started, ()) = tokio::join!(start, stop);
        let error = started.unwrap_err();
        assert_eq!(error.message, stopped_while_starting().message);
        assert!(manager.list(&thread(), true).is_empty());
        assert!(!dir.path().join("ran").exists());
    }
}

/// Its environment, input and process group, without a value of the environment.
const FACTS: &str = "env | sort | cksum; [ -c /dev/stdin ] && echo null; \
    [ \"$(/bin/ps -o pgid= -p $$ | tr -d ' ')\" = $$ ] && echo leads; echo 1; echo 2 >&2";

#[tokio::test]
async fn without_a_fence_a_process_starts_as_it_did_before() {
    use std::os::unix::process::CommandExt;
    let _none = fence_for_this_thread(None);
    let dir = tempfile::tempdir().unwrap();
    let manager = BgProcessManager::new();
    let params = base_params(&dir, "t1", FACTS, "k1");
    let sink = Arc::new(RecordingSink::default());
    let done = manager.start(sink, params).await.unwrap();
    assert_eq!(done.status, BgProcessStatus::Completed);

    let mut before = Command::new("/bin/sh");
    before.arg("-c").arg(FACTS).process_group(0);
    before.current_dir(dir.path()).stdin(Stdio::null());
    before
        .env_clear()
        .envs(std::env::vars_os().filter(|(key, _)| {
            !goat2_host_kit::process_bg::should_scrub_env_key(&key.to_string_lossy())
        }));
    let before = before.output().unwrap();
    let facts = String::from_utf8(before.stdout).unwrap();
    assert!(facts.ends_with("null\nleads\n1\n"), "{facts}");
    let output = done.output.unwrap();
    for line in facts.lines() {
        assert!(output.contains(line), "{line} is missing in {output}");
    }
}
