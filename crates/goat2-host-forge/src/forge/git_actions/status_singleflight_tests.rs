use super::*;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::time::{Duration, Instant};

// The wrapper records categories only. Each porcelain child waits until the test releases it,
// so all callers have an in-flight status read at the same time.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_same_worktree_status_shares_porcelain_child() {
    let dir = tempfile::tempdir().unwrap();
    // These tests use each root lookup as the sign that a reader started.
    super::status::UNCACHED_PATHS
        .lock()
        .unwrap()
        .push(dir.path().to_path_buf());
    let work = dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    super::upstream_tests::run(&work, &["init", "--initial-branch=main"]);
    let counter = dir.path().join("count");
    let roots = dir.path().join("roots");
    let release = dir.path().join("release");
    std::fs::create_dir(&roots).unwrap();
    let wrapper = dir.path().join("git-wrapper");
    let quote = |path: &Path| format!("'{}'", path.display().to_string().replace('\'', "'\\''"));
    std::fs::write(&wrapper, format!(r##"#!/bin/sh
case "$1" in
  status) printf 'status\n' >> {counter}; while [ ! -e {release} ]; do sleep 0.01; done ;;
  *) printf 'other\n' >> {counter}; if [ "$1" = rev-parse ] && [ "$2" = --git-path ]; then : > {roots}/"$$"; fi ;;
esac
exec git "$@"
"##, counter = quote(&counter), release = quote(&release), roots = quote(&roots))).unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let git = Arc::new(Git::new(wrapper));
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let git = git.clone();
        let work = work.clone();
        tasks.push(tokio::spawn(async move {
            read_git_status_with_options(&git, &work, GitStatusOptions::default()).await
        }));
    }

    // Wait for a child readiness marker before starting the bounded coordination deadline.
    let ready_deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::read_dir(&roots).unwrap().next().is_none() && Instant::now() < ready_deadline {
        tokio::task::yield_now().await;
    }
    let ready = std::fs::read_dir(&roots).unwrap().next().is_some();
    let deadline = Instant::now() + Duration::from_secs(10);
    while (std::fs::read_dir(&roots).unwrap().count() < 8
        || !std::fs::read_to_string(&counter)
            .unwrap_or_default()
            .lines()
            .any(|line| line == "status"))
        && Instant::now() < deadline
    {
        tokio::task::yield_now().await;
    }
    let root_count = std::fs::read_dir(&roots).unwrap().count();
    // Always release and join children, even when coordination fails.
    std::fs::write(&release, "release").unwrap();
    for task in tasks {
        task.await.unwrap().unwrap();
    }
    assert!(ready, "root discovery did not start");
    assert_eq!(root_count, 8, "callers did not all reach root discovery");
    let counts = std::fs::read_to_string(counter).unwrap();
    let total = counts.lines().count();
    let statuses = counts.lines().filter(|line| *line == "status").count();
    eprintln!("git children: total={total}, porcelain={statuses}");
    assert_eq!(
        statuses, 1,
        "concurrent reads should share one porcelain child"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mixed_options_alias_and_subdirectory_share_porcelain() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    // These tests use each root lookup as the sign that a reader started.
    super::status::UNCACHED_PATHS
        .lock()
        .unwrap()
        .push(dir.path().to_path_buf());
    let work = dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    super::upstream_tests::run(&work, &["init", "--initial-branch=main"]);
    std::fs::create_dir(work.join("sub")).unwrap();
    std::fs::write(work.join("sub/new.txt"), "new\n").unwrap();
    let alias = dir.path().join("alias");
    symlink(&work, &alias).unwrap();

    let ready = dir.path().join("ready");
    let release = dir.path().join("release");
    let count = dir.path().join("count");
    let roots = dir.path().join("roots");
    std::fs::create_dir(&roots).unwrap();
    let quote = |path: &Path| format!("'{}'", path.display().to_string().replace('\'', "'\\''"));
    let wrapper = dir.path().join("git-wrapper");
    std::fs::write(&wrapper, format!(r##"#!/bin/sh
case "$1" in
  status) printf 'status\n' >> {count}; : > {ready}; while [ ! -e {release} ]; do sleep 0.01; done ;;
  rev-parse) if [ "$2" = --git-path ]; then : > {roots}/"$$"; fi ;;
esac
exec git "$@"
"##, count = quote(&count), ready = quote(&ready), release = quote(&release), roots = quote(&roots))).unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let git = Arc::new(Git::new(wrapper));
    let paths = [
        work.clone(),
        alias.clone(),
        work.join("sub"),
        alias.join("sub"),
    ];
    let mut tasks = Vec::new();
    for i in 0..8 {
        let git = git.clone();
        let cwd = paths[i % paths.len()].clone();
        tasks.push(tokio::spawn(async move {
            let include_branch_changes = i % 2 == 1;
            let result = read_git_status_with_options(
                &git,
                &cwd,
                GitStatusOptions {
                    include_branch_changes,
                },
            )
            .await;
            (include_branch_changes, result)
        }));
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while (!ready.exists() || std::fs::read_dir(&roots).unwrap().count() < 8)
        && Instant::now() < deadline
    {
        tokio::task::yield_now().await;
    }
    let started = ready.exists();
    let root_count = std::fs::read_dir(&roots).unwrap().count();
    std::fs::write(&release, "release").unwrap();
    let mut results = Vec::new();
    for task in tasks {
        results.push(task.await.unwrap());
    }
    assert!(started, "porcelain did not start");
    assert_eq!(root_count, 8, "callers did not all reach root discovery");
    for (include_branch_changes, result) in results {
        let result = result.unwrap();
        assert_eq!(result.branch_changes.is_some(), include_branch_changes);
        assert!(
            result
                .working_tree
                .files
                .iter()
                .any(|file| file.path == "sub/" || file.path == "sub/new.txt")
        );
    }
    assert_eq!(std::fs::read_to_string(count).unwrap().lines().count(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn linked_worktrees_have_independent_status_and_reads_are_fresh() {
    let dir = tempfile::tempdir().unwrap();
    // These tests use each root lookup as the sign that a reader started.
    super::status::UNCACHED_PATHS
        .lock()
        .unwrap()
        .push(dir.path().to_path_buf());
    let work = dir.path().join("work");
    let linked = dir.path().join("linked");
    std::fs::create_dir(&work).unwrap();
    super::upstream_tests::run(&work, &["init", "--initial-branch=main"]);
    super::upstream_tests::run(&work, &["commit", "--allow-empty", "-m", "initial"]);
    super::upstream_tests::run(
        &work,
        &["worktree", "add", "-b", "other", linked.to_str().unwrap()],
    );
    std::fs::write(work.join("first.txt"), "first\n").unwrap();
    std::fs::write(linked.join("second.txt"), "second\n").unwrap();
    let git = Git::default();
    let (first, second) =
        tokio::join!(read_git_status(&git, &work), read_git_status(&git, &linked));
    let first = first.unwrap();
    let second = second.unwrap();
    assert_eq!(first.ref_name.as_deref(), Some("main"));
    assert_eq!(second.ref_name.as_deref(), Some("other"));
    assert_eq!(
        first
            .working_tree
            .files
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        ["first.txt"]
    );
    assert_eq!(
        second
            .working_tree
            .files
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        ["second.txt"]
    );
    std::fs::write(work.join("later.txt"), "later\n").unwrap();
    let fresh = read_git_status(&git, &work).await.unwrap();
    assert_eq!(
        fresh
            .working_tree
            .files
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        ["first.txt", "later.txt"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_passive_reader_does_not_overlap_porcelain_children() {
    let dir = tempfile::tempdir().unwrap();
    // These tests use each root lookup as the sign that a reader started.
    super::status::UNCACHED_PATHS
        .lock()
        .unwrap()
        .push(dir.path().to_path_buf());
    let work = dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    super::upstream_tests::run(&work, &["init", "--initial-branch=main"]);
    let ready = dir.path().join("ready");
    let release = dir.path().join("release");
    let first_pid = dir.path().join("first-pid");
    let overlap = dir.path().join("overlap");
    let roots = dir.path().join("roots");
    std::fs::create_dir(&roots).unwrap();
    let quote = |path: &Path| format!("'{}'", path.display().to_string().replace('\'', "'\\''"));
    let wrapper = dir.path().join("git-wrapper");
    std::fs::write(
        &wrapper,
        format!(
            r##"#!/bin/sh
case "$1" in
  status)
    if [ -e {ready} ]; then
      if kill -0 "$(cat {first_pid})" 2>/dev/null; then : > {overlap}; fi
    else
      printf '%s' "$$" > {first_pid}; : > {ready}
    fi
    while [ ! -e {release} ]; do sleep 0.01; done ;;
  rev-parse) if [ "$2" = --git-path ]; then : > {roots}/"$$"; fi ;;
esac
exec git "$@"
"##,
            first_pid = quote(&first_pid),
            overlap = quote(&overlap),
            ready = quote(&ready),
            release = quote(&release),
            roots = quote(&roots)
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let git = Arc::new(Git::new(wrapper));
    let first = {
        let git = git.clone();
        let work = work.clone();
        tokio::spawn(async move {
            read_git_status_with_options(&git, &work, GitStatusOptions::default()).await
        })
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready.exists() && Instant::now() < deadline {
        tokio::task::yield_now().await;
    }
    let started = ready.exists();
    first.abort();
    let _ = first.await;
    let second = {
        let git = git.clone();
        let work = work.clone();
        tokio::spawn(async move {
            read_git_status_with_options(&git, &work, GitStatusOptions::default()).await
        })
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::read_dir(&roots).unwrap().count() < 2 && Instant::now() < deadline {
        tokio::task::yield_now().await;
    }
    let roots_started = std::fs::read_dir(&roots).unwrap().count();
    std::fs::write(&release, "release").unwrap();
    second.await.unwrap().unwrap();
    assert!(started, "first porcelain did not start");
    assert_eq!(
        roots_started, 2,
        "second reader did not reach root discovery"
    );
    assert!(
        !overlap.exists(),
        "porcelain children overlapped after cancellation"
    );
}
