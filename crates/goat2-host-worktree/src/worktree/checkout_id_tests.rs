//! Focused permanent regression tests for TOCTOU-safe `checkout_id` deletion identity,
//! per-root serialized bounded probes, and atomic multi-repo nested-worktree preflight.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

use super::checkout_id::{
    CATALOG_PROBE_DEADLINE, CheckedDeleteRequest, CheckoutId, CheckoutIdProbeError,
    CheckoutIdProbeKind, VerificationPhase, WORKTREE_CHANGED_CODE, WorktreeDeleteRefusal,
    derive_checkout_id_sync, probe_checkout_id, probe_checkout_id_with_deadline, remove_checked,
    test_hooks,
};
use super::git::Git;
use super::handles::OpenHandles;
use super::inventory_core::{InventoryContext, scan_repository};
use super::multi_repo_preflight::{
    ExternalVolumeStatus, MultiRepoDeleteRefusal, PathSafetyOracle, WslDistroStatus,
    preflight_multi_repo_deletion_async, preflight_multi_repo_deletion_with_oracle,
};
use super::removal::{RemovalInput, RemovalOutcome};
use super::snapshot::SnapshotStore;

fn run_git(cwd: &Path, args: &[&str]) {
    let out = goat2_host_testkit::git()
        .current_dir(cwd)
        .args(args)
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn init_repo_with_commit(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    run_git(dir, &["init", "-q"]);
    run_git(dir, &["config", "user.email", "test@example.com"]);
    run_git(dir, &["config", "user.name", "Test"]);
    std::fs::write(dir.join("README.md"), "hello\n").unwrap();
    run_git(dir, &["add", "README.md"]);
    run_git(dir, &["commit", "-q", "-m", "initial"]);
}

/// Set a linked worktree's admin `commondir` mtime 10s earlier so recreation produces a strictly
/// distinct timestamp without sleeping.
fn backdate_commondir(wt: &Path) {
    let gitfile = std::fs::read_to_string(wt.join(".git")).unwrap();
    let gitdir = gitfile.trim().strip_prefix("gitdir:").unwrap().trim();
    let commondir = wt.join(gitdir).join("commondir");
    let earlier = SystemTime::now() - Duration::from_secs(10);
    std::fs::File::options()
        .write(true)
        .open(commondir)
        .unwrap()
        .set_modified(earlier)
        .unwrap();
}

#[test]
fn checkout_id_survives_move_repair_and_gitfile_rewrite_but_changes_on_recreate() {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let repo = root.join("repo");
    init_repo_with_commit(&repo);

    // Main checkout is not a linked worktree.
    assert_eq!(
        derive_checkout_id_sync(&repo),
        Err(CheckoutIdProbeError::NotLinkedWorktree)
    );

    let wt_a = root.join("wt-a");
    run_git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat-a",
            wt_a.to_str().unwrap(),
        ],
    );
    backdate_commondir(&wt_a);
    let id_initial = derive_checkout_id_sync(&wt_a).expect("linked worktree id");
    assert!(id_initial.as_str().starts_with("v1:"));

    // Rewriting `.git` link file (e.g. relative gitdir path rewrite) keeps the same ID.
    let relative_gitdir = format!(
        "gitdir: ../repo/.git/worktrees/{}\n",
        wt_a.file_name().unwrap().to_str().unwrap()
    );
    std::fs::write(wt_a.join(".git"), &relative_gitdir).unwrap();
    assert_eq!(
        derive_checkout_id_sync(&wt_a).unwrap(),
        id_initial,
        "checkout_id must stay stable across .git file rewrites"
    );

    // `git worktree move` preserves commondir mtime & inode -> identical checkout_id.
    let wt_moved = root.join("wt-moved");
    run_git(
        &repo,
        &[
            "worktree",
            "move",
            wt_a.to_str().unwrap(),
            wt_moved.to_str().unwrap(),
        ],
    );
    assert_eq!(
        derive_checkout_id_sync(&wt_moved).unwrap(),
        id_initial,
        "checkout_id must stay stable across git worktree move"
    );

    // `git worktree repair` preserves commondir -> identical checkout_id.
    run_git(&repo, &["worktree", "repair", wt_moved.to_str().unwrap()]);
    assert_eq!(
        derive_checkout_id_sync(&wt_moved).unwrap(),
        id_initial,
        "checkout_id must stay stable across git worktree repair"
    );

    // Deleting and recreating a worktree at the same path produces a distinct checkout_id.
    run_git(
        &repo,
        &["worktree", "remove", "--force", wt_moved.to_str().unwrap()],
    );
    run_git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat-b",
            wt_moved.to_str().unwrap(),
        ],
    );
    let id_recreated = derive_checkout_id_sync(&wt_moved).expect("recreated id");
    assert_ne!(
        id_recreated, id_initial,
        "recreating a worktree at the same path must produce a new checkout_id"
    );

    // Symlinked worktree paths are refused.
    let symlink_wt = root.join("wt-link");
    std::os::unix::fs::symlink(&wt_moved, &symlink_wt).unwrap();
    assert_eq!(
        derive_checkout_id_sync(&symlink_wt),
        Err(CheckoutIdProbeError::NotLinkedWorktree)
    );
}

#[tokio::test]
async fn per_root_serialized_probes_respect_deadlines_and_isolate_hung_mounts() {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let repo = root.join("repo");
    init_repo_with_commit(&repo);

    let wt_hung = root.join("wt-hung");
    let wt_healthy = root.join("wt-healthy");
    run_git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "hung",
            wt_hung.to_str().unwrap(),
        ],
    );
    run_git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "healthy",
            wt_healthy.to_str().unwrap(),
        ],
    );

    let hang = Arc::new(test_hooks::hang(&wt_hung));

    // Start two concurrent probes against the same hung root + one against a healthy root.
    let started = Instant::now();
    let p1 = tokio::spawn({
        let path = wt_hung.clone();
        async move { probe_checkout_id(&path, CheckoutIdProbeKind::Catalog).await }
    });
    let entered = tokio::task::spawn_blocking({
        let hang = Arc::clone(&hang);
        move || hang.wait_entered(1, Duration::from_secs(2))
    })
    .await
    .unwrap();
    assert!(entered, "first probe should enter hung mount");

    let p2 = tokio::spawn({
        let path = wt_hung.clone();
        async move { probe_checkout_id_with_deadline(&path, Duration::from_millis(120)).await }
    });

    // Healthy root must complete immediately while the other root is hung.
    let healthy_start = Instant::now();
    let healthy_id = probe_checkout_id(&wt_healthy, CheckoutIdProbeKind::Catalog)
        .await
        .expect("healthy root must not be blocked by hung root");
    assert!(healthy_id.as_str().starts_with("v1:"));
    assert!(
        healthy_start.elapsed() < CATALOG_PROBE_DEADLINE,
        "healthy root probe should finish well before catalog deadline"
    );

    let r2 = p2.await.unwrap();
    assert_eq!(r2, Err(CheckoutIdProbeError::TimedOut { deadline_ms: 120 }));
    // Per-root serialization prevented the second probe from entering the hung filesystem.
    assert_eq!(
        hang.entered_count(),
        1,
        "per-root serializer must not spawn concurrent probes onto a hung root"
    );

    let r1 = p1.await.unwrap();
    assert_eq!(r1, Err(CheckoutIdProbeError::TimedOut { deadline_ms: 500 }));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "catalog probe timed out within strict deadline"
    );

    // Release the hung mount before dropping tempdir.
    hang.release();

    // Inventory scan populates `checkout_id` for linked worktrees and omits it for main checkout.
    let ctx = InventoryContext {
        project_roots: vec![repo.clone()],
        ..Default::default()
    };
    let facts = scan_repository(&Git::default(), &repo, &ctx)
        .await
        .expect("scan repository");
    let main_entry = facts.iter().find(|f| f.entry.main).unwrap();
    assert_eq!(main_entry.entry.checkout_id, None);
    let healthy_entry = facts
        .iter()
        .find(|f| f.entry.path.ends_with("wt-healthy"))
        .unwrap();
    assert_eq!(
        healthy_entry.entry.checkout_id.as_deref(),
        Some(healthy_id.as_str())
    );
}

#[tokio::test]
async fn remove_checked_verifies_checkout_id_before_and_after_hooks_with_typed_refusal() {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let repo = root.join("repo");
    init_repo_with_commit(&repo);

    let wt = root.join("wt-target");
    run_git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "target",
            wt.to_str().unwrap(),
        ],
    );
    backdate_commondir(&wt);
    let initial_id = derive_checkout_id_sync(&wt).unwrap();

    let git = Git::default();
    let store = SnapshotStore::new(&root);
    let empty_handles = OpenHandles {
        complete: true,
        holders: Vec::new(),
    };
    let make_input = |wt_path: &Path| RemovalInput {
        thread_id: "thr_test".into(),
        project_id: None,
        worktree_path: wt_path.to_path_buf(),
        branch: Some("target".into()),
        base_ref: None,
        reason: "test".into(),
        trash_root: root.join("trash/worktrees"),
        moved_check: None,
    };

    // 1. Mismatch BEFORE hooks -> typed `worktree_changed`, hooks never run, worktree preserved.
    let hook_ran = Arc::new(AtomicBool::new(false));
    let req_wrong = CheckedDeleteRequest::new(make_input(&wt), Some(CheckoutId::new("v1:0:0:0")));
    let err = remove_checked(
        &git,
        &store,
        &req_wrong,
        Some(&empty_handles),
        {
            let hook_ran = Arc::clone(&hook_ran);
            move || async move {
                hook_ran.store(true, Ordering::SeqCst);
                Ok(())
            }
        },
        || async { None },
    )
    .await
    .expect_err("must refuse mismatched checkout_id before hooks");
    assert_eq!(err.code(), WORKTREE_CHANGED_CODE);
    assert!(matches!(
        err,
        WorktreeDeleteRefusal::WorktreeChanged {
            phase: VerificationPhase::BeforeHooks,
            ..
        }
    ));
    assert!(!hook_ran.load(Ordering::SeqCst));
    assert!(wt.exists(), "worktree must remain intact after refusal");

    // 2. Worktree swapped/recreated DURING pre-delete archive/cleanup hooks -> typed
    //    `worktree_changed` at AfterHooks, replacement worktree preserved untouched.
    let req_toctou = CheckedDeleteRequest::new(make_input(&wt), Some(initial_id.clone()));
    let repo_for_hook = repo.clone();
    let wt_for_hook = wt.clone();
    let err = remove_checked(
        &git,
        &store,
        &req_toctou,
        Some(&empty_handles),
        move || async move {
            run_git(
                &repo_for_hook,
                &[
                    "worktree",
                    "remove",
                    "--force",
                    wt_for_hook.to_str().unwrap(),
                ],
            );
            run_git(
                &repo_for_hook,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    "replacement",
                    wt_for_hook.to_str().unwrap(),
                ],
            );
            std::fs::write(wt_for_hook.join("precious.txt"), "do not delete").unwrap();
            Ok(())
        },
        || async { None },
    )
    .await
    .expect_err("must refuse swapped worktree after hooks");
    assert_eq!(err.code(), WORKTREE_CHANGED_CODE);
    assert!(matches!(
        err,
        WorktreeDeleteRefusal::WorktreeChanged {
            phase: VerificationPhase::AfterHooks,
            ..
        }
    ));
    assert!(
        wt.join("precious.txt").exists(),
        "replacement worktree created during hooks must not be deleted"
    );

    // 3. Matching live checkout_id before and after hooks -> succeeds cleanly.
    let replacement_id = derive_checkout_id_sync(&wt).unwrap();
    assert_ne!(replacement_id, initial_id);
    let req_valid = CheckedDeleteRequest::new(make_input(&wt), Some(replacement_id));
    let outcome = remove_checked(
        &git,
        &store,
        &req_valid,
        Some(&empty_handles),
        || async { Ok(()) },
        || async { None },
    )
    .await
    .expect("matching checkout_id should allow removal");
    assert!(
        matches!(outcome, RemovalOutcome::Removed { .. }),
        "{outcome:?}"
    );
    assert!(!wt.exists());
}

struct MockSafetyOracle {
    unmounted_prefixes: Vec<PathBuf>,
    stopped_wsl_distros: Vec<String>,
    oracle_queries: AtomicUsize,
}

impl PathSafetyOracle for MockSafetyOracle {
    fn external_volume_status(&self, path: &Path) -> ExternalVolumeStatus {
        self.oracle_queries.fetch_add(1, Ordering::SeqCst);
        if self
            .unmounted_prefixes
            .iter()
            .any(|prefix| path.starts_with(prefix))
        {
            ExternalVolumeStatus::UnmountedOrBlockedExternal
        } else {
            ExternalVolumeStatus::Local
        }
    }

    fn wsl_distro_status(&self, distro: &str) -> WslDistroStatus {
        self.oracle_queries.fetch_add(1, Ordering::SeqCst);
        if self
            .stopped_wsl_distros
            .iter()
            .any(|d| d.eq_ignore_ascii_case(distro))
        {
            WslDistroStatus::StoppedOrUnknown
        } else {
            WslDistroStatus::Running
        }
    }
}

#[tokio::test]
async fn multi_repo_preflight_refuses_atomically_via_realpath_without_waking_external_or_wsl() {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();

    // Real directories + symlink alias pointing into companion repo B.
    let repo_a = root.join("repo-a");
    let repo_b = root.join("repo-b");
    let nested_wt = repo_b.join("worktrees/active-wt");
    let sibling_lookalike = root.join("repo-b-sibling");
    std::fs::create_dir_all(&repo_a).unwrap();
    std::fs::create_dir_all(&nested_wt).unwrap();
    std::fs::create_dir_all(&sibling_lookalike).unwrap();

    let symlink_alias = root.join("alias-to-active-wt");
    std::os::unix::fs::symlink(&nested_wt, &symlink_alias).unwrap();

    let oracle = MockSafetyOracle {
        unmounted_prefixes: vec![PathBuf::from("/Volumes/ColdSSD")],
        stopped_wsl_distros: vec!["Ubuntu".into()],
        oracle_queries: AtomicUsize::new(0),
    };

    // Companion repo A is clean, companion repo B hosts a nested active worktree reached via
    // symlink alias -> ENTIRE multi-repo preflight refuses atomically.
    let refusal = preflight_multi_repo_deletion_with_oracle(
        &[repo_a.clone(), repo_b.clone()],
        std::slice::from_ref(&symlink_alias),
        &oracle,
    )
    .expect_err("must refuse entire multi-repo removal atomically");
    assert_eq!(refusal.code(), "nested_active_worktree");

    // Local symlink pointing into an unmounted external volume stops before following into the
    // volume, preventing any automount wake while still catching nested worktrees lexically.
    let symlink_to_unmounted = root.join("link-to-cold-ssd");
    std::os::unix::fs::symlink(
        "/Volumes/ColdSSD/ws/repo-2/wt-via-link",
        &symlink_to_unmounted,
    )
    .unwrap();
    let link_vol_err = preflight_multi_repo_deletion_with_oracle(
        &[PathBuf::from("/Volumes/ColdSSD/ws/repo-2")],
        std::slice::from_ref(&symlink_to_unmounted),
        &oracle,
    )
    .expect_err("symlink into unmounted external volume must catch nested worktree passively");
    assert_eq!(link_vol_err.code(), "nested_active_worktree");

    // Async preflight runs off the Tokio worker thread with a bounded timeout.
    let async_err = preflight_multi_repo_deletion_async(
        vec![repo_a.clone(), repo_b.clone()],
        vec![symlink_alias.clone()],
    )
    .await
    .expect_err("async multi-repo preflight must catch nested active worktree");
    assert_eq!(async_err.code(), "nested_active_worktree");

    // Sibling prefix lookalike (`repo-b-sibling`) does NOT falsely block `repo-b`.
    preflight_multi_repo_deletion_with_oracle(
        &[repo_a.clone(), repo_b.clone()],
        &[sibling_lookalike],
        &oracle,
    )
    .expect("sibling prefix lookalike must not block removal");

    // Stopped WSL distribution: mixed `\\wsl$\Ubuntu\...` vs `\\?\UNC\wsl.localhost\ubuntu\...`
    // is caught passively without waking WSL or touching disk.
    let wsl_err = preflight_multi_repo_deletion_with_oracle(
        &[
            PathBuf::from(r"\\wsl$\Ubuntu\home\dev\repo-clean"),
            PathBuf::from(r"\\wsl$\Ubuntu\home\dev\repo-nested"),
        ],
        &[PathBuf::from(
            r"\\?\UNC\wsl.localhost\ubuntu\home\dev\repo-nested\wt-1",
        )],
        &oracle,
    )
    .expect_err("stopped WSL nested worktree must refuse atomically");
    assert!(matches!(
        wsl_err,
        MultiRepoDeleteRefusal::NestedActiveWorktree { ref blockers, .. }
            if blockers.len() == 1
                && blockers[0].companion_repo == Path::new(r"\\wsl$\Ubuntu\home\dev\repo-nested")
    ));

    // Unmounted external volume: lexical containment catches nested active worktree without
    // waking or canonicalizing `/Volumes/ColdSSD`.
    let vol_err = preflight_multi_repo_deletion_with_oracle(
        &[
            PathBuf::from("/Volumes/ColdSSD/ws/repo-1"),
            PathBuf::from("/Volumes/ColdSSD/ws/repo-2"),
        ],
        &[PathBuf::from("/Volumes/ColdSSD/ws/repo-2/wt-active")],
        &oracle,
    )
    .expect_err("unmounted external volume nested worktree must refuse atomically");
    assert_eq!(vol_err.code(), "nested_active_worktree");

    // Disjoint unmounted external volume + stopped WSL roots pass cleanly.
    preflight_multi_repo_deletion_with_oracle(
        &[
            PathBuf::from("/Volumes/ColdSSD/ws/repo-1"),
            PathBuf::from(r"\\wsl.localhost\Ubuntu\home\dev\repo-other"),
        ],
        &[
            PathBuf::from("/Volumes/ColdSSD/ws/repo-unrelated"),
            PathBuf::from(r"\\wsl$\Ubuntu\home\dev\repo-other-2"),
        ],
        &oracle,
    )
    .expect("disjoint unmounted external and stopped WSL paths should pass");
}
