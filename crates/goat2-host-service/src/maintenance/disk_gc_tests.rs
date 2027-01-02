use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use super::*;

struct FakeDiskGcEnv {
    now: SystemTime,
    free_bytes_by_root: BTreeMap<PathBuf, u64>,
    default_free_bytes: Option<u64>,
    dirty_worktrees: BTreeMap<PathBuf, Result<bool, String>>,
    tracked_artifacts: BTreeMap<(PathBuf, PathBuf), Result<bool, String>>,
    live_pids: BTreeSet<u32>,
    locked_files: BTreeSet<PathBuf>,
    leased_worktrees: BTreeSet<PathBuf>,
    cancelled: bool,
    default_dirty: Result<bool, String>,
}

impl FakeDiskGcEnv {
    fn stale_clock() -> Self {
        Self {
            now: SystemTime::now() + Duration::from_secs(10 * 24 * 60 * 60),
            free_bytes_by_root: BTreeMap::new(),
            default_free_bytes: Some(100 * 1024 * 1024 * 1024),
            dirty_worktrees: BTreeMap::new(),
            tracked_artifacts: BTreeMap::new(),
            live_pids: BTreeSet::new(),
            locked_files: BTreeSet::new(),
            leased_worktrees: BTreeSet::new(),
            cancelled: false,
            default_dirty: Ok(false),
        }
    }

    fn set_free_bytes(&mut self, root: &Path, bytes: u64) {
        let canon = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        self.free_bytes_by_root.insert(canon, bytes);
    }

    fn set_dirty(&mut self, wt: &Path, result: Result<bool, String>) {
        let canon = fs::canonicalize(wt).unwrap_or_else(|_| wt.to_path_buf());
        self.dirty_worktrees.insert(canon, result);
    }

    fn set_tracked(&mut self, wt: &Path, rel: &Path, result: Result<bool, String>) {
        let canon = fs::canonicalize(wt).unwrap_or_else(|_| wt.to_path_buf());
        self.tracked_artifacts
            .insert((canon, rel.to_path_buf()), result);
    }

    fn lock_file(&mut self, path: &Path) {
        let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.locked_files.insert(canon);
    }
}

impl DiskGcEnv for FakeDiskGcEnv {
    fn now(&self) -> SystemTime {
        self.now
    }

    fn free_bytes(&self, path: &Path) -> Option<u64> {
        let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.free_bytes_by_root
            .get(&canon)
            .copied()
            .or(self.default_free_bytes)
    }

    fn is_git_worktree_dirty(&self, worktree: &Path) -> Result<bool, String> {
        let canon = fs::canonicalize(worktree).unwrap_or_else(|_| worktree.to_path_buf());
        self.dirty_worktrees
            .get(&canon)
            .cloned()
            .unwrap_or_else(|| self.default_dirty.clone())
    }

    fn has_git_tracked_files(&self, worktree: &Path, relative_path: &Path) -> Result<bool, String> {
        let canon = fs::canonicalize(worktree).unwrap_or_else(|_| worktree.to_path_buf());
        self.tracked_artifacts
            .get(&(canon, relative_path.to_path_buf()))
            .cloned()
            .unwrap_or(Ok(false))
    }

    fn is_pid_alive(&self, pid: u32) -> bool {
        self.live_pids.contains(&pid)
    }

    fn is_file_locked(&self, path: &Path) -> bool {
        let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.locked_files.contains(&canon)
    }

    fn try_acquire_workspace_lease(
        &self,
        worktree: &Path,
    ) -> Result<Option<WorkspaceLeaseGuard>, String> {
        let canon = fs::canonicalize(worktree).unwrap_or_else(|_| worktree.to_path_buf());
        if self.leased_worktrees.contains(&canon) {
            Err("held by active run".to_owned())
        } else {
            Ok(None)
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled
    }
}

fn make_worktree_fixture(parent: &Path, name: &str, target_payload: &[u8]) -> PathBuf {
    let wt = parent.join(name);
    fs::create_dir_all(wt.join(".git")).unwrap();
    fs::create_dir_all(wt.join("src")).unwrap();
    fs::write(wt.join("src/lib.rs"), b"pub fn ok() {}\n").unwrap();
    fs::write(wt.join("Cargo.lock"), b"# checked-in lockfile\n").unwrap();
    fs::create_dir_all(wt.join("target/debug")).unwrap();
    fs::write(wt.join("target/debug/app.bin"), target_payload).unwrap();
    wt
}

fn base_policy(home_dir: &Path) -> DiskGcPolicy {
    DiskGcPolicy {
        home_dir: Some(home_dir.to_path_buf()),
        ..DiskGcPolicy::default()
    }
}

#[test]
fn dry_run_plans_stale_worktree_with_cargo_lock_and_apply_removes_only_build_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let wt_root = home.join("worktrees");
    fs::create_dir_all(&wt_root).unwrap();
    let wt = make_worktree_fixture(&wt_root, "feat-clean", &[b'x'; 4096]);

    let env = FakeDiskGcEnv::stale_clock();
    let mut policy = base_policy(&home);
    policy.dry_run = true;

    let dry = run_disk_gc_with_env(&[DiskGcRoot::worktrees(&wt_root)], &policy, &env);
    assert!(dry.dry_run);
    assert_eq!(dry.scanned_worktrees, 1);
    assert_eq!(dry.reclaimable_bytes, 4096);
    assert_eq!(dry.reclaimed_bytes, 0);
    assert_eq!(dry.removed_entries, 0);
    assert_eq!(dry.entries.len(), 1);
    assert_eq!(dry.entries[0].outcome, DiskGcOutcome::Planned);
    assert!(wt.join("target/debug/app.bin").exists());

    policy.dry_run = false;
    let applied = run_disk_gc_with_env(&[DiskGcRoot::worktrees(&wt_root)], &policy, &env);
    assert!(!applied.dry_run);
    #[cfg(unix)]
    {
        assert_eq!(applied.removed_entries, 1);
        assert_eq!(applied.reclaimed_bytes, 4096);
        assert_eq!(applied.entries[0].outcome, DiskGcOutcome::Removed);
        assert!(!wt.join("target").exists());
    }
    #[cfg(not(unix))]
    {
        assert_eq!(applied.removed_entries, 0);
        assert_eq!(applied.reclaimed_bytes, 0);
        assert_eq!(
            applied.entries[0].outcome,
            DiskGcOutcome::RefusedUnsupportedPlatform
        );
        assert!(wt.join("target/debug/app.bin").exists());
    }
    assert!(wt.join("src/lib.rs").exists());
    assert!(wt.join("Cargo.lock").exists());
    assert!(wt.join(".git").exists());
}

#[test]
fn refuses_active_dirty_locked_tracked_nested_git_and_live_pid_worktrees() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let wt_root = home.join("worktrees");
    fs::create_dir_all(&wt_root).unwrap();

    let active_wt = make_worktree_fixture(&wt_root, "wt-active", b"1111");
    let dirty_wt = make_worktree_fixture(&wt_root, "wt-dirty", b"2222");
    let git_err_wt = make_worktree_fixture(&wt_root, "wt-git-err", b"3333");
    let git_lock_wt = make_worktree_fixture(&wt_root, "wt-git-lock", b"4444");
    fs::write(git_lock_wt.join(".git/index.lock"), b"").unwrap();
    let cargo_lock_wt = make_worktree_fixture(&wt_root, "wt-cargo-lock", b"5555");
    let cargo_lock = cargo_lock_wt.join("target/.cargo-lock");
    fs::write(&cargo_lock, b"").unwrap();
    let pid_wt = make_worktree_fixture(&wt_root, "wt-live-pid", b"6666");
    fs::write(pid_wt.join("agent.pid"), b"424242\n").unwrap();
    let tracked_wt = make_worktree_fixture(&wt_root, "wt-tracked", b"7777");
    let nested_git_wt = make_worktree_fixture(&wt_root, "wt-nested-git", b"8888");
    fs::create_dir_all(nested_git_wt.join("target/subrepo/.git")).unwrap();
    let leased_wt = make_worktree_fixture(&wt_root, "wt-leased", b"9999");

    let mut env = FakeDiskGcEnv::stale_clock();
    env.set_dirty(&dirty_wt, Ok(true));
    env.set_dirty(&git_err_wt, Err("git exited 128".into()));
    env.lock_file(&cargo_lock);
    env.live_pids.insert(424242);
    env.set_tracked(&tracked_wt, Path::new("target"), Ok(true));
    env.leased_worktrees
        .insert(fs::canonicalize(&leased_wt).unwrap());

    let mut policy = base_policy(&home);
    policy.dry_run = false;
    policy.active_worktrees.insert(active_wt.clone());

    let report = run_disk_gc_with_env(&[DiskGcRoot::worktrees(&wt_root)], &policy, &env);
    assert_eq!(report.removed_entries, 0);
    assert_eq!(report.refused_entries, 9);

    let outcome_for = |wt: &Path| {
        let canon = fs::canonicalize(wt).unwrap().display().to_string();
        report
            .entries
            .iter()
            .find(|e| e.path.starts_with(&canon))
            .map(|e| e.outcome)
            .expect("entry recorded")
    };
    assert_eq!(
        outcome_for(&active_wt),
        DiskGcOutcome::RefusedActiveWorktree
    );
    assert_eq!(outcome_for(&dirty_wt), DiskGcOutcome::RefusedDirtyWorktree);
    assert_eq!(
        outcome_for(&git_err_wt),
        DiskGcOutcome::RefusedDirtyWorktree
    );
    assert_eq!(outcome_for(&git_lock_wt), DiskGcOutcome::RefusedLiveLock);
    assert_eq!(outcome_for(&cargo_lock_wt), DiskGcOutcome::RefusedLiveLock);
    assert_eq!(outcome_for(&pid_wt), DiskGcOutcome::RefusedLivePid);
    assert_eq!(
        outcome_for(&tracked_wt),
        DiskGcOutcome::RefusedProtectedContent
    );
    assert_eq!(
        outcome_for(&nested_git_wt),
        DiskGcOutcome::RefusedProtectedContent
    );
    assert_eq!(
        outcome_for(&leased_wt),
        DiskGcOutcome::RefusedActiveWorktree
    );

    for wt in [
        &active_wt,
        &dirty_wt,
        &git_err_wt,
        &git_lock_wt,
        &cargo_lock_wt,
        &pid_wt,
        &tracked_wt,
        &nested_git_wt,
        &leased_wt,
    ] {
        assert!(wt.join("target/debug/app.bin").exists());
    }
}

#[test]
fn real_git_status_and_ls_files_refuse_dirty_and_tracked_artifacts() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let wt_root = home.join("worktrees");
    let repo = wt_root.join("real-repo");
    fs::create_dir_all(&repo).unwrap();

    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .output()
            .expect("git available");
        assert!(out.status.success(), "git {args:?}: {:?}", out.stderr);
    };
    run_git(&["init", "-q"]);
    run_git(&["config", "user.email", "test@example.invalid"]);
    run_git(&["config", "user.name", "Test"]);
    fs::write(repo.join(".gitignore"), b"target/\n").unwrap();
    fs::write(repo.join("tracked.txt"), b"clean\n").unwrap();
    fs::create_dir_all(repo.join("tracked-dir")).unwrap();
    fs::write(repo.join("tracked-dir/keep.txt"), b"committed\n").unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-q", "-m", "init"]);
    fs::create_dir_all(repo.join("target")).unwrap();
    fs::write(repo.join("target/artifact.o"), b"obj").unwrap();

    struct RealGitStaleEnv {
        now: SystemTime,
    }
    impl DiskGcEnv for RealGitStaleEnv {
        fn now(&self) -> SystemTime {
            self.now
        }
        fn free_bytes(&self, _path: &Path) -> Option<u64> {
            Some(100 * 1024 * 1024 * 1024)
        }
        fn is_git_worktree_dirty(&self, worktree: &Path) -> Result<bool, String> {
            SystemDiskGcEnv.is_git_worktree_dirty(worktree)
        }
        fn has_git_tracked_files(
            &self,
            worktree: &Path,
            relative_path: &Path,
        ) -> Result<bool, String> {
            SystemDiskGcEnv.has_git_tracked_files(worktree, relative_path)
        }
        fn is_pid_alive(&self, pid: u32) -> bool {
            SystemDiskGcEnv.is_pid_alive(pid)
        }
        fn is_file_locked(&self, path: &Path) -> bool {
            SystemDiskGcEnv.is_file_locked(path)
        }
    }

    let env = RealGitStaleEnv {
        now: SystemTime::now() + Duration::from_secs(10 * 24 * 60 * 60),
    };
    let mut policy = base_policy(&home);
    policy.dry_run = true;
    policy.artifact_relative_paths = vec![PathBuf::from("target"), PathBuf::from("tracked-dir")];

    // Dirty repo must be refused before scanning artifacts.
    fs::write(repo.join("tracked.txt"), b"modified\n").unwrap();
    let dirty = run_disk_gc_with_env(&[DiskGcRoot::worktrees(&wt_root)], &policy, &env);
    assert_eq!(
        dirty.entries[0].outcome,
        DiskGcOutcome::RefusedDirtyWorktree
    );

    // Clean repo: ignored target/ is planned, committed tracked-dir/ is refused.
    fs::write(repo.join("tracked.txt"), b"clean\n").unwrap();
    let clean = run_disk_gc_with_env(&[DiskGcRoot::worktrees(&wt_root)], &policy, &env);
    assert_eq!(clean.entries.len(), 2);
    assert_eq!(clean.entries[0].outcome, DiskGcOutcome::Planned);
    assert_eq!(
        clean.entries[1].outcome,
        DiskGcOutcome::RefusedProtectedContent
    );
    assert_eq!(clean.reclaimable_bytes, 3);
}

#[cfg(unix)]
#[test]
fn refuses_symlinks_for_root_worktree_target_and_nested_escape() {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let wt_root = home.join("worktrees");
    let outside = tmp.path().join("outside-secret");
    fs::create_dir_all(&wt_root).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.txt"), b"precious").unwrap();

    let link_root = home.join("worktrees-link");
    symlink(&wt_root, &link_root).unwrap();
    symlink(&outside, wt_root.join("wt-link")).unwrap();

    let wt_target_link = wt_root.join("wt-target-link");
    fs::create_dir_all(wt_target_link.join(".git")).unwrap();
    symlink(&outside, wt_target_link.join("target")).unwrap();

    let wt_nested_escape = make_worktree_fixture(&wt_root, "wt-nested-escape", b"abc");
    symlink(&outside, wt_nested_escape.join("target/escape")).unwrap();

    let env = FakeDiskGcEnv::stale_clock();
    let mut policy = base_policy(&home);
    policy.dry_run = false;

    let report = run_disk_gc_with_env(
        &[
            DiskGcRoot::worktrees(&link_root),
            DiskGcRoot::worktrees(&wt_root),
        ],
        &policy,
        &env,
    );
    assert_eq!(report.removed_entries, 0);
    assert!(
        report
            .entries
            .iter()
            .all(|e| e.outcome == DiskGcOutcome::RefusedSymlink),
        "{:?}",
        report.entries
    );
    assert!(outside.join("keep.txt").exists());
}

#[test]
fn refuses_filesystem_root_home_and_live_data_dir_roots() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data_dir = home.join(".goat2");
    let threads_dir = data_dir.join("threads");
    fs::create_dir_all(&threads_dir).unwrap();
    fs::write(data_dir.join("host.json"), b"{}").unwrap();

    let env = FakeDiskGcEnv::stale_clock();
    let mut policy = base_policy(&home);
    policy.data_dir = Some(data_dir.clone());
    policy.dry_run = false;

    let fs_root = if cfg!(windows) {
        PathBuf::from(r"C:\")
    } else {
        PathBuf::from("/")
    };

    let report = run_disk_gc_with_env(
        &[
            DiskGcRoot::scratch(fs_root),
            DiskGcRoot::scratch(&home),
            DiskGcRoot::scratch(&data_dir),
            DiskGcRoot::scratch(&threads_dir),
        ],
        &policy,
        &env,
    );
    assert_eq!(report.scanned_roots, 0);
    assert_eq!(report.refused_entries, 4);
    assert!(
        report
            .entries
            .iter()
            .all(|e| e.outcome == DiskGcOutcome::RefusedUnsafeRoot),
        "{:?}",
        report.entries
    );
}

#[test]
fn per_root_low_disk_tightens_only_pressured_root_and_scratch_protects_top_level_markers() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let low_root = home.join("vol-low/scratch");
    let healthy_root = home.join("vol-ok/scratch");
    let low_entry = low_root.join("old-run");
    let ok_entry = healthy_root.join("other-run");
    fs::create_dir_all(&low_entry).unwrap();
    fs::write(low_entry.join("blob.tmp"), [b'z'; 512]).unwrap();
    fs::create_dir_all(&ok_entry).unwrap();
    fs::write(ok_entry.join("blob.tmp"), [b'y'; 256]).unwrap();

    // Top-level protected/lock/PID entries inside scratch and a scratch root that is itself a
    // git checkout must never be removed.
    let git_root = home.join("vol-git/checkout");
    fs::create_dir_all(git_root.join(".git")).unwrap();
    fs::create_dir_all(git_root.join("stale-sibling")).unwrap();
    fs::create_dir_all(low_root.join("nested-repo/.git")).unwrap();
    fs::write(low_root.join("goat.jsonl"), b"{}\n").unwrap();
    fs::write(low_root.join("run.lock"), b"").unwrap();
    fs::write(low_root.join("agent.pid"), b"77777\n").unwrap();

    // 2 days old: below 7-day normal TTL, above 1-day low-disk TTL.
    let mut env = FakeDiskGcEnv::stale_clock();
    env.now = SystemTime::now() + Duration::from_secs(2 * 24 * 60 * 60);
    env.set_free_bytes(&low_root, 10 * 1024 * 1024 * 1024);
    env.set_free_bytes(&healthy_root, 100 * 1024 * 1024 * 1024);
    env.live_pids.insert(77777);

    let mut policy = base_policy(&home);
    policy.dry_run = false;
    policy.min_age = Duration::from_secs(7 * 24 * 60 * 60);
    policy.low_disk_free_bytes = Some(40 * 1024 * 1024 * 1024);
    policy.low_disk_min_age = Duration::from_secs(24 * 60 * 60);

    let report = run_disk_gc_with_env(
        &[
            DiskGcRoot::scratch(&low_root),
            DiskGcRoot::scratch(&healthy_root),
            DiskGcRoot::scratch(&git_root),
        ],
        &policy,
        &env,
    );
    assert!(report.low_disk_triggered);
    assert_eq!(report.skipped_entries, 1);
    #[cfg(unix)]
    {
        assert_eq!(report.removed_entries, 1);
        assert_eq!(report.reclaimed_bytes, 512);
        assert_eq!(report.refused_entries, 5);
        assert!(!low_entry.exists());
    }
    #[cfg(not(unix))]
    {
        assert_eq!(report.removed_entries, 0);
        assert_eq!(report.reclaimed_bytes, 0);
        assert_eq!(report.refused_entries, 6);
        assert!(low_entry.exists());
    }
    assert!(ok_entry.exists());
    assert!(git_root.join("stale-sibling").exists());
    assert!(low_root.join("nested-repo/.git").exists());
    assert!(low_root.join("goat.jsonl").exists());
    assert!(low_root.join("run.lock").exists());
    assert!(low_root.join("agent.pid").exists());
}
