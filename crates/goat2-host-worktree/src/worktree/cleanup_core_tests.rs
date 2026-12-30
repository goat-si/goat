//! Tests of the host-free cleanup steps, moved with them from goat2-host-core `worktree/cleanup_run`.

use super::*;
use crate::worktree::cleanup_fs::{expire_trash, folder_age_ms, moved_at_ms};
use goat2_contracts::storage_cleanup::{CleanupPreviewResponse, StorageCleanupKind};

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
            managed_repos_root: None,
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
        managed_repos_root: None,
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

#[test]
fn batch_of_seen_worktrees_is_not_starved_when_new_worktree_joins() {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU64;

    let dir = tempfile::tempdir().unwrap();
    let lock = Mutex::new(());
    let generation = AtomicU64::new(0);
    let t0 = 1_750_000_000_000_i64;
    let initial: Vec<String> = (1..=5).map(|i| format!("/wt/old-{i}")).collect();

    // T0: initial batch enters preview; all 5 are held.
    let first = gate(dir.path(), &initial, t0).unwrap();
    let first_preview = first
        .preview
        .as_ref()
        .expect("initial batch must be previewed");
    assert_eq!(first_preview.planned_count, 5);
    assert_eq!(first_preview.seen_at, None);
    for p in &initial {
        assert!(first.holds(Path::new(p)), "unseen {p} must be held");
    }

    // T0: user sees the preview via respond_at.
    let (ans, _) = respond_at(
        dir.path(),
        &lock,
        &generation,
        &first_preview.id.0,
        &CleanupPreviewResponse::Seen,
        t0,
    )
    .unwrap();
    assert_eq!(ans, Answer::Changed);

    // T0 + 12h: 1 new worktree joins the planned set; original 5 keep seen_at = T0.
    let t12 = t0 + 12 * HOUR_MS;
    let mut grown = initial.clone();
    let added = "/wt/new-1".to_string();
    grown.push(added.clone());
    let at_12h = gate(dir.path(), &grown, t12).unwrap();
    let preview_12h = at_12h
        .preview
        .as_ref()
        .expect("grown batch still waits at T0 + 12h");
    assert_eq!(preview_12h.planned_count, 6);
    assert_eq!(
        preview_12h.seen_at, None,
        "new worktree has not been seen yet"
    );
    assert_ne!(preview_12h.id, first_preview.id);
    for p in &grown {
        assert!(at_12h.holds(Path::new(p)), "{p} still waits at T0 + 12h");
    }

    // T0 + 12h: user sees the updated preview; original 5 keep T0, new worktree gets T0 + 12h.
    let (ans, _) = respond_at(
        dir.path(),
        &lock,
        &generation,
        &preview_12h.id.0,
        &CleanupPreviewResponse::Seen,
        t12,
    )
    .unwrap();
    assert_eq!(ans, Answer::Changed);
    let after_seen_12h = gate(dir.path(), &grown, t12).unwrap();
    let seen_preview_12h = after_seen_12h.preview.as_ref().unwrap();
    assert_eq!(seen_preview_12h.seen_at, Some(iso(t0)));
    assert_eq!(seen_preview_12h.activates_at, Some(iso(t0 + DAY_MS)));

    // Repeated seen is a no-op.
    let (repeat, _) = respond_at(
        dir.path(),
        &lock,
        &generation,
        &seen_preview_12h.id.0,
        &CleanupPreviewResponse::Seen,
        t12 + 1_000,
    )
    .unwrap();
    assert_eq!(repeat, Answer::Repeat);

    // T0 + 25h: original 5 have passed their 24h window and proceed to cleanup;
    // the 1 new worktree waits until T0 + 36h.
    let t25 = t0 + 25 * HOUR_MS;
    let at_25h = gate(dir.path(), &grown, t25).unwrap();
    for p in &initial {
        assert!(
            !at_25h.holds(Path::new(p)),
            "original matured worktree {p} must not be starved"
        );
    }
    assert!(
        at_25h.holds(Path::new(&added)),
        "new worktree must still wait until T0 + 36h"
    );
    let preview_25h = at_25h
        .preview
        .as_ref()
        .expect("the 1 new worktree still waits at T0 + 25h");
    assert_eq!(preview_25h.planned_count, 1);
    assert_eq!(preview_25h.seen_at, Some(iso(t12)));
    assert_eq!(preview_25h.activates_at, Some(iso(t12 + DAY_MS)));

    // Retire the 5 removed worktrees after removal.
    retire_preview(dir.path(), &lock, &initial).unwrap();

    // T0 + 35h: the 1 new worktree still waits.
    let at_35h = gate(dir.path(), std::slice::from_ref(&added), t0 + 35 * HOUR_MS).unwrap();
    assert!(at_35h.holds(Path::new(&added)));
    assert_eq!(at_35h.preview.as_ref().unwrap().planned_count, 1);

    // T0 + 36h: the 1 new worktree matures and is permitted for cleanup with no preview left.
    let at_36h = gate(dir.path(), std::slice::from_ref(&added), t0 + 36 * HOUR_MS).unwrap();
    assert!(!at_36h.holds(Path::new(&added)));
    assert!(at_36h.preview.is_none());

    // Retiring the final removed worktree deletes the preview file.
    retire_preview(dir.path(), &lock, std::slice::from_ref(&added)).unwrap();
    assert!(!preview_file(dir.path()).exists());
}

#[test]
fn unseen_new_worktree_waits_even_when_user_offline_while_matured_batch_cleans() {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU64;

    let dir = tempfile::tempdir().unwrap();
    let lock = Mutex::new(());
    let generation = AtomicU64::new(0);
    let t0 = 1_750_000_000_000_i64;
    let initial = vec!["/wt/a".to_string(), "/wt/b".to_string()];

    let p0 = gate(dir.path(), &initial, t0).unwrap().preview.unwrap();
    respond_at(
        dir.path(),
        &lock,
        &generation,
        &p0.id.0,
        &CleanupPreviewResponse::Seen,
        t0,
    )
    .unwrap();

    // T0 + 12h: new worktree joins while user is offline (no Seen sent for it).
    let grown = vec![
        "/wt/a".to_string(),
        "/wt/b".to_string(),
        "/wt/c".to_string(),
    ];
    let at_12h = gate(dir.path(), &grown, t0 + 12 * HOUR_MS).unwrap();
    assert!(at_12h.preview.as_ref().unwrap().seen_at.is_none());

    // T0 + 25h: /wt/a and /wt/b mature and clean up; unseen /wt/c MUST stay held.
    let at_25h = gate(dir.path(), &grown, t0 + 25 * HOUR_MS).unwrap();
    assert!(!at_25h.holds(Path::new("/wt/a")));
    assert!(!at_25h.holds(Path::new("/wt/b")));
    assert!(at_25h.holds(Path::new("/wt/c")));
    let preview = at_25h.preview.as_ref().unwrap();
    assert_eq!(preview.planned_count, 1);
    assert_eq!(preview.seen_at, None);
    assert_eq!(preview.activates_at, None);
}

#[test]
fn legacy_preview_json_without_entries_migrates_without_resetting_clock() {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU64;

    let dir = tempfile::tempdir().unwrap();
    let lock = Mutex::new(());
    let generation = AtomicU64::new(0);
    let t0 = 1_750_000_000_000_i64;

    // 1. Legacy unseen file: gate() and respond_at() preserve the legacy id.
    std::fs::write(
        preview_file(dir.path()),
        serde_json::json!({
            "id": "legacyunseen0001",
            "planned": ["/wt/u1", "/wt/u2"],
            "startedAt": t0,
            "seenAt": null,
            "confirmed": false
        })
        .to_string(),
    )
    .unwrap();
    let unseen = gate(dir.path(), &["/wt/u1".into(), "/wt/u2".into()], t0 + 1_000).unwrap();
    let p_unseen = unseen.preview.as_ref().unwrap();
    assert_eq!(p_unseen.id.0, "legacyunseen0001");
    assert!(p_unseen.seen_at.is_none());
    let (ans, _) = respond_at(
        dir.path(),
        &lock,
        &generation,
        "legacyunseen0001",
        &CleanupPreviewResponse::Seen,
        t0 + 1_000,
    )
    .unwrap();
    assert_eq!(ans, Answer::Changed);

    // 2. Legacy confirmed file: all legacy planned paths proceed, while newly added path waits.
    std::fs::write(
        preview_file(dir.path()),
        serde_json::json!({
            "id": "legacyconfirm001",
            "planned": ["/wt/c1", "/wt/c2"],
            "startedAt": t0,
            "seenAt": t0,
            "confirmed": true
        })
        .to_string(),
    )
    .unwrap();
    let confirmed = gate(
        dir.path(),
        &["/wt/c1".into(), "/wt/c2".into(), "/wt/c3".into()],
        t0 + 2_000,
    )
    .unwrap();
    assert!(!confirmed.holds(Path::new("/wt/c1")));
    assert!(!confirmed.holds(Path::new("/wt/c2")));
    assert!(confirmed.holds(Path::new("/wt/c3")));

    // 3. Legacy seen file written by older host (no `entries` field):
    // upgrading right when a 3rd worktree joins at T0 + 25h lets legacy 1 & 2 mature immediately,
    // while new 3 stays held with seen_at = None.
    std::fs::write(
        preview_file(dir.path()),
        serde_json::json!({
            "id": "legacy0123456789",
            "planned": ["/wt/1", "/wt/2"],
            "startedAt": t0,
            "seenAt": t0,
            "confirmed": false
        })
        .to_string(),
    )
    .unwrap();

    let grown = vec![
        "/wt/1".to_string(),
        "/wt/2".to_string(),
        "/wt/3".to_string(),
    ];
    let out = gate(dir.path(), &grown, t0 + 25 * HOUR_MS).unwrap();
    assert!(!out.holds(Path::new("/wt/1")));
    assert!(!out.holds(Path::new("/wt/2")));
    assert!(out.holds(Path::new("/wt/3")));
    let preview = out.preview.as_ref().unwrap();
    assert_eq!(preview.planned_count, 1);
    assert_eq!(preview.seen_at, None);
}

#[test]
fn confirm_approves_only_confirmed_paths_and_holds_newly_joined_unseen_path() {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU64;

    let dir = tempfile::tempdir().unwrap();
    let lock = Mutex::new(());
    let generation = AtomicU64::new(0);
    let t0 = 1_750_000_000_000_i64;
    let initial = vec!["/wt/a".to_string(), "/wt/b".to_string()];

    let p0 = gate(dir.path(), &initial, t0).unwrap().preview.unwrap();
    let (ans, _) = respond_at(
        dir.path(),
        &lock,
        &generation,
        &p0.id.0,
        &CleanupPreviewResponse::Confirm,
        t0,
    )
    .unwrap();
    assert_eq!(ans, Answer::Changed);

    // Before the pass runs, /wt/c joins: a and b proceed, unseen c MUST wait.
    let grown = vec![
        "/wt/a".to_string(),
        "/wt/b".to_string(),
        "/wt/c".to_string(),
    ];
    let out = gate(dir.path(), &grown, t0 + 1_000).unwrap();
    assert!(!out.holds(Path::new("/wt/a")));
    assert!(!out.holds(Path::new("/wt/b")));
    assert!(out.holds(Path::new("/wt/c")));
    let preview = out.preview.as_ref().unwrap();
    assert_eq!(preview.planned_count, 1);
    assert_eq!(preview.seen_at, None);
}

#[test]
fn pruned_or_retired_paths_never_resurrect_stale_approval_and_get_new_id() {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU64;

    let dir = tempfile::tempdir().unwrap();
    let lock = Mutex::new(());
    let generation = AtomicU64::new(0);
    let t0 = 1_750_000_000_000_i64;

    // Confirm [a, b], then b is pinned so only [a] runs, then a is retired.
    let p0 = gate(dir.path(), &["/wt/a".into(), "/wt/b".into()], t0)
        .unwrap()
        .preview
        .unwrap();
    respond_at(
        dir.path(),
        &lock,
        &generation,
        &p0.id.0,
        &CleanupPreviewResponse::Confirm,
        t0,
    )
    .unwrap();
    let only_a = gate(dir.path(), &["/wt/a".into()], t0 + 1_000).unwrap();
    assert!(!only_a.holds(Path::new("/wt/a")));
    assert!(only_a.preview.is_none());
    retire_preview(dir.path(), &lock, &["/wt/a".into()]).unwrap();
    assert!(!preview_file(dir.path()).exists());

    // Later b is unpinned and re-enters planned: must NOT inherit stale confirmation!
    let b_reentered = gate(dir.path(), &["/wt/b".into()], t0 + 2_000).unwrap();
    assert!(b_reentered.holds(Path::new("/wt/b")));
    let pb1 = b_reentered.preview.as_ref().unwrap();
    assert_eq!(pb1.planned_count, 1);
    assert_eq!(pb1.seen_at, None);

    // Retire b (e.g. restored) and re-enter at a later timestamp: must get a distinct preview id.
    retire_preview(dir.path(), &lock, &["/wt/b".into()]).unwrap();
    let b_again = gate(dir.path(), &["/wt/b".into()], t0 + 5_000).unwrap();
    let pb2 = b_again.preview.as_ref().unwrap();
    assert_ne!(
        pb1.id, pb2.id,
        "re-entered path must get a fresh preview id"
    );
}

#[test]
fn clock_skew_overflow_and_corrupted_preview_fail_closed() {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU64;

    let dir = tempfile::tempdir().unwrap();
    let lock = Mutex::new(());
    let generation = AtomicU64::new(0);
    let t0 = 1_750_000_000_000_i64;

    // Corrupted JSON fails closed (holds worktree with fresh unseen preview).
    std::fs::write(preview_file(dir.path()), "{not json").unwrap();
    let out = gate(dir.path(), &["/wt/x".into()], t0).unwrap();
    assert!(out.holds(Path::new("/wt/x")));
    let p = out.preview.unwrap();
    respond_at(
        dir.path(),
        &lock,
        &generation,
        &p.id.0,
        &CleanupPreviewResponse::Seen,
        t0,
    )
    .unwrap();

    // Clock skew backwards (now < seen_at) keeps worktree held.
    let skewed = gate(dir.path(), &["/wt/x".into()], t0 - HOUR_MS).unwrap();
    assert!(skewed.holds(Path::new("/wt/x")));

    // Extreme timestamp near i64::MAX must not overflow or falsely mature in gate()/preview_wire().
    let mut extreme = read_preview(dir.path()).unwrap();
    extreme.seen_at = Some(i64::MAX - 10);
    for entry in extreme.entries.values_mut() {
        entry.seen_at = Some(i64::MAX - 10);
    }
    write_preview(dir.path(), &extreme).unwrap();
    let wired = preview_wire(&extreme);
    assert!(wired.activates_at.is_none());
    let overflow_safe = gate(dir.path(), &["/wt/x".into()], i64::MAX).unwrap();
    assert!(overflow_safe.holds(Path::new("/wt/x")));

    // Empty planned set clears the preview file and causes respond_at to return Stale.
    let empty = gate(dir.path(), &[], t0 + DAY_MS).unwrap();
    assert!(empty.preview.is_none());
    assert!(!preview_file(dir.path()).exists());
    let (stale, _) = respond_at(
        dir.path(),
        &lock,
        &generation,
        &p.id.0,
        &CleanupPreviewResponse::Confirm,
        t0 + DAY_MS,
    )
    .unwrap();
    assert_eq!(stale, Answer::Stale);
}

#[cfg(unix)]
#[test]
fn retire_preview_matches_canonical_path_through_symlink() {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU64;

    let dir = tempfile::tempdir().unwrap();
    let real_root = dir.path().join("real");
    let wt_real = real_root.join("wt-1");
    std::fs::create_dir_all(&wt_real).unwrap();
    let link_root = dir.path().join("link");
    std::os::unix::fs::symlink(&real_root, &link_root).unwrap();
    let wt_canonical = wt_real
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let wt_via_link = link_root.join("wt-1").to_string_lossy().into_owned();
    assert_ne!(wt_canonical, wt_via_link);

    let lock = Mutex::new(());
    let generation = AtomicU64::new(0);
    let t0 = 1_750_000_000_000_i64;
    let p = gate(dir.path(), std::slice::from_ref(&wt_canonical), t0)
        .unwrap()
        .preview
        .unwrap();
    respond_at(
        dir.path(),
        &lock,
        &generation,
        &p.id.0,
        &CleanupPreviewResponse::Confirm,
        t0,
    )
    .unwrap();

    // Retiring via the non-canonical symlink path (e.g. from restore_in_place) must still
    // remove the canonical entry stored by git worktree list.
    retire_preview(dir.path(), &lock, std::slice::from_ref(&wt_via_link)).unwrap();
    assert!(!preview_file(dir.path()).exists());
    let after = gate(dir.path(), std::slice::from_ref(&wt_canonical), t0 + 1_000).unwrap();
    assert!(after.holds(Path::new(&wt_canonical)));
}

// P0 background CPU (2026-12-22): a pass resolved the folder of every thread again for every
// worktree it looked at, so a host with thousands of threads kept a core busy for minutes.
#[tokio::test]
async fn a_scan_resolves_each_thread_folder_once() {
    use crate::worktree::inventory_core::{
        BoundThread, InventoryContext, THREAD_PATH_READS, scan_with,
    };

    let dir = tempfile::tempdir().unwrap();
    let (repo, wts) = five_worktrees(dir.path(), false);
    let held = wts.join("lonely");
    let inside = held.join("crates");
    std::fs::create_dir_all(&inside).unwrap();
    let gone = wts.join("removed");
    let thread = |id: &str, path: &Path| BoundThread {
        thread_id: id.into(),
        title: id.into(),
        status: "idle".into(),
        worktree_path: path.to_path_buf(),
        archived: false,
        busy: false,
        unfinished: false,
    };
    let ctx = InventoryContext {
        threads: vec![
            thread("a", &held),
            thread("b", &inside),
            thread("c", &gone),
            thread("d", &held),
        ],
        project_roots: vec![repo.clone()],
        managed_roots: vec![wts.clone()],
        managed_repos_root: None,
        managed_records: vec![],
    };
    let facts = scan_with(&Git::default(), &ctx, None, false).await.unwrap();
    last_used_times(&facts, &ctx, &[], 0).await;
    let holders: Vec<(String, Vec<String>)> = facts
        .iter()
        .filter(|f| !f.entry.threads.is_empty())
        .map(|f| {
            let name = f.entry.path.file_name().unwrap().to_string_lossy();
            let ids = f.entry.threads.iter().map(|t| t.thread_id.clone());
            (name.into_owned(), ids.collect())
        })
        .collect();
    assert_eq!(
        holders,
        [(
            "lonely".to_owned(),
            vec!["a".into(), "b".into(), "d".into()]
        )]
    );
    let reads = THREAD_PATH_READS.lock().unwrap();
    for path in [&held, &inside, &gone] {
        let count = reads.get(path).copied().unwrap_or(0);
        assert!(count <= 2, "{} was resolved {count} times", path.display());
    }
}

#[test]
fn unseen_planned_cleanup_holds_before_72h_and_advances_after_expiry() {
    use std::sync::Mutex;

    let dir = tempfile::tempdir().unwrap();
    let lock = Mutex::new(());
    let t0 = 1_750_000_000_000_i64;
    assert_eq!(UNSEEN_PREVIEW_EXPIRY_MS, 3 * DAY_MS);
    let expiry_ms = UNSEEN_PREVIEW_EXPIRY_MS;
    let initial = vec![
        "/wt/headless-1".to_string(),
        "/wt/headless-2".to_string(),
        "/wt/headless-3".to_string(),
    ];

    // T0: unseen batch enters preview; all held.
    let at_0 = gate(dir.path(), &initial, t0).unwrap();
    let p0 = at_0.preview.as_ref().expect("initial preview");
    assert_eq!(p0.planned_count, 3);
    assert_eq!(p0.seen_at, None);
    assert_eq!(p0.activates_at, None);
    for p in &initial {
        assert!(at_0.holds(Path::new(p)), "unseen {p} must be held at t0");
    }

    // Before 72h (24h, 48h): still held.
    for elapsed in [DAY_MS, 2 * DAY_MS] {
        let out = gate(dir.path(), &initial, t0 + elapsed).unwrap();
        let preview = out.preview.as_ref().expect("still held before 72h");
        assert_eq!(preview.planned_count, 3);
        assert_eq!(preview.seen_at, None);
        assert_eq!(preview.activates_at, None);
        for p in &initial {
            assert!(out.holds(Path::new(p)), "{p} held at +{elapsed}ms");
        }
    }

    // T0 + 48h: a 4th unseen worktree joins.
    let added = "/wt/headless-new".to_string();
    let mut grown = initial.clone();
    grown.push(added.clone());
    let at_48h = gate(dir.path(), &grown, t0 + 2 * DAY_MS).unwrap();
    assert_eq!(at_48h.preview.as_ref().unwrap().planned_count, 4);
    for p in &grown {
        assert!(at_48h.holds(Path::new(p)));
    }

    // T0 + 72h - 1ms: all 4 still held.
    let just_before = gate(dir.path(), &grown, t0 + expiry_ms - 1).unwrap();
    assert_eq!(just_before.preview.as_ref().unwrap().planned_count, 4);
    for p in &grown {
        assert!(
            just_before.holds(Path::new(p)),
            "{p} must remain held 1ms before 72h expiry"
        );
    }

    // T0 + 72h: original 3 unseen worktrees expire and advance; newer worktree stays held.
    let at_72h = gate(dir.path(), &grown, t0 + expiry_ms).unwrap();
    for p in &initial {
        assert!(
            !at_72h.holds(Path::new(p)),
            "unseen {p} must advance at 72h expiry"
        );
    }
    assert!(
        at_72h.holds(Path::new(&added)),
        "newer unseen worktree must stay held until its own 72h expiry"
    );
    let remaining = at_72h
        .preview
        .as_ref()
        .expect("newer unseen worktree stays in preview");
    assert_eq!(remaining.planned_count, 1);
    assert_eq!(remaining.seen_at, None);
    assert_eq!(remaining.activates_at, None);

    // Retire the 3 removed worktrees; newer worktree stays held until T0 + 48h + 72h = T0 + 120h.
    retire_preview(dir.path(), &lock, &initial).unwrap();
    let before_new_expiry = gate(
        dir.path(),
        std::slice::from_ref(&added),
        t0 + 2 * DAY_MS + expiry_ms - 1,
    )
    .unwrap();
    assert!(before_new_expiry.holds(Path::new(&added)));

    let at_new_expiry = gate(
        dir.path(),
        std::slice::from_ref(&added),
        t0 + 2 * DAY_MS + expiry_ms,
    )
    .unwrap();
    assert!(!at_new_expiry.holds(Path::new(&added)));
    assert!(at_new_expiry.preview.is_none());

    retire_preview(dir.path(), &lock, std::slice::from_ref(&added)).unwrap();
    assert!(!preview_file(dir.path()).exists());
}

#[test]
fn legacy_unseen_preview_json_advances_after_72h_on_headless_host() {
    let dir = tempfile::tempdir().unwrap();
    let t0 = 1_750_000_000_000_i64;
    assert_eq!(UNSEEN_PREVIEW_EXPIRY_MS, 3 * DAY_MS);
    let expiry_ms = UNSEEN_PREVIEW_EXPIRY_MS;

    std::fs::write(
        preview_file(dir.path()),
        serde_json::json!({
            "id": "legacydeadlock01",
            "planned": ["/wt/lidge-1", "/wt/lidge-2"],
            "startedAt": t0,
            "seenAt": null,
            "confirmed": false
        })
        .to_string(),
    )
    .unwrap();

    let planned = vec!["/wt/lidge-1".to_string(), "/wt/lidge-2".to_string()];
    let before = gate(dir.path(), &planned, t0 + expiry_ms - 1).unwrap();
    assert_eq!(before.preview.as_ref().unwrap().id.0, "legacydeadlock01");
    assert!(before.holds(Path::new("/wt/lidge-1")));
    assert!(before.holds(Path::new("/wt/lidge-2")));

    let after = gate(dir.path(), &planned, t0 + expiry_ms).unwrap();
    assert!(after.preview.is_none());
    assert!(!after.holds(Path::new("/wt/lidge-1")));
    assert!(!after.holds(Path::new("/wt/lidge-2")));
}

#[test]
fn seen_preview_keeps_24h_grace_cancelled_resets_and_corrupted_timestamps_fail_closed() {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU64;

    let dir = tempfile::tempdir().unwrap();
    let lock = Mutex::new(());
    let generation = AtomicU64::new(0);
    let t0 = 1_750_000_000_000_i64;
    assert_eq!(UNSEEN_PREVIEW_EXPIRY_MS, 3 * DAY_MS);
    let expiry_ms = UNSEEN_PREVIEW_EXPIRY_MS;

    // 1. Desktop user sees the preview at T0 + 70h: must keep full 24h post-seen window (until T0 + 94h),
    // never cut short at T0 + 72h.
    let desktop = vec!["/wt/desktop".to_string()];
    let p0 = gate(dir.path(), &desktop, t0).unwrap().preview.unwrap();
    let seen_at = t0 + 70 * HOUR_MS;
    let (ans, _) = respond_at(
        dir.path(),
        &lock,
        &generation,
        &p0.id.0,
        &CleanupPreviewResponse::Seen,
        seen_at,
    )
    .unwrap();
    assert_eq!(ans, Answer::Changed);

    let at_72h = gate(dir.path(), &desktop, t0 + expiry_ms).unwrap();
    assert!(
        at_72h.holds(Path::new("/wt/desktop")),
        "seen preview must not expire early at 72h from started_at"
    );
    assert_eq!(
        at_72h.preview.as_ref().unwrap().activates_at,
        Some(iso(seen_at + DAY_MS))
    );

    let before_seen_due = gate(dir.path(), &desktop, seen_at + DAY_MS - 1).unwrap();
    assert!(before_seen_due.holds(Path::new("/wt/desktop")));

    let at_seen_due = gate(dir.path(), &desktop, seen_at + DAY_MS).unwrap();
    assert!(!at_seen_due.holds(Path::new("/wt/desktop")));
    assert!(at_seen_due.preview.is_none());

    // 2. Seen-but-cancelled (cleanup turned off -> clear_preview): never deletes even past 72h,
    // and re-enabling later starts a brand-new 72h window.
    let cancel = vec!["/wt/cancel".to_string()];
    clear_preview(dir.path(), &lock).unwrap();
    let pc = gate(dir.path(), &cancel, t0).unwrap().preview.unwrap();
    respond_at(
        dir.path(),
        &lock,
        &generation,
        &pc.id.0,
        &CleanupPreviewResponse::Seen,
        t0 + HOUR_MS,
    )
    .unwrap();
    clear_preview(dir.path(), &lock).unwrap();
    assert!(!preview_file(dir.path()).exists());
    let reenabled = gate(dir.path(), &cancel, t0 + 100 * HOUR_MS).unwrap();
    assert!(
        reenabled.holds(Path::new("/wt/cancel")),
        "re-enabled worktree after cancellation must start a fresh preview window"
    );
    assert_eq!(
        reenabled.preview.as_ref().unwrap().started_at,
        iso(t0 + 100 * HOUR_MS)
    );

    // 3. Worktree that drops out of `planned` (e.g. became active/dirty) is pruned and never allowed,
    // even past 72h; re-entering later starts a fresh 72h window.
    clear_preview(dir.path(), &lock).unwrap();
    let both = vec!["/wt/clean".to_string(), "/wt/became-active".to_string()];
    let _ = gate(dir.path(), &both, t0).unwrap();
    // At T0 + 50h, /wt/became-active is no longer in `planned`.
    let pruned = gate(dir.path(), &["/wt/clean".into()], t0 + 50 * HOUR_MS).unwrap();
    assert!(pruned.holds(Path::new("/wt/became-active")));
    // At T0 + 100h, /wt/clean expires, /wt/became-active is STILL held (fail closed).
    let expired = gate(dir.path(), &["/wt/clean".into()], t0 + 100 * HOUR_MS).unwrap();
    assert!(!expired.holds(Path::new("/wt/clean")));
    assert!(expired.holds(Path::new("/wt/became-active")));
    // At T0 + 101h, /wt/became-active becomes idle again and re-enters `planned`: fresh 72h clock.
    let reentered = gate(
        dir.path(),
        &["/wt/became-active".into()],
        t0 + 101 * HOUR_MS,
    )
    .unwrap();
    assert!(reentered.holds(Path::new("/wt/became-active")));
    let still_held = gate(
        dir.path(),
        &["/wt/became-active".into()],
        t0 + 101 * HOUR_MS + expiry_ms - 1,
    )
    .unwrap();
    assert!(still_held.holds(Path::new("/wt/became-active")));

    // 4. Corrupted non-positive started_at / seen_at, i64::MAX overflow, and backward clock skew
    // all fail closed even far past 72h.
    let far_future = t0 + 100 * DAY_MS;
    for bad_started in [0_i64, -1_000_i64] {
        std::fs::write(
            preview_file(dir.path()),
            serde_json::json!({
                "id": "badstarted000001",
                "planned": ["/wt/bad"],
                "startedAt": bad_started,
                "seenAt": null,
                "confirmed": false
            })
            .to_string(),
        )
        .unwrap();
        let out = gate(dir.path(), &["/wt/bad".into()], far_future).unwrap();
        assert!(
            out.holds(Path::new("/wt/bad")),
            "non-positive started_at={bad_started} must fail closed"
        );
    }

    // Extreme started_at near i64::MAX must not overflow.
    std::fs::write(
        preview_file(dir.path()),
        serde_json::json!({
            "id": "maxstarted000001",
            "planned": ["/wt/max"],
            "startedAt": i64::MAX - 10,
            "seenAt": null,
            "confirmed": false
        })
        .to_string(),
    )
    .unwrap();
    let max_out = gate(dir.path(), &["/wt/max".into()], i64::MAX).unwrap();
    assert!(max_out.holds(Path::new("/wt/max")));

    // Backward clock skew (now < started_at) must fail closed.
    std::fs::write(
        preview_file(dir.path()),
        serde_json::json!({
            "id": "skewed0000000001",
            "planned": ["/wt/skew"],
            "startedAt": t0,
            "seenAt": null,
            "confirmed": false
        })
        .to_string(),
    )
    .unwrap();
    let skewed = gate(dir.path(), &["/wt/skew".into()], t0 - HOUR_MS).unwrap();
    assert!(skewed.holds(Path::new("/wt/skew")));

    // Corrupted non-positive seen_at with valid started_at must fail closed even past 72h
    // (must NOT fall through to unseen expiry) and preview_wire().activates_at must be None.
    for bad_seen in [0_i64, -1_i64] {
        let bad_state = PreviewState {
            id: "badseen000000001".into(),
            planned: vec!["/wt/badseen".into()],
            started_at: t0,
            seen_at: Some(bad_seen),
            confirmed: false,
            entries: std::collections::BTreeMap::from([(
                "/wt/badseen".into(),
                PreviewEntry {
                    started_at: t0,
                    seen_at: Some(bad_seen),
                    confirmed: false,
                },
            )]),
        };
        write_preview(dir.path(), &bad_state).unwrap();
        assert_eq!(
            preview_wire(&bad_state).activates_at,
            None,
            "non-positive seen_at={bad_seen} must produce activates_at=None"
        );
        let out = gate(dir.path(), &["/wt/badseen".into()], far_future).unwrap();
        assert!(
            out.holds(Path::new("/wt/badseen")),
            "non-positive seen_at={bad_seen} must fail closed even past 72h"
        );
    }
}

#[tokio::test]
async fn dirty_or_unpushed_worktrees_never_enter_planned_or_expire_past_72h() {
    use crate::worktree::inventory_core::{InventoryContext, scan_with};

    let dir = tempfile::tempdir().unwrap();
    let (repo, wts) = five_worktrees(dir.path(), true);
    // Make `tip` dirty with an uncommitted file; `lonely` already has an unpushed commit;
    // `pushed` is clean and pushed to origin/main.
    let dirty_wt = wts.join("tip");
    std::fs::write(dirty_wt.join("wip.txt"), "uncommitted user work\n").unwrap();

    let ctx = InventoryContext {
        threads: vec![],
        project_roots: vec![repo.clone()],
        managed_roots: vec![wts.clone()],
        managed_repos_root: None,
        managed_records: vec![],
    };
    let git = Git::default();
    let facts = scan_with(&git, &ctx, None, false).await.unwrap();
    let pushed = facts
        .iter()
        .find(|f| f.entry.path.ends_with("pushed"))
        .unwrap();
    let dirty = facts
        .iter()
        .find(|f| f.entry.path.ends_with("tip"))
        .unwrap();
    let lonely = facts
        .iter()
        .find(|f| f.entry.path.ends_with("lonely"))
        .unwrap();

    let pending: Vec<PendingCheck<'_>> = [pushed, dirty, lonely]
        .into_iter()
        .map(|f| PendingCheck {
            facts: f,
            owner: None,
            reason: Reason::Rule("inactive for 30 days".into()),
            no_rule: "no rule applies".into(),
            restorable: false,
        })
        .collect();
    let refs: Vec<&PendingCheck<'_>> = pending.iter().collect();
    let repos = RepoFacts::read_all(&git, &refs).await;

    let mut planned = Vec::new();
    for p in &pending {
        let decision = p
            .check(
                &git,
                repos.get(&p.facts.entry.repository),
                &WorktreeKeepWhen::UncommittedChanges,
                false,
            )
            .await;
        if decision.remove.is_some() {
            planned.push(decision.facts.entry.path.to_string_lossy().into_owned());
        }
    }

    // Only `pushed` is safe to plan; `dirty` (uncommitted) and `lonely` (unpushed) are excluded.
    assert_eq!(
        planned.len(),
        1,
        "only clean pushed worktree is planned: {planned:?}"
    );
    assert_eq!(PathBuf::from(&planned[0]), pushed.entry.path);

    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    let t0 = 1_750_000_000_000_i64;
    let first = gate(&data_dir, &planned, t0).unwrap();
    assert!(first.holds(&pushed.entry.path));
    assert!(first.holds(&dirty.entry.path));
    assert!(first.holds(&lonely.entry.path));

    // After 72h unseen: only `pushed` is allowed; `dirty` and `lonely` remain held.
    let expired = gate(&data_dir, &planned, t0 + UNSEEN_PREVIEW_EXPIRY_MS).unwrap();
    assert!(!expired.holds(&pushed.entry.path));
    assert!(expired.holds(&dirty.entry.path));
    assert!(expired.holds(&lonely.entry.path));
}

#[tokio::test]
async fn batched_for_each_ref_checks_avoid_per_worktree_contains_spawns() {
    use crate::worktree::git::spawn_log;
    use crate::worktree::inventory_core::{InventoryContext, cleanup_preview, scan_with};

    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("project");
    std::fs::create_dir_all(&repo).unwrap();
    git_in(&repo, &["init", "-q", "-b", "main"]);
    commit(&repo, "base.txt");
    let managed_root = dir.path().join("managed");
    let wts = managed_root.join("proj");

    // 5 independent worktrees with distinct unpushed commits, plus 1 worktree whose commit is
    // strictly contained inside another branch (`desc`).
    for i in 0..5 {
        let wt = add_worktree(
            &repo,
            &wts,
            &format!("lonely-{i}"),
            &["-b", &format!("lonely-{i}")],
            None,
        );
        commit(&wt, &format!("lonely-{i}.txt"));
    }
    let contained = add_worktree(&repo, &wts, "contained", &["-b", "contained"], None);
    let c_base = commit(&contained, "contained.txt");
    let c_desc = git_in(
        &repo,
        &[
            "commit-tree",
            &format!("{c_base}^{{tree}}"),
            "-p",
            &c_base,
            "-m",
            "descendant",
        ],
    );
    git_in(&repo, &["branch", "desc", &c_desc]);

    let ctx = InventoryContext {
        threads: vec![],
        project_roots: vec![repo.clone()],
        managed_roots: vec![managed_root.clone()],
        managed_repos_root: None,
        managed_records: vec![],
    };
    let git = Git::default();

    // 1. RepoFacts::read + commits_saved must match saved_by on all 6 worktrees without spawning
    // 5 separate `for-each-ref --contains` calls for the 5 independent unpushed worktrees.
    let facts = scan_with(&git, &ctx, None, false).await.unwrap();
    let linked: Vec<&WorktreeFacts> = facts.iter().filter(|f| !f.entry.main).collect();
    assert_eq!(linked.len(), 6);
    let heads: Vec<String> = linked.iter().filter_map(|f| f.head.clone()).collect();
    let repository = linked[0].entry.repository.clone();

    let before = spawn_log::under_by(dir.path()).len();
    let shared = RepoFacts::read(&git, &repository, &heads).await;
    let mut saved_names = Vec::new();
    for f in &linked {
        if commits_saved(&git, Some(&shared), f).await.is_some() {
            saved_names.push(
                f.entry
                    .path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
    let after = &spawn_log::under_by(dir.path())[before..];
    let for_each_ref_calls = after
        .iter()
        .filter(|(_, sub)| sub == "for-each-ref")
        .count();
    assert_eq!(saved_names, ["contained"]);
    // 1 tips + 1 remote_tips + 1 batched --contains + 1 fallback --contains for `contained` = 4
    // (before batching: 1 tips + 1 remote_tips + 6 per-worktree --contains = 8).
    assert!(
        for_each_ref_calls <= 4,
        "expected <= 4 for-each-ref spawns for 6 worktrees, got {for_each_ref_calls}: {after:?}"
    );

    // 2. cleanup_preview also batches `for-each-ref` checks per repository.
    let before_preview = spawn_log::under_by(dir.path()).len();
    let preview = cleanup_preview(&git, &ctx, None).await.unwrap();
    let preview_spawns = &spawn_log::under_by(dir.path())[before_preview..];
    let preview_fer_calls = preview_spawns
        .iter()
        .filter(|(_, sub)| sub == "for-each-ref")
        .count();
    assert_eq!(preview.removed.len(), 1);
    assert_eq!(preview.kept.len(), 5);
    assert!(
        preview.removed[0].path.ends_with("contained"),
        "{:?}",
        preview.removed
    );
    // 1 tips + 1 batched --contains + 1 fallback --contains for `contained` = 3 (before: 6).
    assert!(
        preview_fer_calls <= 3,
        "expected <= 3 for-each-ref spawns in cleanup_preview for 6 worktrees, got {preview_fer_calls}: {preview_spawns:?}"
    );
}

#[tokio::test]
async fn commits_saved_checks_remote_when_not_on_remote_is_missing_even_if_uncontained() {
    use crate::worktree::inventory_core::{InventoryContext, scan_with};

    let dir = tempfile::tempdir().unwrap();
    let (repo, wts) = five_worktrees(dir.path(), true);
    let ctx = InventoryContext {
        threads: vec![],
        project_roots: vec![repo.clone()],
        managed_roots: vec![wts.clone()],
        managed_repos_root: None,
        managed_records: vec![],
    };
    let git = Git::default();
    let facts = scan_with(&git, &ctx, None, false).await.unwrap();
    let pushed = facts
        .iter()
        .find(|f| f.entry.path.ends_with("pushed"))
        .unwrap();
    assert_eq!(pushed.entry.ahead_count, None);
    let head = pushed.head.clone().unwrap();

    // Simulate a pass where `rev_list_stdin` failed (`not_on_remote: None`) while `uncontained`
    // contains the remote-pushed head and `tips` only has its own branch.
    let mut tips = HashMap::new();
    tips.insert(
        head.clone(),
        vec![pushed.entry.branch.clone().unwrap_or_default()],
    );
    let mut uncontained = std::collections::HashSet::new();
    uncontained.insert(head);
    let degraded_facts = RepoFacts {
        tips: Some(tips),
        not_on_remote: None,
        uncontained,
        default_target: tokio::sync::OnceCell::new(),
    };

    assert_eq!(
        commits_saved(&git, Some(&degraded_facts), pushed).await,
        Some("every commit is on a remote".into()),
        "remote-pushed worktree must not be treated as unsaved when not_on_remote is None"
    );
}
