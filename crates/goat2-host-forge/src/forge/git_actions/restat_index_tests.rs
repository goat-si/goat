//! PERF-P0-06 (at most two status scans at once, across worktrees) and PERF-P1-07 (status reads a
//! refreshed private copy of a stale index and never touches the real one).
use super::*;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

fn quote(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', "'\\''"))
}

fn write_wrapper(path: &Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Six worktrees read at once: every porcelain child waits for a release file, so without a limit
/// all six would be running together. The wrapper records how many were running at each start.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn status_scans_across_worktrees_stay_at_two() {
    let dir = tempfile::tempdir().unwrap();
    let active = dir.path().join("active");
    let starts = dir.path().join("starts");
    let release = dir.path().join("release");
    std::fs::create_dir(&active).unwrap();
    let wrapper = dir.path().join("git-wrapper");
    write_wrapper(
        &wrapper,
        &format!(
            r#"if [ "$1" = status ]; then
  : > {active}/"$$"; ls {active} | wc -l | tr -d ' ' >> {starts}
  while [ ! -e {release} ]; do sleep 0.01; done
  git "$@"; rc=$?; rm -f {active}/"$$"; exit $rc
fi
exec git "$@"
"#,
            active = quote(&active),
            starts = quote(&starts),
            release = quote(&release)
        ),
    );
    let git = Arc::new(Git::new(wrapper));
    let mut tasks = Vec::new();
    for i in 0..6 {
        let work = dir.path().join(format!("work{i}"));
        std::fs::create_dir(&work).unwrap();
        super::upstream_tests::run(&work, &["init", "--initial-branch=main"]);
        let git = git.clone();
        tasks.push(tokio::spawn(async move {
            read_git_status_with_options(&git, &work, GitStatusOptions::default()).await
        }));
    }
    let started = |n: usize| {
        std::fs::read_to_string(&starts)
            .unwrap_or_default()
            .lines()
            .count()
            >= n
    };
    // Wait (bounded) for two scans to be running, then give a third every chance to start.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !started(2) && Instant::now() < deadline {
        tokio::task::yield_now().await;
    }
    let two_running = started(2);
    // discipline-allow: test-fixed-sleep a window in which a third scan must NOT start; a pass never depends on it ending in time
    tokio::time::sleep(Duration::from_millis(500)).await;
    let before_release = std::fs::read_to_string(&starts).unwrap_or_default();
    std::fs::write(&release, "go").unwrap();
    for task in tasks {
        task.await.unwrap().unwrap();
    }
    let all = std::fs::read_to_string(&starts).unwrap();
    let most = all.lines().map(|l| l.parse::<usize>().unwrap()).max();
    eprintln!("porcelain starts before release: {before_release:?}; all: {all:?}");
    assert!(two_running, "two scans never ran together");
    assert_eq!(before_release.lines().count(), 2, "a third scan started");
    assert_eq!(all.lines().count(), 6, "every worktree was scanned");
    assert_eq!(most, Some(2), "more than two scans ran at once");
}

struct Repo {
    _dir: tempfile::TempDir,
    work: PathBuf,
    index: PathBuf,
    log: PathBuf,
    git: Git,
}

/// A repository whose index stat data is stale for every file (all touched after the index was
/// written, contents unchanged), with one modified, one staged and one untracked file. The wrapper
/// logs whether each porcelain read the real index or a copy.
fn stale_repo() -> Repo {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    super::upstream_tests::run(&work, &["init", "--initial-branch=main"]);
    for i in 0..40 {
        std::fs::write(work.join(format!("f{i}.txt")), format!("{i}\n")).unwrap();
    }
    super::upstream_tests::run(&work, &["add", "."]);
    super::upstream_tests::run(&work, &["commit", "-q", "-m", "init"]);
    std::fs::write(work.join("f1.txt"), "changed\n").unwrap();
    std::fs::write(work.join("f2.txt"), "staged\n").unwrap();
    super::upstream_tests::run(&work, &["add", "f2.txt"]);
    std::fs::write(work.join("u.txt"), "new\n").unwrap();
    let later = SystemTime::now() + Duration::from_secs(5);
    for i in 0..40 {
        std::fs::File::options()
            .write(true)
            .open(work.join(format!("f{i}.txt")))
            .unwrap()
            .set_modified(later)
            .unwrap();
    }
    let log = dir.path().join("log");
    let wrapper = dir.path().join("git-wrapper");
    write_wrapper(
        &wrapper,
        &format!(
            r#"if [ "$1" = status ]; then
  if [ -n "$GIT_INDEX_FILE" ]; then echo copy >> {log}; else echo real >> {log}; fi
fi
exec git "$@"
"#,
            log = quote(&log)
        ),
    );
    let work = std::fs::canonicalize(&work).unwrap();
    let index = std::fs::canonicalize(work.join(".git/index")).unwrap();
    status::EAGER_RESTAT.lock().unwrap().push(work.clone());
    Repo {
        _dir: dir,
        work,
        index,
        log,
        git: Git::new(wrapper),
    }
}

impl Repo {
    fn last_read(&self) -> String {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .last()
            .unwrap_or_default()
            .to_owned()
    }

    /// Wait (bounded) for the background refresh to install a copy of the current index.
    async fn wait_for_copy(&self) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        while restat_index::current_copy(&self.index).is_none() && Instant::now() < deadline {
            tokio::task::yield_now().await;
        }
        restat_index::current_copy(&self.index).is_some()
    }
}

fn paths(status: &GitStatusResult) -> Vec<&str> {
    status
        .working_tree
        .files
        .iter()
        .map(|f| f.path.as_str())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stale_index_is_read_through_a_refreshed_copy_and_never_written() {
    let repo = stale_repo();
    let real_before = std::fs::read(&repo.index).unwrap();
    let modified_before = std::fs::metadata(&repo.index).unwrap().modified().unwrap();

    let first = read_git_status(&repo.git, &repo.work).await.unwrap();
    assert_eq!(repo.last_read(), "real");
    assert!(repo.wait_for_copy().await, "no index copy was refreshed");
    let copy = restat_index::copy_path_for_tests(&repo.index).unwrap();
    assert_ne!(
        std::fs::read(&copy).unwrap(),
        real_before,
        "the copy's stat data was not refreshed"
    );

    let second = read_git_status(&repo.git, &repo.work).await.unwrap();
    assert_eq!(
        repo.last_read(),
        "copy",
        "the second read did not use the copy"
    );
    assert_eq!(first, second, "the copy changed the answer");
    assert_eq!(paths(&second), ["f1.txt", "f2.txt", "u.txt"]);
    assert_eq!(second.working_tree.insertions, 2);

    assert_eq!(std::fs::read(&repo.index).unwrap(), real_before);
    assert_eq!(
        std::fs::metadata(&repo.index).unwrap().modified().unwrap(),
        modified_before,
        "the real index was written"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_changed_real_index_retires_the_copy() {
    let repo = stale_repo();
    read_git_status(&repo.git, &repo.work).await.unwrap();
    assert!(repo.wait_for_copy().await, "no index copy was refreshed");

    // An agent stages a change: the real index is replaced, so the copy no longer describes it.
    std::fs::write(repo.work.join("f3.txt"), "agent\n").unwrap();
    super::upstream_tests::run(&repo.work, &["add", "f3.txt"]);
    let after = read_git_status(&repo.git, &repo.work).await.unwrap();
    assert_eq!(repo.last_read(), "real");
    assert_eq!(paths(&after), ["f1.txt", "f2.txt", "f3.txt", "u.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unreadable_copy_falls_back_to_the_real_index() {
    let repo = stale_repo();
    let first = read_git_status(&repo.git, &repo.work).await.unwrap();
    assert!(repo.wait_for_copy().await, "no index copy was refreshed");
    let copy = restat_index::copy_path_for_tests(&repo.index).unwrap();
    std::fs::write(&copy, b"not an index").unwrap();

    let second = read_git_status(&repo.git, &repo.work).await.unwrap();
    assert_eq!(first, second);
    let log = std::fs::read_to_string(&repo.log).unwrap();
    assert!(
        log.ends_with("copy\nreal\n"),
        "expected a failed copy read then the real index: {log:?}"
    );
    assert!(restat_index::copy_path_for_tests(&repo.index).is_none());
}

/// Timing on a real checkout (devlog): `GOAT2_RESTAT_BENCH_REPO=<worktree> cargo test -p
/// goat2-host-forge --lib restat_index_bench -- --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "measurement on a real checkout"]
async fn restat_index_bench() {
    let Some(repo) = std::env::var_os("GOAT2_RESTAT_BENCH_REPO") else {
        return;
    };
    let work = std::fs::canonicalize(PathBuf::from(repo)).unwrap();
    let index = std::fs::canonicalize(work.join(".git/index"))
        .or_else(|_| {
            let out = std::process::Command::new("git")
                .args(["rev-parse", "--path-format=absolute", "--git-path", "index"])
                .current_dir(&work)
                .output()
                .unwrap();
            std::fs::canonicalize(String::from_utf8_lossy(&out.stdout).trim())
        })
        .unwrap();
    let git = Git::default();
    let mut times = Vec::new();
    for _ in 0..8 {
        let started = Instant::now();
        read_git_status(&git, &work).await.unwrap();
        times.push((
            started.elapsed().as_millis(),
            restat_index::current_copy(&index).is_some(),
        ));
        // discipline-allow: test-fixed-sleep spacing of an ignored timing bench, no assertion depends on it
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
    eprintln!("read_git_status ms (copy present after the read): {times:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_copy_is_never_read_as_an_empty_index() {
    let repo = stale_repo();
    let first = read_git_status(&repo.git, &repo.work).await.unwrap();
    assert!(repo.wait_for_copy().await, "no index copy was refreshed");
    // A temp-folder cleaner removes the copy behind the host's back: git would read the missing
    // file as an empty index and report every tracked file deleted, with exit 0.
    let copy = restat_index::copy_path_for_tests(&repo.index).unwrap();
    std::fs::remove_file(&copy).unwrap();

    let second = read_git_status(&repo.git, &repo.work).await.unwrap();
    assert_eq!(first, second, "a missing copy changed the answer");
    assert!(restat_index::copy_path_for_tests(&repo.index).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retired_copy_stays_on_disk_while_a_read_holds_it() {
    let repo = stale_repo();
    read_git_status(&repo.git, &repo.work).await.unwrap();
    assert!(repo.wait_for_copy().await, "no index copy was refreshed");
    let held = restat_index::current_copy(&repo.index).unwrap();
    let path = held.path().to_owned();
    restat_index::forget(&repo.index);
    assert!(path.exists(), "a retired copy was removed under a read");
    assert!(held.intact());
    drop(held);
    assert!(!path.exists(), "the last holder did not remove the copy");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_copy_is_trusted_for_a_bounded_time_only() {
    let repo = stale_repo();
    read_git_status(&repo.git, &repo.work).await.unwrap();
    assert!(repo.wait_for_copy().await, "no index copy was refreshed");
    restat_index::expire_copy_for_tests(&repo.index);
    assert!(restat_index::current_copy(&repo.index).is_none());
    read_git_status(&repo.git, &repo.work).await.unwrap();
    assert_eq!(repo.last_read(), "real", "an expired copy was read");
    assert!(
        repo.wait_for_copy().await,
        "the expired copy was not refreshed again"
    );
}
