//! The capture's filesystem steps (index metadata, copy, timestamps) run off the async worker, and a
//! capture dropped during the index copy leaves no private index behind.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::io_probe;
use super::{CaptureInput, capture, diff_working_tree_paths, review_snapshots};

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .args([
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A repository with one commit and an edit, under a canonical path (git reports canonical paths, on Windows
/// without the verbatim prefix).
fn repo() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().canonicalize().unwrap();
    let repo = goat2_engine_api::verbatim::plain_path(&real).join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "base"]);
    std::fs::write(repo.join("a.txt"), "two\n").unwrap();
    (dir, repo)
}

fn input(cwd: &Path) -> CaptureInput<'_> {
    CaptureInput {
        cwd,
        publish_ref: None,
        message_ref: "refs/goat/test",
        previous_checkpoint_ref: None,
        run_id: None,
        start_turn: None,
    }
}

/// Every expected step ran under `repo`, and none ran on the calling current-thread runtime's
/// worker (the test thread).
fn assert_off_worker(repo: &Path, expected: &[&str]) {
    let worker = std::thread::current().id();
    let hits = io_probe::hits_under(repo);
    for step in expected {
        assert!(
            hits.iter().any(|h| h.step == *step),
            "step {step} never ran: {hits:?}"
        );
    }
    let on_worker: Vec<_> = hits.iter().filter(|h| h.thread == worker).collect();
    assert!(
        on_worker.is_empty(),
        "filesystem steps ran on the async worker thread: {on_worker:?}"
    );
}

/// Private index files (and their locks) left in the repository's git folder.
fn temp_indexes(repo: &Path) -> Vec<String> {
    std::fs::read_dir(repo.join(".git"))
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("goat-"))
        .collect()
}

#[tokio::test]
async fn capture_index_reuse_runs_off_the_async_worker() {
    let (_dir, repo) = repo();
    capture(input(&repo)).await.unwrap();
    assert_off_worker(&repo, &["metadata", "copy", "set_mtime"]);
    assert!(temp_indexes(&repo).is_empty(), "{:?}", temp_indexes(&repo));
}

#[tokio::test]
async fn safety_diff_index_reuse_runs_off_the_async_worker() {
    let (_dir, repo) = repo();
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let (paths, truncated) = diff_working_tree_paths(&repo, head.trim()).await.unwrap();
    assert_eq!((paths, truncated), (vec!["a.txt".to_owned()], false));
    assert_off_worker(&repo, &["metadata", "copy", "set_mtime"]);
    assert!(temp_indexes(&repo).is_empty(), "{:?}", temp_indexes(&repo));
}

#[tokio::test]
async fn review_snapshot_index_copy_runs_off_the_async_worker() {
    let (_dir, repo) = repo();
    review_snapshots(&repo, true).await.unwrap();
    assert_off_worker(&repo, &["metadata", "copy", "set_mtime"]);
    assert!(temp_indexes(&repo).is_empty(), "{:?}", temp_indexes(&repo));
}

/// A capture dropped (as a baseline timeout drops it) while its index copy waits on the blocking
/// pool: the copy still runs afterwards, and the private index it writes is removed once it ends.
#[test]
fn capture_dropped_during_index_copy_leaves_no_private_index() {
    let (_dir, repo) = repo();
    let (entered, release) = io_probe::gate(&repo, "copy");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let reached = tokio::task::spawn_blocking(move || {
            entered.recv_timeout(Duration::from_secs(10)).is_ok()
        });
        tokio::select! {
            done = capture(input(&repo)) => panic!("capture finished past the held copy: {done:?}"),
            reached = reached => assert!(reached.unwrap(), "the index copy was never reached"),
        }
    });
    // The capture future is dropped and the copy has not run yet. Let it run, then wait for the
    // blocking pool (dropping a runtime waits for its blocking tasks).
    release.send(()).unwrap();
    drop(rt);
    assert!(
        io_probe::hits_under(&repo).iter().any(|h| h.step == "copy"),
        "the held copy did not run"
    );
    assert!(temp_indexes(&repo).is_empty(), "{:?}", temp_indexes(&repo));
}
