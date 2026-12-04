use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use goat2_contracts::{PullRequestRef, PullRequestState, PullRequestSummary, ThreadId};

use super::git_actions::{CreatePrInput, ForgePrDriver, GitActionError};
use super::host::{ForgeHost, ForgeHostConfig, is_historical_pr_for_thread};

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
        viewer_review_requested: None,
        merged_at: None,
        closed_at: None,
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
    assert!(forge.unlink_thread_pr(&tid, &pr10_ref));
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
    assert!(!forge.unlink_thread_pr(&tid, &pr10_ref));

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
    assert_eq!(after_relink, vec![10, 11]);

    // 6. forget_thread_prs removes both links and tombstones.
    assert!(reloaded.unlink_thread_pr(&tid, &pr10_ref));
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
