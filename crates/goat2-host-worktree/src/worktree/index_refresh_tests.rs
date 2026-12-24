//! Index refresh tests on real repositories (every OS). A clean filter appends one byte to a
//! counter file each time git hashes a file, so the tests see re-hashing itself, not a timing.

use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::create::{CreateWorktreeInput, create_worktree};
use super::git::Git;
use super::index_refresh::{
    DeferredOutcome, IndexRefresh, IndexStamp, deferred_refresh, install_refreshed_copy,
    refresh_new_worktree_index,
};

/// Tracked files besides .gitattributes, all "content N\n" (one length).
const FILES: usize = 6;

fn git_output(cwd: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut cmd = goat2_host_testkit::git();
    cmd.args([
        "-c",
        "user.name=GOAT Test",
        "-c",
        "user.email=test@goat.invalid",
        "-c",
        "commit.gpgsign=false",
    ])
    .args(args)
    .current_dir(cwd);
    for (key, value) in envs {
        cmd.env(key, value);
    }
    let out = cmd.output().expect("git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn git(cwd: &Path, args: &[&str]) -> String {
    String::from_utf8_lossy(&git_output(cwd, args, &[]).stdout)
        .trim()
        .to_string()
}

fn set_mtime(path: &Path, at: SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(at)
        .unwrap();
}

fn whole_second(secs_ago: u64) -> (u64, SystemTime) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let second = now - secs_ago;
    (second, UNIX_EPOCH + Duration::from_secs(second))
}

struct Probe {
    _dir: tempfile::TempDir,
    dir: PathBuf,
    root: PathBuf,
    counter: PathBuf,
}

/// A repository whose clean filter counts hashes, with FILES committed files.
fn probe_repo() -> Probe {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_path_buf();
    let root = base.join("repo");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    let counter = base.join("hashed");
    let counter_arg = counter.to_string_lossy().replace('\\', "/");
    git(
        &root,
        &[
            "config",
            "filter.probe.clean",
            &format!("printf x >> '{counter_arg}'; cat"),
        ],
    );
    std::fs::write(root.join(".gitattributes"), "* filter=probe\n").unwrap();
    for i in 0..FILES {
        std::fs::write(root.join(format!("f{i}.txt")), format!("content {i}\n")).unwrap();
    }
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "init"]);
    let _ = std::fs::remove_file(&counter);
    Probe {
        _dir: dir,
        dir: base,
        root,
        counter,
    }
}

impl Probe {
    /// The probe repository with a linked worktree added by plain git (no GOAT refresh).
    fn with_worktree() -> (Self, PathBuf) {
        let probe = probe_repo();
        let worktree = probe.dir.join("wt");
        let worktree_arg = worktree.to_string_lossy().into_owned();
        git(
            &probe.root,
            &["worktree", "add", "-q", "-b", "wt", &worktree_arg],
        );
        let _ = std::fs::remove_file(&probe.counter);
        (probe, worktree)
    }

    fn hashed(&self) -> usize {
        std::fs::metadata(&self.counter).map_or(0, |m| m.len() as usize)
    }

    /// A status read as the host makes it (no optional locks): (files hashed, porcelain).
    fn lock_free_status(&self, worktree: &Path) -> (usize, String) {
        let before = self.hashed();
        let out = git_output(
            worktree,
            &["status", "--porcelain"],
            &[("GIT_OPTIONAL_LOCKS", "0")],
        );
        let porcelain = String::from_utf8_lossy(&out.stdout).trim_end().to_string();
        (self.hashed() - before, porcelain)
    }
}

fn tracked(worktree: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = (0..FILES)
        .map(|i| worktree.join(format!("f{i}.txt")))
        .collect();
    files.push(worktree.join(".gitattributes"));
    files
}

fn index_of(worktree: &Path) -> PathBuf {
    worktree.join(git(worktree, &["rev-parse", "--git-path", "index"]))
}

/// Puts every entry in the racy state: index and files all stamped `second`, the index recording it.
fn make_racy(worktree: &Path, at: SystemTime) {
    for file in tracked(worktree) {
        set_mtime(&file, at);
    }
    git(worktree, &["update-index", "-q", "--refresh"]);
    set_mtime(&index_of(worktree), at);
}

/// Waits for a deferred pass, which must install its copy.
async fn settle(refresh: IndexRefresh) {
    match refresh {
        IndexRefresh::Done => {}
        IndexRefresh::Deferred(pass) => {
            assert_eq!(pass.await.unwrap(), DeferredOutcome::Installed);
        }
        IndexRefresh::Skipped(reason) => panic!("the refresh was skipped: {reason}"),
    }
}

#[tokio::test]
async fn a_stat_dirty_checkout_is_hashed_on_every_lock_free_read_until_refreshed() {
    let (probe, worktree) = Probe::with_worktree();
    let (_, hour_ago) = whole_second(3600);
    for file in tracked(&worktree) {
        set_mtime(&file, hour_ago);
    }
    let first = probe.lock_free_status(&worktree).0;
    let second = probe.lock_free_status(&worktree).0;
    assert!(
        first > FILES && second > FILES,
        "a stat-dirty checkout is hashed on every read ({first}, {second})"
    );

    settle(refresh_new_worktree_index(&Git::default(), &worktree).await).await;

    assert_eq!(
        probe.lock_free_status(&worktree),
        (0, String::new()),
        "after the refresh a lock-free read hashes nothing and sees no change"
    );
    assert_eq!(probe.lock_free_status(&worktree).0, 0);
}

#[tokio::test]
async fn every_content_edit_after_the_refresh_is_reported() {
    let (probe, worktree) = Probe::with_worktree();
    settle(refresh_new_worktree_index(&Git::default(), &worktree).await).await;
    for i in 0..FILES {
        // Same length as "content N\n": only the bytes differ.
        std::fs::write(worktree.join(format!("f{i}.txt")), format!("CONTENT {i}\n")).unwrap();
    }
    let (_, porcelain) = probe.lock_free_status(&worktree);
    let mut reported: Vec<&str> = porcelain.lines().collect();
    reported.sort_unstable();
    let expected: Vec<String> = (0..FILES).map(|i| format!(" M f{i}.txt")).collect();
    assert_eq!(reported, expected);
}

/// An edit to an entry in the index's own second, with its old mtime put back (and ctime not
/// trusted), is found by content before the refresh and must still be reported after it.
#[tokio::test]
async fn a_racy_edit_made_before_the_refresh_stays_reported() {
    let (probe, worktree) = Probe::with_worktree();
    git(&worktree, &["config", "core.trustctime", "false"]);
    let (_, racy_second) = whole_second(120);
    make_racy(&worktree, racy_second);
    let edited = worktree.join("f1.txt");
    std::fs::write(&edited, "CHANGED 1\n").unwrap();
    set_mtime(&edited, racy_second);
    assert_eq!(probe.lock_free_status(&worktree).1, " M f1.txt");

    settle(refresh_new_worktree_index(&Git::default(), &worktree).await).await;

    assert_eq!(
        probe.lock_free_status(&worktree),
        (1, " M f1.txt".to_string()),
        "only the edited file is hashed again, and it is still reported"
    );
}

/// The background pass (the refresh fell in the checkout's second): a copy stamped with that second
/// is refreshed and installed; the racy edit stays reported, the rest is no longer hashed.
#[tokio::test]
async fn the_background_pass_refreshes_a_copy_in_the_checkout_second() {
    let (probe, worktree) = Probe::with_worktree();
    git(&worktree, &["config", "core.trustctime", "false"]);
    let (second, at) = whole_second(120);
    make_racy(&worktree, at);
    let edited = worktree.join("f2.txt");
    std::fs::write(&edited, "CHANGED 2\n").unwrap();
    set_mtime(&edited, at);
    let index = index_of(&worktree);

    let outcome = deferred_refresh(&Git::default(), &worktree, &index, second).await;

    assert_eq!(outcome, DeferredOutcome::Installed);
    assert_eq!(
        probe.lock_free_status(&worktree),
        (1, " M f2.txt".to_string())
    );
    let leftovers: Vec<String> = std::fs::read_dir(index.parent().unwrap())
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|name| name.contains("goat2-refresh") || name.ends_with(".lock"))
        .collect();
    assert!(leftovers.is_empty(), "left behind: {leftovers:?}");
}

#[test]
fn an_unchanged_index_is_replaced_by_the_refreshed_copy() {
    let dir = tempfile::tempdir().unwrap();
    let (index, copy) = (dir.path().join("index"), dir.path().join("copy"));
    std::fs::write(&index, "old").unwrap();
    std::fs::write(&copy, "refreshed").unwrap();
    let stamp = IndexStamp::read(&index).unwrap();
    assert_eq!(
        install_refreshed_copy(&index, &copy, &stamp),
        DeferredOutcome::Installed
    );
    assert_eq!(std::fs::read_to_string(&index).unwrap(), "refreshed");
    assert!(!dir.path().join("index.lock").exists());
}

#[test]
fn an_index_written_after_the_copy_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let (index, copy) = (dir.path().join("index"), dir.path().join("copy"));
    std::fs::write(&index, "old").unwrap();
    std::fs::write(&copy, "refreshed").unwrap();
    let stamp = IndexStamp::read(&index).unwrap();
    // An agent's git writes the index the way git does: a new file renamed over it. Same length and
    // mtime, so only the file's identity (inode; creation time on Windows) tells it apart.
    let theirs = dir.path().join("theirs");
    std::fs::write(&theirs, "new").unwrap();
    set_mtime(
        &theirs,
        std::fs::metadata(&index).unwrap().modified().unwrap(),
    );
    std::fs::rename(&theirs, &index).unwrap();
    assert_eq!(
        install_refreshed_copy(&index, &copy, &stamp),
        DeferredOutcome::IndexChanged
    );
    assert_eq!(std::fs::read_to_string(&index).unwrap(), "new");
    assert!(!dir.path().join("index.lock").exists());
}

#[test]
fn a_held_index_lock_is_never_touched() {
    let dir = tempfile::tempdir().unwrap();
    let (index, copy) = (dir.path().join("index"), dir.path().join("copy"));
    let lock = dir.path().join("index.lock");
    std::fs::write(&index, "old").unwrap();
    std::fs::write(&copy, "refreshed").unwrap();
    std::fs::write(&lock, "held by another git").unwrap();
    let stamp = IndexStamp::read(&index).unwrap();
    assert_eq!(
        install_refreshed_copy(&index, &copy, &stamp),
        DeferredOutcome::Locked
    );
    assert_eq!(
        std::fs::read_to_string(&lock).unwrap(),
        "held by another git"
    );
    assert_eq!(std::fs::read_to_string(&index).unwrap(), "old");
}

/// Wiring: a worktree made by [`create_worktree`] is not hashed again on lock-free reads (within
/// the 2 s a background pass may take; the wait is bounded and polls).
#[tokio::test]
async fn a_worktree_goat_creates_is_not_hashed_on_every_read() {
    let probe = probe_repo();
    let input = CreateWorktreeInput {
        cwd: probe.root.clone(),
        ref_name: "main".into(),
        new_branch: Some("index-refresh-wired".into()),
        base_ref_name: Some("main".into()),
        path: None,
        worktrees_directory: String::new(),
        default_dir: probe.dir.join("worktrees"),
        home: None,
        submodules: None,
        skip_setup_hook: false,
        gate_post_checkout_hook: false,
        reuse_existing_branch: false,
        adopt_existing_checkout: true,
        link_project_directories: true,
        carry_snapshot: None,
        carry_snapshot_oid: None,
    };
    let created = create_worktree(&Git::default(), &input, &|_| {})
        .await
        .expect("create");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut hashed = probe.lock_free_status(&created.path).0;
    while hashed > 0 && std::time::Instant::now() < deadline {
        // discipline-allow: test-fixed-sleep bounded poll (10 s) for the background pass's result, not a timing assumption
        tokio::time::sleep(Duration::from_millis(250)).await;
        hashed = probe.lock_free_status(&created.path).0;
    }
    assert_eq!(hashed, 0, "a new worktree is still hashed on every read");
}
