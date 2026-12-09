//! Tests of the host-free cleanup steps, moved with them from goat2-host-core `worktree/cleanup_run`.

use super::*;
use crate::worktree::cleanup_fs::{expire_trash, folder_age_ms, moved_at_ms};
use goat2_contracts::storage_cleanup::StorageCleanupKind;

/// 2025-01-01 00:00 UTC: an mtime far older than any age limit.
fn long_ago() -> std::time::SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_735_689_600)
}

/// Sets the mtime of one file or folder with std, so the tests need no Unix `touch`/`find`.
fn set_mtime(path: &Path, at: std::time::SystemTime) {
    let mut open = std::fs::OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_WRITE_ATTRIBUTES; FILE_FLAG_BACKUP_SEMANTICS lets a folder be opened.
        open.access_mode(0x0100).custom_flags(0x0200_0000);
    }
    #[cfg(not(windows))]
    open.read(true);
    open.open(path)
        .and_then(|f| f.set_modified(at))
        .unwrap_or_else(|e| panic!("set mtime of {}: {e}", path.display()));
}

/// `path` and everything under it get `at` as mtime (what `find -exec touch` did).
fn set_mtime_tree(path: &Path, at: std::time::SystemTime) {
    if std::fs::symlink_metadata(path).unwrap().is_dir() {
        for entry in std::fs::read_dir(path).unwrap() {
            set_mtime_tree(&entry.unwrap().path(), at);
        }
    }
    set_mtime(path, at);
}

// cc-03 P1 on 1c79b2e9ec9: trash is aged by the move time in its name, not by mtime.
#[test]
fn trash_is_aged_by_its_move_stamp_and_unstamped_names_stay() {
    let dir = tempfile::tempdir().unwrap();
    let trash = dir.path().join("trash");
    let now = now_ms();
    let stamp = |ms: i64| {
        chrono::DateTime::from_timestamp_millis(ms)
            .unwrap()
            .format("%Y%m%dT%H%M%SZ")
            .to_string()
    };
    let fresh = trash.join(format!("wt-a-{}-0a1b2c3d", stamp(now - 60_000)));
    let old = trash.join(format!("wt-b-{}-0a1b2c3d", stamp(now - 8 * DAY_MS)));
    let odd = trash.join("hand-made");
    for p in [&fresh, &old, &odd] {
        std::fs::create_dir_all(p.join("sub")).unwrap();
        // An old root mtime (a rename keeps it) must not make a fresh entry expire.
        set_mtime(p, long_ago());
    }
    expire_trash(&trash, now);
    assert!(fresh.exists(), "moved a minute ago");
    assert!(!old.exists(), "moved eight days ago");
    assert!(odd.exists(), "no stamp: never removed");
    assert_eq!(moved_at_ms("x-20260101T000000Z-zzzzzzzz"), None);
}

// cc-03 P3 on 1c79b2e9ec9: a file edited in a subfolder makes a worktree "in use" even though
// the root's mtime is old.
#[test]
fn a_worktree_is_aged_by_its_newest_change_a_few_levels_down() {
    let dir = tempfile::tempdir().unwrap();
    let wt = dir.path().join("wt");
    std::fs::create_dir_all(wt.join("src/deep")).unwrap();
    std::fs::write(wt.join("src/deep/main.rs"), "fn main() {}").unwrap();
    std::fs::create_dir_all(wt.join("node_modules/pkg")).unwrap();
    let old = |p: &Path| set_mtime_tree(p, long_ago());
    let now = now_ms();
    old(&wt);
    assert!(folder_age_ms(&wt, now).unwrap() > 300 * DAY_MS, "all old");
    // Rewriting an existing file changes only that file's mtime, not its folders'.
    std::fs::write(wt.join("src/deep/main.rs"), "fn main() { edited() }").unwrap();
    assert!(
        folder_age_ms(&wt, now_ms()).unwrap() < HOUR_MS,
        "an edit two levels down counts"
    );
    // Build and dependency folders are not walked: a fresh file there alone doesn't count.
    old(&wt);
    std::fs::write(wt.join("node_modules/pkg/index.js"), "x").unwrap();
    set_mtime(&wt.join("node_modules"), long_ago());
    set_mtime(&wt.join("node_modules/pkg"), long_ago());
    assert!(
        folder_age_ms(&wt, now_ms()).unwrap() > 300 * DAY_MS,
        "node_modules skipped"
    );
}

#[tokio::test]
async fn unknown_keep_when_policy_fails_closed_as_any_local_files() {
    let unknown = WorktreeKeepWhen::Unknown("future-policy".into());
    assert!(keep_any_local_files(&unknown));
    assert!(keep_any_local_files(&WorktreeKeepWhen::AnyLocalFiles));
    assert!(!keep_any_local_files(&WorktreeKeepWhen::UncommittedChanges));
    assert!(!keep_any_local_files(&WorktreeKeepWhen::TrackedChanges));

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let run_git = |args: &[&str]| {
        let status = goat2_host_testkit::git()
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@goat.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(&repo)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    };
    run_git(&["init", "-q", "-b", "main"]);
    std::fs::write(repo.join(".gitignore"), ".env.local\ntarget/\n").unwrap();
    std::fs::write(repo.join("README.md"), "hi\n").unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-q", "-m", "init"]);

    // Ignored build output alone does not count as a local file.
    std::fs::create_dir_all(repo.join("target")).unwrap();
    std::fs::write(repo.join("target/bin"), "x").unwrap();
    let git = Git::default();
    assert_eq!(local_changes(&git, &repo, &unknown).await, None);

    // An ignored non-build file keeps the worktree under Unknown(_) just like AnyLocalFiles.
    std::fs::write(repo.join(".env.local"), "SECRET=1\n").unwrap();
    assert_eq!(
        local_changes(&git, &repo, &unknown).await.as_deref(),
        Some("has local files git ignores")
    );
    assert_eq!(
        local_changes(&git, &repo, &WorktreeKeepWhen::UncommittedChanges).await,
        None
    );

    // Non-git path fails closed.
    let not_repo = dir.path().join("not-a-repo");
    std::fs::create_dir_all(&not_repo).unwrap();
    assert!(local_changes(&git, &not_repo, &unknown).await.is_some());
}

fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@goat.invalid",
            "-c",
            "commit.gpgsign=false",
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
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(dir: &Path, file: &str) -> String {
    std::fs::write(dir.join(file), file).unwrap();
    git_in(dir, &["add", file]);
    git_in(dir, &["commit", "-q", "-m", file]);
    git_in(dir, &["rev-parse", "HEAD"])
}

/// `git worktree add -q <options> <wts>/<name> [<start>]` in `repo`.
fn add_worktree(
    repo: &Path,
    wts: &Path,
    name: &str,
    options: &[&str],
    start: Option<&str>,
) -> PathBuf {
    let path = wts.join(name);
    let path_text = path.to_string_lossy().into_owned();
    let mut args = vec!["worktree", "add", "-q"];
    args.extend_from_slice(options);
    args.push(&path_text);
    args.extend(start);
    git_in(repo, &args);
    path
}

/// A repository (with or without a pushed remote) and five linked worktrees: on main's tip,
/// on a commit another branch has as tip, on a commit another branch contains, on a commit
/// only it has, and detached on a commit two branches have as tip.
fn five_worktrees(dir: &Path, with_remote: bool) -> (PathBuf, PathBuf) {
    let repo = dir.join("project");
    std::fs::create_dir_all(&repo).unwrap();
    git_in(&repo, &["init", "-q", "-b", "main"]);
    commit(&repo, "base.txt");
    if with_remote {
        let bare = dir.join("origin.git");
        let bare_text = bare.to_string_lossy().into_owned();
        git_in(dir, &["init", "-q", "--bare", &bare_text]);
        git_in(&repo, &["remote", "add", "origin", &bare_text]);
        git_in(&repo, &["push", "-q", "origin", "main"]);
        git_in(&repo, &["fetch", "-q", "origin"]);
        git_in(&repo, &["remote", "set-head", "origin", "main"]);
    }
    let wts = dir.join("wts");
    add_worktree(&repo, &wts, "pushed", &["-b", "pushed"], None);
    let tip = add_worktree(&repo, &wts, "tip", &["-b", "tip-a"], None);
    let c1 = commit(&tip, "c1.txt");
    git_in(&repo, &["branch", "tip-b", &c1]);
    let contained = add_worktree(&repo, &wts, "contained", &["-b", "contained"], Some(&c1));
    let c2 = commit(&contained, "c2.txt");
    let c3 = git_in(
        &repo,
        &[
            "commit-tree",
            &format!("{c2}^{{tree}}"),
            "-p",
            &c2,
            "-m",
            "desc",
        ],
    );
    git_in(&repo, &["branch", "desc", &c3]);
    let lonely = add_worktree(&repo, &wts, "lonely", &["-b", "lonely"], None);
    commit(&lonely, "lonely.txt");
    add_worktree(&repo, &wts, "detached", &["--detach"], Some(&c1));
    (repo, wts)
}

// Lane WC R4 + plan review P2: what a pass reads once per repository decides only what the
// per-worktree git calls would decide (on a remote, the tip of another branch, contained in
// another branch, alone, detached; with and without remotes), and the default-branch check
// compares with the same ref (a remote default, the project branch, a detached project HEAD:
// none).
#[tokio::test]
async fn repository_facts_answer_as_the_per_worktree_checks_do() {
    use crate::worktree::inventory_core::{InventoryContext, scan_with};

    for with_remote in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (repo, wts) = five_worktrees(dir.path(), with_remote);
        let ctx = InventoryContext {
            threads: vec![],
            project_roots: vec![repo.clone()],
            managed_roots: vec![wts.clone()],
            managed_records: vec![],
        };
        let git = Git::default();
        let facts = scan_with(&git, &ctx, None, false).await.unwrap();
        let linked: Vec<&WorktreeFacts> = facts.iter().filter(|f| !f.entry.main).collect();
        assert_eq!(linked.len(), 5, "{facts:?}");
        let heads: Vec<String> = linked.iter().filter_map(|f| f.head.clone()).collect();
        let repository = linked[0].entry.repository.clone();
        let shared = RepoFacts::read(&git, &repository, &heads).await;
        let mut saved = Vec::new();
        for f in &linked {
            let old = saved_by(&git, &with_ahead(&git, f).await).await;
            let new = commits_saved(&git, Some(&shared), f).await;
            assert_eq!(
                old.is_some(),
                new.is_some(),
                "{:?}: {old:?} vs {new:?}",
                f.entry.path
            );
            if old.as_deref() == Some("every commit is on a remote") {
                assert_eq!(new, old);
            }
            if new.is_some() {
                saved.push(
                    f.entry
                        .path
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            assert_eq!(
                integrated_with_default(&git, Some(&shared), f).await,
                integrated_with_default(&git, None, f).await,
                "{:?}",
                f.entry.path
            );
        }
        saved.sort();
        assert_eq!(
            saved,
            ["contained", "detached", "pushed", "tip"],
            "with_remote={with_remote}"
        );
        let pushed = linked
            .iter()
            .find(|f| f.entry.path.ends_with("pushed"))
            .unwrap();
        assert_eq!(
            integrated_with_default(&git, Some(&shared), pushed).await,
            Some(with_remote)
        );
        if !with_remote {
            // No project branch to compare with: both fail closed.
            git_in(&repo, &["checkout", "-q", "--detach"]);
            let fresh = RepoFacts::read(&git, &repository, &heads).await;
            assert_eq!(
                integrated_with_default(&git, Some(&fresh), pushed).await,
                None
            );
            assert_eq!(integrated_with_default(&git, None, pushed).await, None);
        }
    }
}

// Lane WC R4/R7: the check right before a removal finds the same worktree as scan_one with two
// git calls when its repository is a registered project (the hint), and takes the full check
// otherwise: a root the fresh context no longer has, or a hint that is no project.
#[tokio::test]
async fn still_listed_matches_scan_one_with_fewer_git_calls() {
    use crate::worktree::git::spawn_log;
    use crate::worktree::inventory_core::{InventoryContext, scan_one, still_listed};

    let dir = tempfile::tempdir().unwrap();
    let (repo, wts) = five_worktrees(dir.path(), false);
    let other = dir.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    git_in(&other, &["init", "-q", "-b", "main"]);
    commit(&other, "o.txt");
    let ctx = InventoryContext {
        threads: vec![],
        project_roots: vec![other.clone(), repo.clone()],
        managed_roots: vec![wts.clone()],
        managed_records: vec![],
    };
    let git = Git::default();
    let target = wts.join("lonely");
    let before = spawn_log::under(dir.path()).len();
    let slow = scan_one(&git, &ctx, &target)
        .await
        .unwrap()
        .expect("listed");
    let slow_calls = spawn_log::under(dir.path()).len() - before;
    let before = spawn_log::under(dir.path()).len();
    let fast = still_listed(&git, &ctx, &target, Some(&repo))
        .await
        .unwrap()
        .expect("listed");
    let fast_calls = spawn_log::under(dir.path()).len() - before;
    assert_eq!(
        (
            &fast.entry.path,
            &fast.entry.branch,
            &fast.head,
            fast.entry.managed
        ),
        (
            &slow.entry.path,
            &slow.entry.branch,
            &slow.head,
            slow.entry.managed
        )
    );
    assert_eq!(fast_calls, 2, "worktree list + the hinted root");
    assert!(slow_calls >= 5, "{slow_calls}");
    // A hint that is no project of the context: the full check, same answer.
    assert!(matches!(
        still_listed(&git, &ctx, &target, Some(&other)).await,
        Ok(Some(_))
    ));
    // The project is gone from the fresh context: refused, as scan_one refuses.
    let gone = InventoryContext {
        project_roots: vec![other.clone()],
        ..ctx
    };
    assert!(scan_one(&git, &gone, &target).await.is_err());
    assert!(
        still_listed(&git, &gone, &target, Some(&repo))
            .await
            .is_err()
    );
}

#[test]
fn entry_priority_orders_failures_and_removals_ahead_of_kept() {
    let mk = |outcome: StorageCleanupOutcome,
              planned: Option<bool>,
              owner: Option<&str>|
     -> StorageCleanupReportEntry {
        StorageCleanupReportEntry {
            kind: StorageCleanupKind::Worktree,
            outcome,
            reason: text("r"),
            path: None,
            project_path: None,
            thread_id: owner.map(goat2_contracts::ThreadId::new),
            thread_title: None,
            bytes: None,
            files: None,
            snapshot_ref: None,
            planned,
        }
    };
    let mut entries = [
        mk(StorageCleanupOutcome::Kept, None, Some("t1")),
        mk(StorageCleanupOutcome::Kept, Some(true), Some("t2")),
        mk(StorageCleanupOutcome::Removed, None, Some("t3")),
        mk(StorageCleanupOutcome::Failed, None, Some("t4")),
        mk(StorageCleanupOutcome::Kept, None, None),
    ];
    entries.sort_by_key(entry_priority);
    assert_eq!(entries[0].outcome, StorageCleanupOutcome::Failed);
    assert_eq!(entries[1].outcome, StorageCleanupOutcome::Removed);
    assert_eq!(entries[2].planned, Some(true));
    assert!(entries[3].thread_id.is_none());
    assert_eq!(
        entries[4].thread_id.as_ref().map(|t| t.as_str()),
        Some("t1")
    );
}
