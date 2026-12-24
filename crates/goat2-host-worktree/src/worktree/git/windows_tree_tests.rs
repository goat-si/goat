//! Windows: a stopped git run ends the real git below the wrapper on PATH before its repository lock goes.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use goat2_engine_api::windows_process::Watch;
use goat2_host_testkit::held_git::HeldGit;

use super::{CancellationToken, Git, GitFailureReason, GitOptions};

/// A lock that says, when it goes, whether the process below git still ran.
struct Lock {
    process: Arc<OnceLock<Watch>>,
    went: Sender<bool>,
}

impl Drop for Lock {
    fn drop(&mut self) {
        let running = self.process.get().is_none_or(|process| !process.gone());
        let _ = self.went.send(running);
    }
}

fn lock() -> (Arc<OnceLock<Watch>>, Arc<Lock>, Receiver<bool>) {
    let process = Arc::new(OnceLock::new());
    let (went, seen) = channel();
    let lock = Arc::new(Lock {
        process: Arc::clone(&process),
        went,
    });
    (process, lock, seen)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_run_ends_git_before_its_lock_goes() {
    let held = Arc::new(HeldGit::waiting());
    let (process, lock, seen) = lock();
    let cancel = CancellationToken::new();
    let run = tokio::spawn({
        let (held, cancel) = (Arc::clone(&held), cancel.clone());
        async move {
            let options = GitOptions {
                timeout: Some(Duration::from_secs(60)),
                cancel: Some(cancel),
                hold_until_exit: Some(lock),
                ..Default::default()
            };
            Git::default()
                .run("test.held", held.dir(), &held.args(), options)
                .await
        }
    });
    process.set(Watch::open(held.started()).unwrap()).unwrap();
    cancel.cancel();
    let error = run.await.unwrap().unwrap_err();
    assert_eq!(error.reason, GitFailureReason::Cancelled);
    let running = seen.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(!running, "the lock went while git still ran");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dropped_run_ends_git_before_its_lock_goes() {
    let held = Arc::new(HeldGit::waiting());
    let (process, lock, seen) = lock();
    let run = tokio::spawn({
        let held = Arc::clone(&held);
        async move {
            let options = GitOptions {
                timeout: Some(Duration::from_secs(60)),
                hold_until_exit: Some(lock),
                ..Default::default()
            };
            Git::default()
                .run("test.held", held.dir(), &held.args(), options)
                .await
        }
    });
    process.set(Watch::open(held.started()).unwrap()).unwrap();
    run.abort();
    let _ = run.await;
    let running = seen.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(!running, "the lock went while git still ran");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_git_leaves_running_goes_on_after_a_normal_exit() {
    let held = HeldGit::leaving(false);
    let out = Git::default()
        .run("test.held", held.dir(), &held.args(), GitOptions::default())
        .await
        .unwrap();
    assert!(out.success());
    let pid = held.started();
    assert!(!held.ends(pid), "a normal exit ended what git left running");
}
