use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use super::cow_seed::{
    CowCloneError, CowCloner, CowFallbackCheckoutConfig, CowFallbackReason, CowSeedOutcome,
    OsCowCloner, TemplateCleanliness, execute_cow_seed_or_fallback, plan_cow_seed,
    purge_worktree_except_git, try_acquire_exclusive_template_lock,
};
use super::create::{CreateWorktreeInput, create_worktree};
use super::git::{Git, GitOptions};

pub(super) fn git_sync(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?} failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

pub(super) fn make_repo(dir: &Path) {
    git_sync(dir, &["init", "-b", "main"]);
    fs::create_dir_all(dir.join("src/nested")).unwrap();
    fs::write(dir.join("README.md"), "hello world\n").unwrap();
    fs::write(
        dir.join("src/nested/lib.rs"),
        "pub fn answer() -> u32 { 42 }\n",
    )
    .unwrap();
    let script = dir.join("run.sh");
    fs::write(&script, "#!/bin/sh\necho ok\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("README.md", dir.join("link.md")).unwrap();
    git_sync(dir, &["add", "-A"]);
    git_sync(dir, &["commit", "-m", "initial"]);
}

struct SimulatedCowCloner {
    cloned_files: Mutex<Vec<PathBuf>>,
    fail_unsupported: AtomicBool,
    mutate_template_on_clone: Mutex<Option<PathBuf>>,
}

impl SimulatedCowCloner {
    fn succeeding() -> Self {
        Self {
            cloned_files: Mutex::new(Vec::new()),
            fail_unsupported: AtomicBool::new(false),
            mutate_template_on_clone: Mutex::new(None),
        }
    }

    fn unsupported() -> Self {
        Self {
            cloned_files: Mutex::new(Vec::new()),
            fail_unsupported: AtomicBool::new(true),
            mutate_template_on_clone: Mutex::new(None),
        }
    }
}

impl CowCloner for SimulatedCowCloner {
    fn clone_file(&self, src: &Path, dst: &Path) -> Result<(), CowCloneError> {
        if self.fail_unsupported.load(Ordering::SeqCst) {
            return Err(CowCloneError::UnsupportedFilesystem);
        }
        fs::copy(src, dst).map_err(CowCloneError::Io)?;
        let meta = fs::symlink_metadata(src).map_err(CowCloneError::Io)?;
        fs::set_permissions(
            dst,
            fs::Permissions::from_mode(meta.permissions().mode() & 0o777),
        )
        .map_err(CowCloneError::Io)?;
        self.cloned_files.lock().unwrap().push(dst.to_path_buf());
        if let Some(dirty_path) = self.mutate_template_on_clone.lock().unwrap().take() {
            fs::write(dirty_path, "mid-seed-race\n").map_err(CowCloneError::Io)?;
        }
        Ok(())
    }
}

#[tokio::test]
async fn cow_seed_succeeds_on_pure_clean_and_ignored_containing_templates() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    make_repo(&repo);
    let git = Git::default();

    // 1) PureClean template: clones files + symlink + executable mode, leaves clean git status.
    let plan = plan_cow_seed(&git, &repo, "HEAD", false, false)
        .await
        .expect("pure clean repo must be eligible");
    assert_eq!(plan.cleanliness, TemplateCleanliness::PureClean);

    let wt1 = tmp.path().join("wt-pure");
    git_sync(
        &repo,
        &[
            "worktree",
            "add",
            "--no-checkout",
            "-b",
            "feat-pure",
            "--",
            wt1.to_str().unwrap(),
            "HEAD",
        ],
    );
    let cloner = Arc::new(SimulatedCowCloner::succeeding());
    let outcome = execute_cow_seed_or_fallback(
        &git,
        &plan,
        &wt1,
        cloner.clone(),
        CowFallbackCheckoutConfig::default(),
    )
    .await
    .expect("seed pure");
    assert!(matches!(outcome, CowSeedOutcome::Seeded { cloned_entries } if cloned_entries >= 4));
    assert_eq!(
        fs::read_to_string(wt1.join("README.md")).unwrap(),
        "hello world\n"
    );
    assert_eq!(
        fs::read_to_string(wt1.join("src/nested/lib.rs")).unwrap(),
        "pub fn answer() -> u32 { 42 }\n"
    );
    assert_eq!(
        fs::symlink_metadata(wt1.join("run.sh"))
            .unwrap()
            .permissions()
            .mode()
            & 0o111,
        0o111
    );
    assert!(
        fs::symlink_metadata(wt1.join("link.md"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(
        git_sync(&wt1, &["status", "--porcelain=v1"])
            .trim()
            .is_empty()
    );
    drop(plan);

    // 2) CleanWithIgnored template (.gitignore + target/ + .env): clones ONLY tracked files,
    //    NEVER leaks ignored build dirs or .env secrets into the new worktree.
    fs::write(repo.join(".gitignore"), "target/\n.env\n").unwrap();
    git_sync(&repo, &["add", ".gitignore"]);
    git_sync(&repo, &["commit", "-m", "add gitignore"]);
    fs::create_dir_all(repo.join("target")).unwrap();
    fs::write(repo.join("target/big.bin"), "build-output").unwrap();
    fs::write(repo.join(".env"), "SECRET=do-not-clone\n").unwrap();

    let plan2 = plan_cow_seed(&git, &repo, "HEAD", false, false)
        .await
        .expect("ignored-only repo must be eligible in tracked-only mode");
    assert_eq!(plan2.cleanliness, TemplateCleanliness::CleanWithIgnored);

    let wt2 = tmp.path().join("wt-ignored");
    git_sync(
        &repo,
        &[
            "worktree",
            "add",
            "--no-checkout",
            "-b",
            "feat-ignored",
            "--",
            wt2.to_str().unwrap(),
            "HEAD",
        ],
    );
    let cloner2 = Arc::new(SimulatedCowCloner::succeeding());
    let outcome2 = execute_cow_seed_or_fallback(
        &git,
        &plan2,
        &wt2,
        cloner2.clone(),
        CowFallbackCheckoutConfig::default(),
    )
    .await
    .expect("seed tracked only");
    assert!(matches!(outcome2, CowSeedOutcome::Seeded { .. }));
    assert!(
        !wt2.join("target").exists(),
        "ignored target/ must never be cloned"
    );
    assert!(
        !wt2.join(".env").exists(),
        "ignored .env must never be cloned"
    );
    assert!(
        git_sync(&wt2, &["status", "--porcelain=v1"])
            .trim()
            .is_empty()
    );
}

#[tokio::test]
async fn cow_seed_falls_back_transparently_on_unsupported_fs_and_toctou_race() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    make_repo(&repo);
    let git = Git::default();

    // 1) Injected UnsupportedFilesystem fallback -> normal git checkout completes cleanly.
    let plan = plan_cow_seed(&git, &repo, "HEAD", false, false)
        .await
        .unwrap();
    let wt_unsup = tmp.path().join("wt-unsup");
    git_sync(
        &repo,
        &[
            "worktree",
            "add",
            "--no-checkout",
            "-b",
            "feat-unsup",
            "--",
            wt_unsup.to_str().unwrap(),
            "HEAD",
        ],
    );
    let outcome = execute_cow_seed_or_fallback(
        &git,
        &plan,
        &wt_unsup,
        Arc::new(SimulatedCowCloner::unsupported()),
        CowFallbackCheckoutConfig::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        outcome,
        CowSeedOutcome::Fallback(CowFallbackReason::UnsupportedFilesystem)
    );
    assert_eq!(
        fs::read_to_string(wt_unsup.join("README.md")).unwrap(),
        "hello world\n"
    );
    assert!(
        git_sync(&wt_unsup, &["status", "--porcelain=v1"])
            .trim()
            .is_empty()
    );
    drop(plan);

    // 2) Real OsCowCloner via full create_worktree (either succeeds on APFS/Btrfs/XFS or
    //    transparently falls back on ext4/tmpfs — both must yield a clean, complete worktree).
    let wt_real = tmp.path().join("wt-real");
    let created = create_worktree(
        &git,
        &CreateWorktreeInput {
            cwd: repo.clone(),
            ref_name: "HEAD".into(),
            new_branch: Some("feat-real".into()),
            base_ref_name: None,
            path: Some(wt_real.clone()),
            worktrees_directory: String::new(),
            default_dir: tmp.path().join("default-wts"),
            home: None,
            submodules: None,
            skip_setup_hook: true,
            gate_post_checkout_hook: false,
            reuse_existing_branch: false,
            adopt_existing_checkout: false,
            link_project_directories: true,
            carry_snapshot: None,
            carry_snapshot_oid: None,
        },
        &|_| {},
    )
    .await
    .expect("create_worktree with OsCowCloner must succeed via CoW or fallback");
    assert_eq!(
        fs::read_to_string(created.path.join("README.md")).unwrap(),
        "hello world\n"
    );
    assert!(
        git_sync(&created.path, &["status", "--porcelain=v1"])
            .trim()
            .is_empty()
    );
    // Also exercise OsCowCloner directly so both CoW and fallback paths are verified explicitly.
    let plan_os = plan_cow_seed(&git, &repo, "HEAD", false, false)
        .await
        .unwrap();
    let wt_os = tmp.path().join("wt-os");
    git_sync(
        &repo,
        &[
            "worktree",
            "add",
            "--no-checkout",
            "-b",
            "feat-os",
            "--",
            wt_os.to_str().unwrap(),
            "HEAD",
        ],
    );
    let os_outcome = execute_cow_seed_or_fallback(
        &git,
        &plan_os,
        &wt_os,
        Arc::new(OsCowCloner),
        CowFallbackCheckoutConfig::default(),
    )
    .await
    .unwrap();
    assert!(matches!(
        os_outcome,
        CowSeedOutcome::Seeded { .. }
            | CowSeedOutcome::Fallback(CowFallbackReason::UnsupportedFilesystem)
    ));
    assert!(
        git_sync(&wt_os, &["status", "--porcelain=v1"])
            .trim()
            .is_empty()
    );
    drop(plan_os);

    // 3) Mid-seed TOCTOU race: template gets an untracked file during cloning -> rollback purges
    //    all non-.git entries and checks out HEAD cleanly with zero leaked files.
    let plan_race = plan_cow_seed(&git, &repo, "HEAD", false, false)
        .await
        .unwrap();
    let wt_race = tmp.path().join("wt-race");
    git_sync(
        &repo,
        &[
            "worktree",
            "add",
            "--no-checkout",
            "-b",
            "feat-race",
            "--",
            wt_race.to_str().unwrap(),
            "HEAD",
        ],
    );
    // Pre-plant a stray extra file in wt_race to prove rollback purges non-.git entries completely.
    fs::write(wt_race.join("stray-leaked.txt"), "leaked").unwrap();
    let race_cloner = Arc::new(SimulatedCowCloner::succeeding());
    *race_cloner.mutate_template_on_clone.lock().unwrap() = Some(repo.join("race-dirty.txt"));
    let race_outcome = execute_cow_seed_or_fallback(
        &git,
        &plan_race,
        &wt_race,
        race_cloner.clone(),
        CowFallbackCheckoutConfig::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        race_outcome,
        CowSeedOutcome::Fallback(CowFallbackReason::ToctouTemplateChanged)
    );
    assert!(
        !wt_race.join("stray-leaked.txt").exists(),
        "TOCTOU rollback must purge all non-.git entries before checkout --force HEAD"
    );
    assert!(
        git_sync(&wt_race, &["status", "--porcelain=v1"])
            .trim()
            .is_empty()
    );
}

#[tokio::test]
async fn cow_seed_bypasses_dirty_sparse_locked_commit_mismatch_and_hooks() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    make_repo(&repo);
    let git = Git::default();

    // 1) Exclusive template lock contention -> TemplateLocked bypass.
    let common_dir = repo.join(".git");
    let excl = try_acquire_exclusive_template_lock(&common_dir).expect("acquire exclusive lock");
    assert_eq!(
        plan_cow_seed(&git, &repo, "HEAD", false, false)
            .await
            .unwrap_err(),
        CowFallbackReason::TemplateLocked
    );
    drop(excl);

    // 2) Dirty tracked file -> DirtyTemplate bypass.
    fs::write(repo.join("README.md"), "modified\n").unwrap();
    assert_eq!(
        plan_cow_seed(&git, &repo, "HEAD", false, false)
            .await
            .unwrap_err(),
        CowFallbackReason::DirtyTemplate
    );
    git_sync(&repo, &["checkout", "--", "README.md"]);

    // 3) Untracked file -> DirtyTemplate bypass.
    fs::write(repo.join("untracked.txt"), "hi").unwrap();
    assert_eq!(
        plan_cow_seed(&git, &repo, "HEAD", false, false)
            .await
            .unwrap_err(),
        CowFallbackReason::DirtyTemplate
    );
    fs::remove_file(repo.join("untracked.txt")).unwrap();

    // 4) Commit mismatch -> CommitMismatch bypass.
    git_sync(&repo, &["checkout", "-b", "other"]);
    fs::write(repo.join("other.txt"), "branch commit\n").unwrap();
    git_sync(&repo, &["add", "other.txt"]);
    git_sync(&repo, &["commit", "-m", "other commit"]);
    assert_eq!(
        plan_cow_seed(&git, &repo, "main", false, false)
            .await
            .unwrap_err(),
        CowFallbackReason::CommitMismatch
    );
    git_sync(&repo, &["checkout", "main"]);

    // 5) Custom post-checkout hook -> PostCheckoutHook bypass.
    let hook = repo.join(".git/hooks/post-checkout");
    fs::write(&hook, "#!/bin/sh\nexit 0\n").unwrap();
    assert_eq!(
        plan_cow_seed(&git, &repo, "HEAD", false, false)
            .await
            .unwrap_err(),
        CowFallbackReason::PostCheckoutHook
    );
    fs::remove_file(&hook).unwrap();

    // 6) Sparse checkout -> SparseCheckout bypass.
    git_sync(&repo, &["sparse-checkout", "init", "--cone"]);
    assert_eq!(
        plan_cow_seed(&git, &repo, "HEAD", false, false)
            .await
            .unwrap_err(),
        CowFallbackReason::SparseCheckout
    );

    // Ensure `git` options still compile and run cleanly after sparse disable.
    let _ = git
        .run(
            "test",
            &repo,
            &["sparse-checkout", "disable"],
            GitOptions::default(),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn cow_seed_resolves_toplevel_from_subdir_and_handles_readonly_dirs() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    make_repo(&repo);
    let git = Git::default();

    // 1) Read-only (0o555) directory succeeds in clone_dir_walk AND purges cleanly on rollback.
    let ro_dir = repo.join("readonly_dir");
    fs::create_dir_all(&ro_dir).unwrap();
    fs::write(ro_dir.join("locked.txt"), "immutable\n").unwrap();
    git_sync(&repo, &["add", "readonly_dir/locked.txt"]);
    git_sync(&repo, &["commit", "-m", "add readonly dir"]);
    fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o555)).unwrap();

    // 2) Planning from a nested subdirectory resolves `template_root` to repo toplevel!
    let subdir = repo.join("src/nested");
    let plan = plan_cow_seed(&git, &subdir, "HEAD", false, false)
        .await
        .expect("subdir cwd must resolve toplevel");
    assert_eq!(
        fs::canonicalize(&plan.template_root).unwrap(),
        fs::canonicalize(&repo).unwrap()
    );

    let wt = tmp.path().join("wt-ro");
    git_sync(
        &repo,
        &[
            "worktree",
            "add",
            "--no-checkout",
            "-b",
            "feat-ro",
            "--",
            wt.to_str().unwrap(),
            "HEAD",
        ],
    );
    let outcome = execute_cow_seed_or_fallback(
        &git,
        &plan,
        &wt,
        Arc::new(SimulatedCowCloner::succeeding()),
        CowFallbackCheckoutConfig::default(),
    )
    .await
    .expect("read-only dir must seed cleanly");
    assert!(matches!(outcome, CowSeedOutcome::Seeded { .. }));
    assert_eq!(
        fs::read_to_string(wt.join("readonly_dir/locked.txt")).unwrap(),
        "immutable\n"
    );
    assert_eq!(
        fs::symlink_metadata(wt.join("readonly_dir"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o555
    );
    // Purging a worktree containing a 0o555 read-only directory must succeed without EACCES.
    purge_worktree_except_git(&wt).expect("purge must handle 0o555 directories");
    assert!(!wt.join("readonly_dir").exists());
    assert!(wt.join(".git").exists());
    drop(plan);

    // Restore write bit on repo/readonly_dir so tempdir cleanup succeeds cleanly.
    fs::set_permissions(&ro_dir, fs::Permissions::from_mode(0o755)).unwrap();

    // 3) Relative `core.hooksPath` post-checkout hook at repo root is detected even from subdir!
    let hooks_dir = repo.join(".githooks");
    fs::create_dir_all(&hooks_dir).unwrap();
    fs::write(hooks_dir.join("post-checkout"), "#!/bin/sh\nexit 0\n").unwrap();
    git_sync(&repo, &["config", "core.hooksPath", ".githooks"]);
    assert_eq!(
        plan_cow_seed(&git, &subdir, "HEAD", false, false)
            .await
            .unwrap_err(),
        CowFallbackReason::PostCheckoutHook
    );
    git_sync(&repo, &["config", "--unset", "core.hooksPath"]);
    fs::remove_dir_all(&hooks_dir).unwrap();

    // 4) Root `.gitmodules` is detected even when planning from a nested subdirectory!
    fs::write(repo.join(".gitmodules"), "[submodule \"x\"]\n").unwrap();
    assert_eq!(
        plan_cow_seed(&git, &subdir, "HEAD", false, false)
            .await
            .unwrap_err(),
        CowFallbackReason::HasSubmodules
    );
    fs::remove_file(repo.join(".gitmodules")).unwrap();
}
