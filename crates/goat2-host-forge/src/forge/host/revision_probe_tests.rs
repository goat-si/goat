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

    // After MAX_AGE git answers again whatever the fingerprint says.
    host.revision_cache.lock().unwrap().expire_all();
    assert_eq!(host.discovery_revision(repo.path()).await, first);
    assert_eq!(probes(repo.path()), 4, "an old answer is read again");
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
async fn an_upstream_outside_refs_remotes_is_followed() {
    // A fetch refspec that stores the remote's branches under refs/mirror.
    let repo = repo_with_upstream();
    let path = repo.path();
    git_in(
        path,
        &[
            "config",
            "remote.origin.fetch",
            "+refs/heads/*:refs/mirror/origin/*",
        ],
    );
    git_in(path, &["update-ref", "refs/mirror/origin/main", "HEAD"]);
    git_in(path, &["update-ref", "-d", "refs/remotes/origin/main"]);
    let data = tempfile::tempdir().unwrap();
    let host = forge(&data);
    let one = git_in(path, &["rev-parse", "HEAD"]);
    assert_eq!(
        host.discovery_revision(path).await,
        Some((one.clone(), Some(one.clone())))
    );
    let seen = probes(path);

    git_in(path, &["commit", "-q", "--allow-empty", "-m", "two"]);
    git_in(path, &["update-ref", "refs/mirror/origin/main", "HEAD"]);
    git_in(path, &["reset", "-q", "--hard", &one]);
    let two = git_in(path, &["rev-parse", "refs/mirror/origin/main"]);
    assert_eq!(
        host.discovery_revision(path).await,
        Some((one, Some(two))),
        "the upstream under refs/mirror moved"
    );
    assert!(probes(path) > seen);
}

#[tokio::test]
async fn a_repository_config_with_an_include_always_reads_git() {
    let repo = repo_with_upstream();
    let path = repo.path();
    git_in(path, &["branch", "--unset-upstream"]);
    let included = path.join(".git").join("tracking.config");
    std::fs::write(
        &included,
        "[branch \"main\"]\n\tremote = origin\n\tmerge = refs/heads/main\n",
    )
    .unwrap();
    git_in(path, &["config", "include.path", "tracking.config"]);
    let data = tempfile::tempdir().unwrap();
    let host = forge(&data);
    let head = git_in(path, &["rev-parse", "HEAD"]);
    assert_eq!(
        host.discovery_revision(path).await,
        Some((head.clone(), Some(head.clone())))
    );
    let seen = probes(path);
    assert_eq!(
        host.discovery_revision(path).await,
        Some((head.clone(), Some(head.clone())))
    );
    assert!(
        probes(path) > seen,
        "an include is not followed: git answers"
    );
    let seen = probes(path);

    std::fs::write(&included, "# no tracking\n").unwrap();
    assert_eq!(
        host.discovery_revision(path).await,
        Some((head, None)),
        "the included file changed"
    );
    assert!(probes(path) > seen);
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
    let nested = path.join("nested").join("folder");
    std::fs::create_dir_all(&nested).unwrap();
    assert!(revision_probe::fingerprint(path).is_some());
    assert_eq!(
        revision_probe::fingerprint(path),
        revision_probe::fingerprint(&nested),
        "a folder inside the checkout reads the same repository"
    );

    // A .git git would walk past (no objects or refs): not followed.
    let incomplete = path.join("nested").join(".git");
    std::fs::create_dir(&incomplete).unwrap();
    std::fs::write(incomplete.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    assert_eq!(
        revision_probe::fingerprint(&nested),
        None,
        "incomplete nested .git"
    );
    std::fs::remove_dir_all(&incomplete).unwrap();

    let config = path.join(".git").join("config");
    let original = std::fs::read(&config).unwrap();
    for (extra, followed) in [
        ("[core]\n\tfilemode = false\n", true),
        ("[include]\n\tpath = other.config\n", false),
        ("[includeIf \"gitdir:/x/\"]\n\tpath = other.config\n", false),
        ("[ Include ]\n\tpath = other.config\n", false),
        ("[extensions]\n\trefStorage = files\n", false),
    ] {
        let mut with = original.clone();
        with.extend_from_slice(extra.as_bytes());
        std::fs::write(&config, &with).unwrap();
        assert_eq!(
            revision_probe::fingerprint(path).is_some(),
            followed,
            "{extra}"
        );
    }
    // A byte order mark before the first section does not hide an include.
    std::fs::write(&config, b"\xef\xbb\xbf[include]\n\tpath = other.config\n").unwrap();
    assert_eq!(
        revision_probe::fingerprint(path),
        None,
        "include after a BOM"
    );
    std::fs::write(&config, &original).unwrap();
    assert!(revision_probe::fingerprint(path).is_some());

    // A loose symbolic ref must point into refs/ (its target is then hashed too).
    let alias = path.join(".git").join("refs").join("heads").join("alias");
    std::fs::write(&alias, "ref: refs/heads/main\n").unwrap();
    assert!(
        revision_probe::fingerprint(path).is_some(),
        "alias into refs/"
    );
    std::fs::write(&alias, "ref: ORIG_HEAD\n").unwrap();
    assert_eq!(
        revision_probe::fingerprint(path),
        None,
        "alias outside refs/"
    );
    std::fs::remove_file(&alias).unwrap();

    let broken = tempfile::tempdir().unwrap();
    std::fs::write(broken.path().join(".git"), "gitdir: missing\n").unwrap();
    assert_eq!(
        revision_probe::fingerprint(broken.path()),
        None,
        "a .git that is not a repository"
    );

    std::fs::create_dir(path.join(".git").join("reftable")).unwrap();
    assert_eq!(revision_probe::fingerprint(path), None, "reftable refs");
}

#[test]
fn a_link_inside_refs_is_not_followed() {
    let repo = repo_with_upstream();
    let path = repo.path();
    let outside = tempfile::tempdir().unwrap();
    let link = path
        .join(".git")
        .join("refs")
        .join("heads")
        .join("elsewhere");
    #[cfg(windows)]
    {
        // A junction needs no privilege on Windows.
        let out = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(outside.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink /J failed");
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path(), &link).unwrap();
    assert_eq!(revision_probe::fingerprint(path), None);
}

#[test]
fn only_git_s_no_upstream_answers_are_kept() {
    // What git 2.55 prints with LC_ALL=C for each case (exit 128).
    for stderr in [
        "fatal: no upstream configured for branch 'main'\n",
        "fatal: Needed a single revision\n",
        "fatal: upstream branch 'refs/heads/main' not stored as a remote-tracking branch\n",
        "fatal: HEAD does not point to a branch\n",
    ] {
        assert!(revision_probe::says_no_upstream(stderr), "{stderr}");
    }
    for stderr in [
        "fatal: bad config line 3 in file .git/config\n",
        "fatal: unable to access '.git/config': Permission denied\n",
        "fatal: unable to read 'no upstream configured for branch'\n",
        "fatal: Needed a single revision of 'x'\n",
        "fatal: no upstream configured for branch 'main'\nfatal: and something else\n",
        "error: no upstream configured\n",
        "",
    ] {
        assert!(!revision_probe::says_no_upstream(stderr), "{stderr}");
    }
    assert!(revision_probe::include_or_ref_storage(b"[includeIf \"x\"]"));
    assert!(!revision_probe::include_or_ref_storage(
        b"[core]\n\tbare = false\n"
    ));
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

    cache.expire_all();
    assert_eq!(
        cache.get(Path::new("/r/new"), &[7; 32]),
        None,
        "older than MAX_AGE"
    );
}

/// 2026-12-29: a folder check that hung was followed by a git in the same folder, which hung as well, once a minute for every
/// worktree of a disk that waited for a macOS prompt.
#[cfg(unix)]
#[tokio::test]
async fn no_git_starts_in_a_folder_that_does_not_answer() {
    let repo = repo_with_upstream();
    let data = tempfile::tempdir().unwrap();
    let host = forge(&data);
    let stuck = goat2_engine_api::fs_gate::test_hooks::stick(repo.path());
    // The first look runs into the stall itself, the next one hears of it.
    for _ in 0..2 {
        assert_eq!(host.discovery_revision(repo.path()).await, None);
    }
    let discovered = host
        .discover_branch_prs(
            &goat2_contracts::ThreadId::new("stuck"),
            repo.path(),
            Some("main"),
            None,
            false,
        )
        .await;
    assert!(
        matches!(discovered, Err(ForgeHostError::Unavailable(_))),
        "{discovered:?}"
    );
    assert_eq!(
        spawn_log::under_by(repo.path()),
        Vec::new(),
        "git started in a folder that does not answer"
    );
    assert_eq!(stuck.entered(), 1);
    let mut changes = goat2_engine_api::fs_gate::watch_changes();
    drop(stuck);
    let answers = async {
        while goat2_engine_api::fs_gate::is_not_responding(repo.path()) {
            changes.changed().await.unwrap();
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), answers)
        .await
        .expect("the folder answers again");
    assert!(host.discovery_revision(repo.path()).await.is_some());
}

/// The linked pull request sweeps read from the host's own folder while macOS has not allowed the disk of the checkout.
#[cfg(unix)]
#[tokio::test]
async fn forge_reads_stay_off_a_volume_that_is_not_allowed() {
    use goat2_engine_api::external_volume::test_hooks::{Access, mount};
    let repo = repo_with_upstream();
    let data = tempfile::tempdir().unwrap();
    let host = forge(&data);
    {
        let _mounted = mount(repo.path(), Access::Unknown);
        assert_eq!(host.background_context_cwd(repo.path()).await, data.path());
        assert_eq!(
            host.credential_context_cwd(repo.path()).await,
            repo.path(),
            "a person asked for this one"
        );
    }
    let _mounted = mount(repo.path(), Access::Allowed);
    assert_eq!(host.background_context_cwd(repo.path()).await, repo.path());
}
