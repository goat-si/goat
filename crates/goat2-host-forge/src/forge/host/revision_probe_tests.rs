//! The PR sync sweep's revision probe (`ForgeHost::discovery_revision`) answers an unchanged
//! repository from its fingerprint without starting git (revision_probe.rs), and starts git again
//! as soon as anything the answer is read from moves.

use super::*;
use crate::worktree::git::spawn_log;

fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .args([
            "-c",
            "user.name=GOAT Test",
            "-c",
            "user.email=test@example.invalid",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

/// The revision probes git started in `dir` so far.
fn probes(dir: &Path) -> usize {
    spawn_log::under_by(dir)
        .into_iter()
        .filter(|(operation, _)| operation.starts_with("read discovery"))
        .count()
}

fn repo_with_upstream() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    git_in(path, &["init", "-q", "-b", "main"]);
    git_in(path, &["commit", "-q", "--allow-empty", "-m", "one"]);
    git_in(
        path,
        &[
            "remote",
            "add",
            "origin",
            "https://example.invalid/repo.git",
        ],
    );
    git_in(path, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git_in(path, &["branch", "--set-upstream-to=origin/main"]);
    dir
}

fn forge(data: &tempfile::TempDir) -> Arc<ForgeHost> {
    ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig::default()),
        None,
    )
}

#[tokio::test]
async fn an_unchanged_repository_is_answered_without_starting_git() {
    let repo = repo_with_upstream();
    let data = tempfile::tempdir().unwrap();
    let host = forge(&data);
    let head = git_in(repo.path(), &["rev-parse", "HEAD"]);

    let first = host.discovery_revision(repo.path()).await;
    assert_eq!(first, Some((head.clone(), Some(head))));
    assert_eq!(probes(repo.path()), 2, "HEAD and upstream read once");

    for _ in 0..3 {
        assert_eq!(host.discovery_revision(repo.path()).await, first);
    }
    assert_eq!(
        probes(repo.path()),
        2,
        "no git started while nothing the answer is read from changed"
    );
}

#[tokio::test]
async fn every_change_to_head_or_upstream_starts_git_again() {
    let repo = repo_with_upstream();
    let path = repo.path();
    let data = tempfile::tempdir().unwrap();
    let host = forge(&data);
    let one = git_in(path, &["rev-parse", "HEAD"]);
    assert_eq!(
        host.discovery_revision(path).await,
        Some((one.clone(), Some(one.clone())))
    );
    let mut seen = probes(path);

    // A commit made outside GOAT moves the branch's loose ref (same length, new contents).
    git_in(path, &["commit", "-q", "--allow-empty", "-m", "two"]);
    let two = git_in(path, &["rev-parse", "HEAD"]);
    assert_eq!(
        host.discovery_revision(path).await,
        Some((two.clone(), Some(one.clone())))
    );
    assert!(probes(path) > seen, "a commit is seen");
    seen = probes(path);

    // A push (or fetch) moves the upstream ref.
    git_in(path, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    assert_eq!(
        host.discovery_revision(path).await,
        Some((two.clone(), Some(two.clone())))
    );
    assert!(probes(path) > seen, "an upstream move is seen");
    seen = probes(path);

    // Refs moved into packed-refs: same answer, but read again.
    git_in(path, &["pack-refs", "--all"]);
    assert_eq!(
        host.discovery_revision(path).await,
        Some((two.clone(), Some(two.clone())))
    );
    assert!(probes(path) > seen, "packed refs are read again");
    seen = probes(path);
    git_in(path, &["commit", "-q", "--allow-empty", "-m", "three"]);
    let three = git_in(path, &["rev-parse", "HEAD"]);
    assert_eq!(
        host.discovery_revision(path).await,
        Some((three.clone(), Some(two.clone())))
    );
    assert!(probes(path) > seen, "a commit after packing is seen");

    // A branch without an upstream: git's "no upstream" answer is kept like any other.
    git_in(path, &["switch", "-q", "-c", "topic"]);
    assert_eq!(
        host.discovery_revision(path).await,
        Some((three.clone(), None))
    );
    seen = probes(path);
    assert_eq!(host.discovery_revision(path).await, Some((three, None)));
    assert_eq!(probes(path), seen, "no upstream is an answer too");

    // Setting an upstream changes only the config.
    git_in(path, &["branch", "--set-upstream-to=origin/main"]);
    assert_eq!(
        host.discovery_revision(path)
            .await
            .map(|(_, upstream)| upstream),
        Some(Some(two))
    );
    assert!(probes(path) > seen, "a new upstream in the config is seen");
}

#[tokio::test]
async fn a_linked_worktree_is_fingerprinted_through_its_common_dir() {
    let repo = repo_with_upstream();
    let worktree = repo.path().join("linked");
    git_in(
        repo.path(),
        &["worktree", "add", "-q", "-b", "side", "linked"],
    );
    let data = tempfile::tempdir().unwrap();
    let host = forge(&data);
    let base = git_in(&worktree, &["rev-parse", "HEAD"]);
    assert_eq!(
        host.discovery_revision(&worktree).await,
        Some((base.clone(), None))
    );
    let seen = probes(&worktree);
    assert_eq!(
        host.discovery_revision(&worktree).await,
        Some((base.clone(), None))
    );
    assert_eq!(probes(&worktree), seen);

    git_in(&worktree, &["commit", "-q", "--allow-empty", "-m", "side"]);
    let side = git_in(&worktree, &["rev-parse", "HEAD"]);
    assert_ne!(side, base);
    assert_eq!(host.discovery_revision(&worktree).await, Some((side, None)));
    assert!(
        probes(&worktree) > seen,
        "a commit in the linked worktree is seen"
    );
}

#[test]
fn the_fingerprint_gives_up_where_it_cannot_follow_git() {
    let plain = tempfile::tempdir().unwrap();
    assert_eq!(
        revision_probe::fingerprint(plain.path()),
        None,
        "no repository"
    );

    let repo = repo_with_upstream();
    let path = repo.path();
    assert!(revision_probe::fingerprint(path).is_some());
    assert_eq!(
        revision_probe::fingerprint(path),
        revision_probe::fingerprint(&path.join("nested").join("folder")),
        "a folder inside the checkout reads the same repository"
    );

    let config = path.join(".git").join("config");
    let original = std::fs::read(&config).unwrap();
    let mut included = original.clone();
    included.extend_from_slice(b"[include]\n\tpath = elsewhere\n");
    std::fs::write(&config, &included).unwrap();
    assert_eq!(revision_probe::fingerprint(path), None, "config include");
    std::fs::write(&config, &original).unwrap();
    assert!(revision_probe::fingerprint(path).is_some());

    std::fs::create_dir(path.join(".git").join("reftable")).unwrap();
    assert_eq!(revision_probe::fingerprint(path), None, "reftable refs");

    let broken = tempfile::tempdir().unwrap();
    std::fs::write(broken.path().join(".git"), "gitdir: missing\n").unwrap();
    assert_eq!(
        revision_probe::fingerprint(broken.path()),
        None,
        "a .git that is not a repository"
    );
}

#[test]
fn the_cache_forgets_the_least_recently_used_folder_first() {
    let mut cache = revision_probe::RevisionCache::default();
    let answer = || ("h".to_owned(), None);
    for i in 0..revision_probe::REVISION_CACHE_CAPACITY {
        cache.put(Path::new(&format!("/r/{i}")), [i as u8; 32], answer());
    }
    // Using the first folder keeps it; the second is now the oldest.
    assert_eq!(cache.get(Path::new("/r/0"), &[0; 32]), Some(answer()));
    assert_eq!(
        cache.get(Path::new("/r/0"), &[9; 32]),
        None,
        "another fingerprint"
    );
    cache.put(Path::new("/r/new"), [7; 32], answer());
    assert_eq!(cache.len(), revision_probe::REVISION_CACHE_CAPACITY);
    assert_eq!(cache.get(Path::new("/r/0"), &[0; 32]), Some(answer()));
    assert_eq!(cache.get(Path::new("/r/1"), &[1; 32]), None, "evicted");
    assert_eq!(cache.get(Path::new("/r/new"), &[7; 32]), Some(answer()));
}
