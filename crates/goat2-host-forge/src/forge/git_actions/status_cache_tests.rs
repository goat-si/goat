//! PR-064: warm status reads reuse the repository root and index path from `git rev-parse`, and
//! drop them as soon as the folder's repository changes.

use super::*;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

/// A Git that logs each `rev-parse --git-path` (the root and index lookup) before running it.
fn counting_git(dir: &Path) -> (Arc<Git>, PathBuf) {
    let counter = dir.join("rev-parse-count");
    let wrapper = dir.join("git-wrapper");
    let quoted = format!("'{}'", counter.display().to_string().replace('\'', "'\\''"));
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nif [ \"$1\" = rev-parse ] && [ \"$2\" = --git-path ]; then printf 'x\\n' >> {quoted}; fi\nexec git \"$@\"\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    (Arc::new(Git::new(wrapper)), counter)
}

fn lookups(counter: &Path) -> usize {
    std::fs::read_to_string(counter).map_or(0, |s| s.lines().count())
}

async fn status(git: &Git, cwd: &Path) -> GitStatusResult {
    read_git_status_with_options(git, cwd, GitStatusOptions::default())
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn warm_status_reads_reuse_the_repository_paths() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    super::upstream_tests::run(&work, &["init", "--initial-branch=main"]);
    let (git, counter) = counting_git(dir.path());
    for _ in 0..3 {
        assert!(status(&git, &work).await.is_repo);
    }
    assert_eq!(
        lookups(&counter),
        1,
        "one root and index lookup for three reads"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_repository_created_below_the_cached_root_is_found() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    let inner = work.join("inner");
    std::fs::create_dir_all(&inner).unwrap();
    super::upstream_tests::run(&work, &["init", "--initial-branch=main"]);
    let (git, counter) = counting_git(dir.path());
    assert!(status(&git, &inner).await.is_repo);
    super::upstream_tests::run(&inner, &["init", "--initial-branch=inner"]);
    let after = status(&git, &inner).await;
    assert_eq!(
        lookups(&counter),
        2,
        "the new .git below the root drops the cached paths"
    );
    assert_eq!(after.ref_name.as_deref(), Some("inner"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removed_repository_reads_as_not_a_repository() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    super::upstream_tests::run(&work, &["init", "--initial-branch=main"]);
    let (git, _) = counting_git(dir.path());
    assert!(status(&git, &work).await.is_repo);
    std::fs::remove_dir_all(work.join(".git")).unwrap();
    assert!(!status(&git, &work).await.is_repo);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_becomes_a_repository_is_seen_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let (git, _) = counting_git(dir.path());
    assert!(!status(&git, &work).await.is_repo);
    super::upstream_tests::run(&work, &["init", "--initial-branch=main"]);
    assert!(status(&git, &work).await.is_repo);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retargeted_symlink_reads_its_new_repository() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    std::fs::create_dir_all(a.join("sub")).unwrap();
    std::fs::create_dir_all(b.join("sub")).unwrap();
    super::upstream_tests::run(&a, &["init", "--initial-branch=branch-a"]);
    super::upstream_tests::run(&b, &["init", "--initial-branch=branch-b"]);
    let link = dir.path().join("link");
    symlink(a.join("sub"), &link).unwrap();
    let (git, _) = counting_git(dir.path());
    assert_eq!(
        status(&git, &link).await.ref_name.as_deref(),
        Some("branch-a")
    );
    std::fs::remove_file(&link).unwrap();
    symlink(b.join("sub"), &link).unwrap();
    assert_eq!(
        status(&git, &link).await.ref_name.as_deref(),
        Some("branch-b")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retargeted_git_file_drops_the_cached_paths() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    super::upstream_tests::run(&a, &["init", "--initial-branch=branch-a"]);
    super::upstream_tests::run(&b, &["init", "--initial-branch=branch-b"]);
    let work = dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    let point = |gitdir: &Path| {
        std::fs::write(
            work.join(".git"),
            format!("gitdir: {}\n", gitdir.join(".git").display()),
        )
        .unwrap();
    };
    point(&a);
    let (git, counter) = counting_git(dir.path());
    assert_eq!(
        status(&git, &work).await.ref_name.as_deref(),
        Some("branch-a")
    );
    point(&b);
    assert_eq!(
        status(&git, &work).await.ref_name.as_deref(),
        Some("branch-b")
    );
    assert_eq!(
        lookups(&counter),
        2,
        "a changed .git file is looked up again"
    );
}

/// Times 200 warm reads with and without the reused paths:
/// `cargo test -p goat2-host-forge --lib status_cache_tests::warm_read_cost -- --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "timing benchmark, run by hand"]
async fn warm_read_cost_with_and_without_reused_paths() {
    for reuse in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("work");
        std::fs::create_dir(&work).unwrap();
        super::upstream_tests::run(&work, &["init", "--initial-branch=main"]);
        if !reuse {
            super::status::UNCACHED_PATHS
                .lock()
                .unwrap()
                .push(dir.path().to_path_buf());
        }
        let git = Git::new(PathBuf::from("git"));
        status(&git, &work).await;
        let started = std::time::Instant::now();
        for _ in 0..200 {
            status(&git, &work).await;
        }
        println!(
            "200 warm reads, reused paths {reuse}: {:?}",
            started.elapsed()
        );
    }
}
