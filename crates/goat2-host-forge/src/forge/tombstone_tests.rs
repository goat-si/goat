use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use goat2_contracts::{
    GitStackedAction, PullRequestRef, PullRequestState, PullRequestSummary, ThreadId,
};
use tokio::sync::Notify;

use super::git_actions::{CreatePrInput, ForgePrDriver, GitActionError, StackedActionInput};
use super::host::{ForgeHost, ForgeHostConfig, is_historical_pr_for_thread};
use super::{ForgeBackend, ForgeBackendError, ForgeService, PullRequestRef as ForgePrRef};

fn make_summary(
    number: u32,
    head_branch: &str,
    state: PullRequestState,
    title: &str,
) -> PullRequestSummary {
    PullRequestSummary {
        host: "github.com".into(),
        repository: "owner/repo".into(),
        number: NonZeroU32::new(number).unwrap(),
        url: format!("https://github.com/owner/repo/pull/{number}"),
        state,
        title: title.into(),
        head_branch: head_branch.into(),
        base_branch: "main".into(),
        is_draft: false,
        updated_at: Some("2026-12-04T09:00:00Z".into()),
        synced_at: "2026-12-04T09:00:00Z".into(),
        author: None,
        additions: None,
        deletions: None,
        changed_files: None,
        review_decision: None,
        checks_state: None,
        mergeability: None,
        rebase_required: None,
        labels: None,
        viewer_review_requested: None,
        merged_at: None,
        closed_at: None,
        watching: None,
    }
}

struct StubPrDriver {
    prs: Mutex<Vec<PullRequestSummary>>,
}

#[async_trait]
impl ForgePrDriver for StubPrDriver {
    async fn check_ready(&self, _cwd: &Path) -> Result<(), GitActionError> {
        Ok(())
    }

    async fn find_open_pr(
        &self,
        _cwd: &Path,
        head_branch: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError> {
        Ok(self
            .prs
            .lock()
            .unwrap()
            .iter()
            .find(|p| p.head_branch == head_branch)
            .cloned())
    }

    async fn find_open_prs(
        &self,
        _cwd: &Path,
        head_branch: &str,
    ) -> Result<Vec<PullRequestSummary>, GitActionError> {
        Ok(self
            .prs
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.head_branch == head_branch)
            .cloned()
            .collect())
    }

    async fn create_pr(
        &self,
        _cwd: &Path,
        _input: CreatePrInput,
    ) -> Result<PullRequestSummary, GitActionError> {
        Err(GitActionError::Unavailable("stub".into()))
    }
}

fn run_git(cwd: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn init_tracked_branch_repo(branch: &str) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let bare = dir.path().join("origin.git");
    let work = dir.path().join("work");
    std::fs::create_dir_all(&bare).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    run_git(&bare, &["init", "--bare", "-b", "main"]);
    run_git(&work, &["init", "-b", "main"]);
    run_git(&work, &["config", "user.name", "Test"]);
    run_git(&work, &["config", "user.email", "test@example.com"]);
    run_git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
    std::fs::write(work.join("README.md"), "hello\n").unwrap();
    run_git(&work, &["add", "README.md"]);
    run_git(&work, &["commit", "-m", "init"]);
    run_git(&work, &["push", "-u", "origin", "main"]);
    run_git(&work, &["checkout", "-b", branch]);
    std::fs::write(work.join("work.txt"), "branch\n").unwrap();
    run_git(&work, &["add", "work.txt"]);
    run_git(&work, &["commit", "-m", "branch work"]);
    run_git(&work, &["push", "-u", "origin", branch]);
    (dir, work)
}

#[tokio::test]
async fn unlink_tombstone_persists_blocks_discovery_and_clears_on_explicit_relink() {
    let data = tempfile::tempdir().unwrap();
    let (_repo_dir, work) = init_tracked_branch_repo("feat/tombstone");
    let pr10 = make_summary(10, "feat/tombstone", PullRequestState::Open, "PR #10");
    let pr11 = make_summary(11, "feat/tombstone", PullRequestState::Open, "PR #11");
    let driver = Arc::new(StubPrDriver {
        prs: Mutex::new(vec![pr10.clone()]),
    });
    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig {
            pr_driver: Some(driver.clone()),
            ..Default::default()
        }),
        None,
    );
    assert!(forge.can_discover_prs());

    let tid = ThreadId::new("thr-tombstone");
    let pr10_ref = PullRequestRef {
        host: "github.com".into(),
        repository: "owner/repo".into(),
        number: NonZeroU32::new(10).unwrap(),
    };

    // 1. Headless discovery links PR #10 and stamps linked_at.
    assert!(
        forge
            .discover_branch_prs(&tid, &work, None, Some("2026-12-04T08:00:00Z"), true)
            .await
            .unwrap()
    );
    let linked = forge.linked_thread_prs(&tid);
    assert_eq!(linked.len(), 1);
    assert_eq!(linked[0].summary.number.get(), 10);
    assert!(linked[0].linked_at.is_some());
    assert_eq!(
        forge.pull_request_linked_threads(&pr10_ref),
        vec![tid.clone()]
    );

    // 2. Unlink records tombstone; visible accessors and reverse lookup hide it.
    let epoch_before = forge.pr_refresh_epoch();
    let mut refresh_rx = forge.subscribe_refreshes();
    assert!(forge.unlink_thread_pr(&tid, &pr10_ref).unwrap());
    assert!(forge.is_pr_dismissed(
        &tid,
        "github.com",
        "owner/repo",
        NonZeroU32::new(10).unwrap()
    ));
    assert!(forge.linked_thread_prs(&tid).is_empty());
    assert!(forge.linked_thread_pr(&tid).is_none());
    assert!(forge.pull_request_linked_threads(&pr10_ref).is_empty());
    assert!(forge.pr_refresh_epoch() > epoch_before);
    assert_eq!(*refresh_rx.borrow_and_update(), forge.pr_refresh_epoch());

    // Second unlink is a no-op returning false.
    assert!(!forge.unlink_thread_pr(&tid, &pr10_ref).unwrap());

    // 3. update_linked_pr_summary never revives a tombstoned PR.
    let mut pr10_updated = pr10.clone();
    pr10_updated.title = "Updated while dismissed".into();
    assert!(!forge.update_linked_pr_summary(&tid, work.clone(), pr10_updated));
    assert!(forge.linked_thread_prs(&tid).is_empty());

    // 4. Reload from disk preserves the tombstone; discovery/git_status/thread_pull_request skip PR #10
    //    while still discovering sibling PR #11 on the same branch.
    let driver2 = Arc::new(StubPrDriver {
        prs: Mutex::new(vec![pr10.clone(), pr11.clone()]),
    });
    let reloaded = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig {
            pr_driver: Some(driver2),
            ..Default::default()
        }),
        None,
    );
    assert!(reloaded.is_pr_dismissed(
        &tid,
        "github.com",
        "owner/repo",
        NonZeroU32::new(10).unwrap()
    ));
    assert!(reloaded.linked_thread_prs(&tid).is_empty());

    // git_status(include_pr: true) skips dismissed #10 and discovers #11.
    let gs = reloaded.git_status(&work, Some(&tid), true).await.unwrap();
    assert_eq!(gs.pr.as_ref().map(|p| p.number.get()), Some(11));

    // thread_pull_request(refresh: true) still skips dismissed #10.
    let tpr = reloaded
        .thread_pull_request(&tid, Some(work.clone()), true)
        .await
        .unwrap();
    let nums: Vec<u32> = tpr
        .pull_requests
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.number.get())
        .collect();
    assert_eq!(nums, vec![11]);

    // discover_branch_prs skips dismissed #10 too.
    assert!(
        !reloaded
            .discover_branch_prs(&tid, &work, None, Some("2026-12-04T08:00:00Z"), true)
            .await
            .unwrap()
    );
    assert_eq!(
        reloaded
            .linked_thread_prs(&tid)
            .into_iter()
            .map(|l| l.summary.number.get())
            .collect::<Vec<_>>(),
        vec![11]
    );

    // 5. Explicit link_thread_pr clears the tombstone and restores PR #10.
    reloaded.link_thread_pr(tid.clone(), work.clone(), pr10.clone());
    assert!(!reloaded.is_pr_dismissed(
        &tid,
        "github.com",
        "owner/repo",
        NonZeroU32::new(10).unwrap()
    ));
    let after_relink: Vec<u32> = reloaded
        .linked_thread_prs(&tid)
        .into_iter()
        .map(|l| l.summary.number.get())
        .collect();
    // The re-link is the newest link, so it moves to the end of the link-order list.
    assert_eq!(after_relink, vec![11, 10]);

    // 6. forget_thread_prs removes both links and tombstones.
    assert!(reloaded.unlink_thread_pr(&tid, &pr10_ref).unwrap());
    reloaded.forget_thread_prs(&tid);
    assert!(!reloaded.is_pr_dismissed(
        &tid,
        "github.com",
        "owner/repo",
        NonZeroU32::new(10).unwrap()
    ));
    assert!(reloaded.linked_thread_prs(&tid).is_empty());
}

#[tokio::test]
async fn historical_closed_or_merged_prs_predating_thread_creation_are_skipped_in_discovery() {
    let data = tempfile::tempdir().unwrap();
    let (_repo_dir, work) = init_tracked_branch_repo("feat/reused");
    let mut old_merged = make_summary(1, "feat/reused", PullRequestState::Merged, "Old merged");
    old_merged.merged_at = Some("2026-12-01T00:00:00Z".into());
    old_merged.updated_at = Some("2026-12-01T00:00:00Z".into());

    let mut recent_closed = make_summary(2, "feat/reused", PullRequestState::Closed, "New closed");
    recent_closed.closed_at = Some("2026-12-04T10:00:00Z".into());

    let open_pr = make_summary(3, "feat/reused", PullRequestState::Open, "Open now");

    assert!(is_historical_pr_for_thread(
        Some("2026-12-04T08:00:00Z"),
        &old_merged
    ));
    assert!(!is_historical_pr_for_thread(
        Some("2026-12-04T08:00:00Z"),
        &recent_closed
    ));
    assert!(!is_historical_pr_for_thread(
        Some("2026-12-04T08:00:00Z"),
        &open_pr
    ));

    let driver = Arc::new(StubPrDriver {
        prs: Mutex::new(vec![old_merged, recent_closed, open_pr]),
    });
    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig {
            pr_driver: Some(driver),
            ..Default::default()
        }),
        None,
    );
    let tid = ThreadId::new("thr-historical");
    assert!(
        forge
            .discover_branch_prs(&tid, &work, None, Some("2026-12-04T08:00:00Z"), true)
            .await
            .unwrap()
    );
    let nums: Vec<u32> = forge
        .linked_thread_prs(&tid)
        .into_iter()
        .map(|l| l.summary.number.get())
        .collect();
    assert_eq!(nums, vec![2, 3]);
}

#[test]
fn can_discover_prs_is_false_on_default_isolated_config() {
    let data = tempfile::tempdir().unwrap();
    let default_host = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig::default()),
        None,
    );
    assert!(!default_host.can_discover_prs());
}

struct GatedPrDriver {
    prs: Mutex<Vec<PullRequestSummary>>,
    entered: Arc<Notify>,
    release: Arc<Notify>,
}

#[async_trait]
impl ForgePrDriver for GatedPrDriver {
    async fn check_ready(&self, _cwd: &Path) -> Result<(), GitActionError> {
        Ok(())
    }

    async fn find_open_pr(
        &self,
        _cwd: &Path,
        head_branch: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError> {
        self.entered.notify_one();
        self.release.notified().await;
        Ok(self
            .prs
            .lock()
            .unwrap()
            .iter()
            .find(|p| p.head_branch == head_branch)
            .cloned())
    }

    async fn find_open_prs(
        &self,
        _cwd: &Path,
        head_branch: &str,
    ) -> Result<Vec<PullRequestSummary>, GitActionError> {
        self.entered.notify_one();
        self.release.notified().await;
        Ok(self
            .prs
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.head_branch == head_branch)
            .cloned()
            .collect())
    }

    async fn create_pr(
        &self,
        _cwd: &Path,
        _input: CreatePrInput,
    ) -> Result<PullRequestSummary, GitActionError> {
        Err(GitActionError::Unavailable("stub".into()))
    }
}

#[tokio::test]
async fn git_run_action_opened_existing_and_inflight_unlink_do_not_clear_tombstone() {
    let data = tempfile::tempdir().unwrap();
    let (_repo_dir, work) = init_tracked_branch_repo("feat/action-tombstone");
    let pr10 = make_summary(
        10,
        "feat/action-tombstone",
        PullRequestState::Open,
        "PR #10",
    );
    let driver = Arc::new(StubPrDriver {
        prs: Mutex::new(vec![pr10.clone()]),
    });
    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig {
            pr_driver: Some(driver),
            ..Default::default()
        }),
        None,
    );
    let tid = ThreadId::new("thr-action");
    let pr10_ref = PullRequestRef {
        host: "github.com".into(),
        repository: "owner/repo".into(),
        number: NonZeroU32::new(10).unwrap(),
    };

    // Link then unlink PR #10 so a tombstone is recorded.
    forge.link_thread_pr(tid.clone(), work.clone(), pr10.clone());
    assert!(forge.unlink_thread_pr(&tid, &pr10_ref).unwrap());
    assert!(forge.is_pr_dismissed(
        &tid,
        "github.com",
        "owner/repo",
        NonZeroU32::new(10).unwrap()
    ));

    // Running git_run_action(CreatePr) finds existing PR #10 (OpenedExisting);
    // it must NOT clear the unlink tombstone.
    let res = forge
        .git_run_action(
            StackedActionInput {
                cwd: work.clone(),
                action: GitStackedAction::CreatePr,
                commit_message: None,
                feature_branch: false,
                branch_name: None,
                file_paths: None,
                pr_title: None,
                pr_body: None,
                pr_base_branch: None,
                pr_template_path: None,
                pr_target_parent: false,
                validated_fork_target: None,
                pr_draft: false,
            },
            Some(tid.clone()),
        )
        .await
        .unwrap();
    assert_eq!(res.pr.number, Some(NonZeroU32::new(10).unwrap()));
    assert!(
        forge.is_pr_dismissed(
            &tid,
            "github.com",
            "owner/repo",
            NonZeroU32::new(10).unwrap()
        ),
        "OpenedExisting must not clear unlink tombstone"
    );
    assert!(forge.linked_thread_prs(&tid).is_empty());

    // Concurrent race: unlink while git_run_action is awaiting find_open_pr.
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let gated = Arc::new(GatedPrDriver {
        prs: Mutex::new(vec![pr10.clone()]),
        entered: entered.clone(),
        release: release.clone(),
    });
    let forge2 = Arc::new(ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig {
            pr_driver: Some(gated),
            ..Default::default()
        }),
        None,
    ));
    forge2.link_thread_pr(tid.clone(), work.clone(), pr10.clone());
    let forge_bg = forge2.clone();
    let work_bg = work.clone();
    let tid_bg = tid.clone();
    let handle = tokio::spawn(async move {
        forge_bg
            .git_run_action(
                StackedActionInput {
                    cwd: work_bg,
                    action: GitStackedAction::CreatePr,
                    commit_message: None,
                    feature_branch: false,
                    branch_name: None,
                    file_paths: None,
                    pr_title: None,
                    pr_body: None,
                    pr_base_branch: None,
                    pr_template_path: None,
                    pr_target_parent: false,
                    validated_fork_target: None,
                    pr_draft: false,
                },
                Some(tid_bg),
            )
            .await
    });
    entered.notified().await;
    assert!(forge2.unlink_thread_pr(&tid, &pr10_ref).unwrap());
    release.notify_one();
    let _ = handle.await.unwrap().unwrap();
    assert!(
        forge2.is_pr_dismissed(
            &tid,
            "github.com",
            "owner/repo",
            NonZeroU32::new(10).unwrap()
        ),
        "in-flight git_run_action completing after unlink must not resurrect PR"
    );
    assert!(forge2.linked_thread_prs(&tid).is_empty());
}

#[tokio::test]
async fn refresh_epoch_updates_without_receivers_and_is_monotonic() {
    let data = tempfile::tempdir().unwrap();
    let forge = Arc::new(ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig::default()),
        None,
    ));
    // Bump three times while NO subscribers exist.
    assert_eq!(forge.bump_refresh_epoch(), 1);
    assert_eq!(forge.bump_refresh_epoch(), 2);
    assert_eq!(forge.bump_refresh_epoch(), 3);
    // A late subscriber MUST immediately see epoch 3, not initial 0.
    let rx = forge.subscribe_refreshes();
    assert_eq!(*rx.borrow(), 3);
    assert_eq!(forge.pr_refresh_epoch(), 3);
}

#[tokio::test]
async fn concurrent_unlink_during_git_status_does_not_return_dismissed_pr() {
    let data = tempfile::tempdir().unwrap();
    let (_repo_dir, work) = init_tracked_branch_repo("feat/race-status");
    let pr10 = make_summary(10, "feat/race-status", PullRequestState::Open, "PR #10");
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let gated = Arc::new(GatedPrDriver {
        prs: Mutex::new(vec![pr10.clone()]),
        entered: entered.clone(),
        release: release.clone(),
    });
    let forge = Arc::new(ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig {
            pr_driver: Some(gated),
            ..Default::default()
        }),
        None,
    ));
    let tid = ThreadId::new("thr-race-status");
    let pr10_ref = PullRequestRef {
        host: "github.com".into(),
        repository: "owner/repo".into(),
        number: NonZeroU32::new(10).unwrap(),
    };
    // First link it as merged so git_status takes the discovery path while holding fallback_linked,
    // OR leave unlinked so discovery runs and we unlink concurrently?
    // Test the direct race: PR is linked+unlinked (tombstone created) while git_status awaits find_open_prs.
    let forge_bg = forge.clone();
    let work_bg = work.clone();
    let tid_bg = tid.clone();
    let handle =
        tokio::spawn(async move { forge_bg.git_status(&work_bg, Some(&tid_bg), true).await });
    entered.notified().await;
    forge.link_thread_pr(tid.clone(), work.clone(), pr10.clone());
    assert!(forge.unlink_thread_pr(&tid, &pr10_ref).unwrap());
    release.notify_one();
    let gs = handle.await.unwrap().unwrap();
    assert!(
        gs.pr.is_none(),
        "git_status must not return a PR unlinked concurrently during discovery"
    );
}

#[tokio::test]
async fn historical_check_uses_state_specific_timestamp_and_discovery_rechecks_branch() {
    // v1 ThreadPullRequestService.ts:56-66: merged PR with missing mergedAt does NOT fall back to updatedAt.
    let mut merged_without_merged_at =
        make_summary(99, "feat/recheck", PullRequestState::Merged, "No mergedAt");
    merged_without_merged_at.merged_at = None;
    merged_without_merged_at.updated_at = Some("2020-01-01T00:00:00Z".into());
    assert!(
        !is_historical_pr_for_thread(Some("2026-12-04T08:00:00Z"), &merged_without_merged_at),
        "merged PR without mergedAt must not fall back to updatedAt"
    );

    // Branch switches while discover_branch_prs awaits the driver -> must NOT link stale branch PR.
    let data = tempfile::tempdir().unwrap();
    let (_repo_dir, work) = init_tracked_branch_repo("feat/branch-a");
    let pr_a = make_summary(20, "feat/branch-a", PullRequestState::Open, "Branch A PR");
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let gated = Arc::new(GatedPrDriver {
        prs: Mutex::new(vec![pr_a]),
        entered: entered.clone(),
        release: release.clone(),
    });
    let forge = Arc::new(ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig {
            pr_driver: Some(gated),
            ..Default::default()
        }),
        None,
    ));
    let tid = ThreadId::new("thr-branch-switch");
    let forge_bg = forge.clone();
    let work_bg = work.clone();
    let tid_bg = tid.clone();
    let handle = tokio::spawn(async move {
        forge_bg
            .discover_branch_prs(&tid_bg, &work_bg, None, Some("2026-12-04T08:00:00Z"), true)
            .await
    });
    entered.notified().await;
    run_git(&work, &["checkout", "main"]);
    release.notify_one();
    let changed = handle.await.unwrap().unwrap();
    assert!(
        !changed,
        "branch changed mid-discovery must not link stale PR"
    );
    assert!(forge.linked_thread_prs(&tid).is_empty());
}

struct GatedForgeBackend {
    summary: PullRequestSummary,
    entered: Arc<Notify>,
    release: Arc<Notify>,
}

#[async_trait]
impl ForgeBackend for GatedForgeBackend {
    async fn read_pull_request(
        &self,
        _request: &ForgePrRef,
    ) -> Result<PullRequestSummary, ForgeBackendError> {
        self.entered.notify_one();
        self.release.notified().await;
        Ok(self.summary.clone())
    }
}

#[tokio::test]
async fn concurrent_unlink_during_thread_pull_request_refresh_drops_stale_pr() {
    let data = tempfile::tempdir().unwrap();
    let (_repo_dir, work) = init_tracked_branch_repo("feat/race-refresh");
    let pr10 = make_summary(10, "feat/race-refresh", PullRequestState::Open, "PR #10");
    let mut pr10_fresh = pr10.clone();
    pr10_fresh.title = "PR #10 fresh".into();
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let backend = Arc::new(GatedForgeBackend {
        summary: pr10_fresh,
        entered: entered.clone(),
        release: release.clone(),
    });
    let forge = Arc::new(ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::new(backend)),
            ..Default::default()
        }),
        None,
    ));
    let tid = ThreadId::new("thr-race-refresh");
    let pr10_ref = PullRequestRef {
        host: "github.com".into(),
        repository: "owner/repo".into(),
        number: NonZeroU32::new(10).unwrap(),
    };
    forge.link_thread_pr(tid.clone(), work.clone(), pr10);
    let forge_bg = forge.clone();
    let work_bg = work.clone();
    let tid_bg = tid.clone();
    let handle = tokio::spawn(async move {
        forge_bg
            .thread_pull_request(&tid_bg, Some(work_bg), false)
            .await
    });
    entered.notified().await;
    assert!(forge.unlink_thread_pr(&tid, &pr10_ref).unwrap());
    release.notify_one();
    let status = handle.await.unwrap().unwrap();
    assert!(
        status.pull_request.is_none(),
        "thread_pull_request must not return a PR unlinked while refresh was in flight"
    );
    assert!(status.pull_requests.is_none());
}

#[test]
fn unlink_persistence_failure_returns_err_and_leaves_memory_unchanged() {
    let data = tempfile::tempdir().unwrap();
    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig::default()),
        None,
    );
    let tid = ThreadId::new("thr-persist-fail");
    let pr10 = make_summary(10, "feat/persist", PullRequestState::Open, "PR #10");
    let pr10_ref = PullRequestRef {
        host: "github.com".into(),
        repository: "owner/repo".into(),
        number: NonZeroU32::new(10).unwrap(),
    };
    forge
        .try_link_thread_pr(tid.clone(), data.path().to_path_buf(), pr10)
        .unwrap();

    // Replace thread-prs.json with a directory so atomic rename fails with EISDIR.
    let target = data.path().join("thread-prs.json");
    std::fs::remove_file(&target).unwrap();
    std::fs::create_dir(&target).unwrap();

    assert!(
        forge.unlink_thread_pr(&tid, &pr10_ref).is_err(),
        "unlink must propagate persistence failure"
    );
    // In-memory state was not mutated ahead of disk.
    assert!(!forge.is_pr_dismissed(
        &tid,
        "github.com",
        "owner/repo",
        NonZeroU32::new(10).unwrap()
    ));
    assert_eq!(forge.linked_thread_prs(&tid).len(), 1);
}
