//! P5-09 build-output tests: real git in a temporary repository with a linked worktree.

use super::*;
use crate::worktree::inventory_core::BoundThread;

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
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// A project with .gitignore listing target/, node_modules/ and out/, goat.json naming out/ and
/// build/ (build/ holds a tracked file), and a linked worktree "wt" with all of them built.
fn project(root: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let repo = root.join("repo");
    let wts = root.join("worktrees");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&wts).unwrap();
    git_in(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join(".gitignore"), "target/\nnode_modules\n/out\n").unwrap();
    std::fs::write(
        repo.join("goat.json"),
        r#"{"buildOutputs":["out","build"]}"#,
    )
    .unwrap();
    std::fs::create_dir_all(repo.join("build")).unwrap();
    std::fs::write(repo.join("build/keep.txt"), "tracked").unwrap();
    std::fs::write(repo.join("src.rs"), "fn main() {}").unwrap();
    git_in(&repo, &["add", "."]);
    git_in(&repo, &["commit", "-q", "-m", "init"]);
    let wt = wts.join("wt");
    git_in(
        &repo,
        &["worktree", "add", "-q", "-b", "wt", &wt.to_string_lossy()],
    );
    for dir in ["target/debug/deps", "node_modules/pkg", "out"] {
        std::fs::create_dir_all(wt.join(dir)).unwrap();
    }
    for i in 0..3 {
        std::fs::create_dir_all(wt.join(format!("target/debug/deps/t{i}.dSYM/Contents"))).unwrap();
    }
    std::fs::create_dir_all(wt.join("target/aarch64-apple-darwin/debug/deps/x.dSYM")).unwrap();
    std::fs::write(wt.join("target/debug/deps/bin"), vec![0u8; 64 * 1024]).unwrap();
    std::fs::write(wt.join("node_modules/pkg/index.js"), "x").unwrap();
    std::fs::write(wt.join("out/a.bin"), "x").unwrap();
    (repo, wts, wt)
}

fn ctx(repo: &Path, wts: &Path, threads: Vec<BoundThread>) -> InventoryContext {
    InventoryContext {
        threads,
        project_roots: vec![repo.to_path_buf()],
        managed_roots: vec![wts.to_path_buf()],
        managed_repos_root: None,
        managed_records: vec![],
    }
}

#[tokio::test]
async fn scan_lists_only_ignored_untracked_real_folders_and_counts_dsyms() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, _wts, wt) = project(dir.path());
    // A folder git does not ignore is never build output, whatever its name.
    std::fs::create_dir_all(wt.join("dist")).unwrap();
    let found = scan_many(
        &Git::default(),
        vec![(wt.clone(), repo.clone())],
        Duration::from_secs(10),
    )
    .await;
    let found = found.get(&wt).expect("scanned");
    assert_eq!(
        found.folders,
        vec!["target", "node_modules", "out"],
        "build/ holds a tracked file"
    );
    assert_eq!(found.dsym_count, 4);
    assert!(
        found.bytes.is_some_and(|b| b >= 64 * 1024),
        "measured: {:?}",
        found.bytes
    );

    // A link named node_modules (symlinkDirectories) is someone else's folder.
    std::fs::remove_dir_all(wt.join("node_modules")).unwrap();
    std::os::unix::fs::symlink(repo.join("src.rs"), wt.join("node_modules")).unwrap();
    // A target/ git does not ignore stays.
    std::fs::write(repo.join(".gitignore"), "node_modules\n/out\n").unwrap();
    std::fs::copy(repo.join(".gitignore"), wt.join(".gitignore")).unwrap();
    let found = scan_many(
        &Git::default(),
        vec![(wt.clone(), repo)],
        Duration::from_secs(10),
    )
    .await;
    assert_eq!(found.get(&wt).unwrap().folders, vec!["out"]);
}

#[tokio::test]
async fn eligible_keeps_a_folder_with_a_tracked_file_even_when_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let (_repo, _wts, wt) = project(dir.path());
    std::fs::write(wt.join("target/forced.txt"), "x").unwrap();
    git_in(&wt, &["add", "-f", "target/forced.txt"]);
    let (ok, notes) = eligible(&Git::default(), &wt, &["target".into(), "out".into()]).await;
    assert_eq!(ok, vec!["out"]);
    assert_eq!(notes, vec!["target: git tracks files in it"]);
}

#[tokio::test]
async fn clean_removes_build_output_and_keeps_source() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, wts, wt) = project(dir.path());
    let done = clean(
        &Git::default(),
        &ctx(&repo, &wts, vec![]),
        &wt,
        async |_: &Path| None,
    )
    .await
    .expect("cleaned");
    let removed: Vec<&str> = done.removed.iter().map(|f| f.0.as_str()).collect();
    assert_eq!(removed, vec!["target", "node_modules", "out"]);
    assert!(done.bytes_freed.is_some_and(|b| b.0 >= 64 * 1024));
    let notes: Vec<&str> = done.notes.iter().map(|n| n.0.as_str()).collect();
    assert_eq!(
        notes,
        vec!["build: git tracks files in it"],
        "a configured output with a tracked file stays"
    );
    for gone in ["target", "node_modules", "out"] {
        assert!(!wt.join(gone).exists(), "{gone} removed");
    }
    assert!(wt.join("src.rs").exists() && wt.join("build/keep.txt").exists());
    assert_eq!(
        git_in(&wt, &["status", "--porcelain"]),
        "",
        "nothing git knows changed"
    );
}

#[tokio::test]
async fn clean_refuses_main_busy_terminal_and_unknown_folders() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, wts, wt) = project(dir.path());
    let git = Git::default();
    let plain = ctx(&repo, &wts, vec![]);
    assert_eq!(
        clean(&git, &plain, &repo, async |_: &Path| None).await,
        Err(Refusal::MainCheckout)
    );
    let busy = ctx(
        &repo,
        &wts,
        vec![BoundThread {
            thread_id: "t".into(),
            title: "T".into(),
            status: "running".into(),
            worktree_path: wt.clone(),
            archived: false,
            busy: true,
            unfinished: true,
        }],
    );
    assert_eq!(
        clean(&git, &busy, &wt, async |_: &Path| None).await,
        Err(Refusal::Busy)
    );
    assert_eq!(
        clean(&git, &plain, &wt, async |_: &Path| Some(
            "open terminal".into()
        ))
        .await,
        Err(Refusal::InUse("open terminal".into()))
    );
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    assert!(matches!(
        clean(&git, &plain, &elsewhere, async |_: &Path| None).await,
        Err(Refusal::NotAWorktree(_))
    ));
    assert!(
        wt.join("target").exists() && wt.join("node_modules").exists(),
        "nothing removed"
    );
}

// Review P1: a folder holding a git repository of its own (its tracked files are invisible to the
// outer ls-files) is kept, and the folder next to it still goes.
#[tokio::test]
async fn clean_keeps_a_folder_with_a_nested_repository() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, wts, wt) = project(dir.path());
    let nested = wt.join("target/vendored");
    std::fs::create_dir_all(&nested).unwrap();
    git_in(&nested, &["init", "-q"]);
    std::fs::write(nested.join("work.txt"), "uncommitted").unwrap();
    let done = clean(
        &Git::default(),
        &ctx(&repo, &wts, vec![]),
        &wt,
        async |_: &Path| None,
    )
    .await
    .expect("cleaned");
    let removed: Vec<&str> = done.removed.iter().map(|f| f.0.as_str()).collect();
    assert_eq!(removed, vec!["node_modules", "out"]);
    assert!(
        done.notes
            .iter()
            .any(|n| n.0 == "target: holds a git repository of its own")
    );
    assert!(nested.join("work.txt").exists());
}

// Review P1: the worktree's exclusive lease is held from before the terminal check to the end of
// the removal (no run can start meanwhile), and a run already holding it refuses the clean.
#[tokio::test]
async fn clean_runs_under_the_worktree_lease() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, wts, wt) = project(dir.path());
    let git = Git::default();
    let plain = ctx(&repo, &wts, vec![]);
    let run = crate::worktree::lease::try_share(&wt).expect("a run holds the worktree");
    assert_eq!(
        clean(&git, &plain, &wt, async |_: &Path| None).await,
        Err(Refusal::Busy)
    );
    drop(run);
    let probe = wt.clone();
    let done = clean(&git, &plain, &wt, async move |_: &Path| {
        assert!(
            crate::worktree::lease::try_share(&probe).is_err(),
            "no run starts while it cleans"
        );
        None
    })
    .await
    .expect("cleaned");
    assert_eq!(done.removed.len(), 3);
    assert!(
        crate::worktree::lease::try_share(&wt).is_ok(),
        "released after"
    );
}

// Review P1: a configured output reached through a link at any step, or resolving elsewhere, is not
// removed.
#[test]
fn still_inside_refuses_links_on_the_way() {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let outside = root.join("outside/app/.next");
    std::fs::create_dir_all(&outside).unwrap();
    let wt = root.join("wt");
    std::fs::create_dir_all(wt.join("packages/real/.next")).unwrap();
    std::os::unix::fs::symlink(root.join("outside"), wt.join("packages/linked")).unwrap();
    assert!(still_inside(&wt, "packages/real/.next"));
    assert!(!still_inside(&wt, "packages/linked/app/.next"));
    assert!(!still_inside(&wt, "packages/missing"));
}

/// P0-1: an inventory measures each build-output folder once and the next one reuses the size.
#[tokio::test]
async fn repeated_scans_measure_build_output_once() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, _wts, wt) = project(dir.path());
    let items = vec![(wt.clone(), repo.clone())];
    let first = scan_many(&Git::default(), items.clone(), Duration::from_secs(10)).await;
    let second = scan_many(&Git::default(), items, Duration::from_secs(10)).await;
    let bytes = first.get(&wt).expect("scanned").bytes;
    assert!(bytes.is_some(), "{first:?}");
    assert_eq!(second.get(&wt).expect("scanned").bytes, bytes);
    for folder in ["target", "node_modules", "out"] {
        assert_eq!(
            disk_usage::test_hooks::walks(&wt.join(folder)),
            1,
            "{folder} was walked again"
        );
    }
}

/// P0-1: a build-output folder too large for one inventory's budget is not walked again by the
/// next inventory, even with a larger budget.
#[tokio::test]
async fn a_build_folder_over_budget_is_not_rewalked_by_the_next_scan() {
    let dir = tempfile::tempdir().unwrap();
    let (repo, _wts, wt) = project(dir.path());
    let modules = wt.join("node_modules");
    for index in 0..600 {
        std::fs::write(modules.join(format!("m{index}.js")), "x").unwrap();
    }
    disk_usage::test_hooks::force_out_of_time(&modules);
    let items = vec![(wt.clone(), repo.clone())];
    let first = scan_many(&Git::default(), items.clone(), Duration::from_secs(5)).await;
    let second = scan_many(&Git::default(), items, Duration::from_secs(30)).await;
    assert_eq!(first.get(&wt).expect("scanned").bytes, None);
    assert_eq!(second.get(&wt).expect("scanned").bytes, None);
    assert_eq!(disk_usage::test_hooks::walks(&modules), 1);
}
