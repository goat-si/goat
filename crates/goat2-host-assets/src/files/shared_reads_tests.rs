//! Identical git reads asked at the same time share one, counted by process with git_probe.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use goat2_contracts::WorkspaceGitStatus;

use super::git_probe::{Hold, keep_answers, started};
use super::git_status::{READS, git_status};
use super::ignore_rules::{IgnoreCache, SETTINGS_READS, TOP_READS};
use super::list::list;

fn repo() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let git = |args: &[&str]| {
        let done = goat2_host_testkit::git()
            .args(args)
            .current_dir(&root)
            .status()
            .unwrap();
        assert!(done.success(), "git {args:?}");
    };
    git(&["init", "-q"]);
    std::fs::write(root.join(".gitignore"), "*.log\n").unwrap();
    std::fs::write(root.join("a.txt"), "a").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "init"]);
    std::fs::write(root.join("a.txt"), "changed").unwrap();
    std::fs::write(root.join("x.log"), "x").unwrap();
    (dir, root)
}

/// Waits for a state the test itself caused (bounded only so a failure ends).
fn until(what: impl Fn() -> bool) {
    let began = Instant::now();
    while !what() {
        assert!(began.elapsed().as_secs() < 60, "the state is never reached");
        std::thread::yield_now();
    }
}

fn statuses(root: &Path) -> usize {
    let lines = started(root);
    lines.iter().filter(|l| l.contains(" status ")).count()
}

#[test]
fn eight_concurrent_status_calls_read_at_most_twice() {
    let (_dir, root) = repo();
    let cwd = root.to_str().unwrap();
    let alone = git_status(cwd).unwrap();
    let one = started(&root).len();
    let hold = Hold::new(&root);
    std::thread::scope(|scope| {
        let calls: Vec<_> = (0..8).map(|_| scope.spawn(|| git_status(cwd))).collect();
        until(|| hold.reached() == 8 || READS.callers(&root) == 8);
        hold.open();
        for call in calls {
            assert_eq!(call.join().unwrap().unwrap(), alone);
        }
    });
    println!(
        "git processes: one status {one}, eight at once {}",
        started(&root).len() - one
    );
    let reads = statuses(&root) - 1;
    assert!(
        reads <= 2,
        "eight concurrent calls ran {reads} status reads"
    );
}

#[test]
fn a_status_asked_after_a_change_sees_it_while_an_older_read_runs() {
    let (_dir, root) = repo();
    let cwd = root.to_str().unwrap();
    let hold = Hold::new(&root);
    std::thread::scope(|scope| {
        let older = scope.spawn(|| git_status(cwd));
        until(|| hold.reached() == 1);
        std::fs::write(root.join("late.txt"), "late").unwrap();
        let newer = scope.spawn(|| git_status(cwd));
        until(|| hold.reached() == 2 || READS.callers(&root) == 2);
        hold.open();
        older.join().unwrap().unwrap();
        let newer = newer.join().unwrap().unwrap();
        assert!(
            newer
                .entries
                .iter()
                .any(|e| e.path == "late.txt" && e.status == WorkspaceGitStatus::Untracked)
        );
    });
    // The newer call read for itself instead of taking the older answer.
    assert_eq!(statuses(&root), 2);
}

#[test]
fn a_failed_status_is_not_kept() {
    let (_dir, root) = repo();
    let cwd = root.to_str().unwrap();
    let index = root.join(".git/index");
    let good = std::fs::read(&index).unwrap();
    std::fs::write(&index, "not an index").unwrap();
    assert_eq!(git_status(cwd).unwrap_err().reason(), "git_status_failed");
    std::fs::write(&index, good).unwrap();
    assert_eq!(git_status(cwd).unwrap().entries.len(), 1);
}

#[test]
fn four_cold_listings_start_at_most_four_git_processes() {
    let (_dir, root) = repo();
    let cwd = root.to_str().unwrap();
    keep_answers(&root, Duration::MAX);
    let hold = Hold::new(&root);
    std::thread::scope(|scope| {
        let calls: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| list(&IgnoreCache::default(), cwd, "").unwrap()))
            .collect();
        until(|| hold.reached() == 4 || TOP_READS.callers(&root) == 4);
        hold.open();
        for call in calls {
            let listing = call.join().unwrap();
            let ignored = |name: &str| {
                let entry = listing.entries.iter().find(|e| e.path == name).unwrap();
                entry.ignored
            };
            assert_eq!((ignored("x.log"), ignored("a.txt")), (Some(true), None));
        }
    });
    let cold = started(&root).len();
    println!("git processes: four cold listings at once {cold}");
    assert!(cold <= 4, "four cold listings started {cold} git processes");
    list(&IgnoreCache::default(), cwd, "").unwrap();
    assert_eq!(started(&root).len(), cold, "a warm listing starts none");
    assert_eq!(SETTINGS_READS.callers(&root), 0);
    // Once the kept answers are too old, git is asked again.
    keep_answers(&root, Duration::ZERO);
    list(&IgnoreCache::default(), cwd, "").unwrap();
    assert_eq!(
        started(&root).len(),
        2 * cold,
        "old answers are asked again"
    );
}
