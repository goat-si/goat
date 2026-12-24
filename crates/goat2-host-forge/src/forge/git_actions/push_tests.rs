use super::upstream_tests::{repo, run};
use super::*;

#[tokio::test]
async fn remote_listing_nonzero_fails_closed() {
    let (_dir, _, work) = repo();
    std::fs::write(work.join(".git/config"), "[invalid\n").unwrap();
    let result = list_remotes(&Git::default(), &work).await;
    assert!(
        result.is_err(),
        "git remote failure must not be treated as no remotes: {result:?}"
    );
}

#[tokio::test]
async fn shared_base_selects_own_branch() {
    let (_dir, _, work) = repo();
    run(
        &work,
        &["checkout", "-b", "feat/x", "--track", "origin/main"],
    );
    let d = push::destination(&Git::default(), &work, "feat/x", true)
        .await
        .unwrap();
    assert_eq!(d.remote, "origin");
    assert_eq!(d.branch, "feat/x");
    assert!(d.publishes);
    assert!(d.push_remote.is_none());
    assert_eq!(d.upstream.unwrap().branch, "main");
}

#[tokio::test]
async fn branch_push_remote_overrides_default() {
    let (_dir, bare, work) = repo();
    run(&work, &["remote", "add", "fork", bare.to_str().unwrap()]);
    run(&work, &["checkout", "-b", "feat/x"]);
    run(&work, &["config", "remote.pushDefault", "origin"]);
    run(&work, &["config", "branch.feat/x.pushRemote", "fork"]);
    let d = push::destination(&Git::default(), &work, "feat/x", false)
        .await
        .unwrap();
    assert_eq!(d.remote, "fork");
}

#[tokio::test]
async fn push_default_selects_remote() {
    let (_dir, bare, work) = repo();
    run(&work, &["remote", "add", "fork", bare.to_str().unwrap()]);
    run(&work, &["checkout", "-b", "feat/x"]);
    run(&work, &["config", "remote.pushDefault", "fork"]);
    let d = push::destination(&Git::default(), &work, "feat/x", false)
        .await
        .unwrap();
    assert_eq!(d.remote, "fork");
}

#[tokio::test]
async fn local_tracking_publishes_own_branch() {
    let (_dir, _, work) = repo();
    run(&work, &["checkout", "-b", "feat/x", "--track", "main"]);
    let d = push::destination(&Git::default(), &work, "feat/x", true)
        .await
        .unwrap();
    assert_eq!(d.remote, "origin");
    assert_eq!(d.branch, "feat/x");
    assert_eq!(d.upstream.unwrap().remote, ".");
}

struct NoPr;
#[async_trait]
impl ForgePrDriver for NoPr {
    async fn check_ready(&self, _: &Path) -> Result<(), GitActionError> {
        Ok(())
    }
    async fn find_open_pr(
        &self,
        _: &Path,
        _: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError> {
        Ok(None)
    }
    async fn create_pr(
        &self,
        _: &Path,
        _: CreatePrInput,
    ) -> Result<PullRequestSummary, GitActionError> {
        panic!("PR not requested")
    }
}

async fn perform_push(work: &Path) -> Result<GitActionResult, GitActionFailure> {
    run_stacked_action(
        &Git::default(),
        &NoPr,
        StackedActionInput {
            cwd: work.to_owned(),
            action: GitStackedAction::Push,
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
    )
    .await
}

fn git_output(cwd: &Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[tokio::test]
async fn push_shared_base_preserves_main_and_records_base() {
    let (_dir, bare, work) = repo();
    let main = git_output(&bare, &["rev-parse", "refs/heads/main"]);
    run(
        &work,
        &["checkout", "-b", "feat/x", "--track", "origin/main"],
    );
    run(&work, &["commit", "--allow-empty", "-m", "feature"]);
    perform_push(&work).await.unwrap();
    assert_eq!(git_output(&bare, &["rev-parse", "refs/heads/main"]), main);
    assert_eq!(
        git_output(&bare, &["rev-parse", "refs/heads/feat/x"]),
        git_output(&work, &["rev-parse", "HEAD"])
    );
    assert_eq!(
        git_output(
            &work,
            &["config", "--get", "branch.feat/x.goat2-merge-base"]
        ),
        "main"
    );
    assert_eq!(
        git_output(
            &work,
            &["config", "--get", "branch.feat/x.goat2-merge-base-ref"]
        ),
        "refs/remotes/origin/main"
    );
    assert_eq!(
        read_git_status(&Git::default(), &work)
            .await
            .unwrap()
            .ahead_of_default_count,
        1
    );
    run(&work, &["commit", "--allow-empty", "-m", "second"]);
    perform_push(&work).await.unwrap();
    assert_eq!(git_output(&bare, &["rev-parse", "refs/heads/main"]), main);
    assert_eq!(
        git_output(&bare, &["rev-parse", "refs/heads/feat/x"]),
        git_output(&work, &["rev-parse", "HEAD"])
    );
}

#[tokio::test]
async fn push_keeps_the_base_ref_an_earlier_build_recorded() {
    let (_dir, _, work) = repo();
    run(
        &work,
        &["checkout", "-b", "feat/x", "--track", "origin/main"],
    );
    run(
        &work,
        &[
            "config",
            "branch.feat/x.t3-merge-base-ref",
            "refs/heads/main",
        ],
    );
    run(&work, &["commit", "--allow-empty", "-m", "feature"]);
    perform_push(&work).await.unwrap();
    assert_eq!(
        super::upstream::recorded_base(&Git::default(), &work, "feat/x").await,
        (Some("main".into()), Some("refs/heads/main".into()))
    );
}

#[tokio::test]
async fn push_uses_branch_push_remote() {
    let (dir, _, work) = repo();
    let fork = dir.path().join("fork");
    std::fs::create_dir(&fork).unwrap();
    run(&fork, &["init", "--bare", "--initial-branch=main"]);
    run(&work, &["remote", "add", "fork", fork.to_str().unwrap()]);
    run(
        &work,
        &["checkout", "-b", "feat/x", "--track", "origin/main"],
    );
    run(&work, &["config", "branch.feat/x.pushRemote", "fork"]);
    run(&work, &["commit", "--allow-empty", "-m", "feature"]);
    perform_push(&work).await.unwrap();
    assert_eq!(
        git_output(&fork, &["rev-parse", "refs/heads/feat/x"]),
        git_output(&work, &["rev-parse", "HEAD"])
    );
}

#[tokio::test]
async fn push_uses_remote_push_default() {
    let (dir, _, work) = repo();
    let fork = dir.path().join("fork");
    std::fs::create_dir(&fork).unwrap();
    run(&fork, &["init", "--bare", "--initial-branch=main"]);
    run(&work, &["remote", "add", "fork", fork.to_str().unwrap()]);
    run(&work, &["checkout", "-b", "feat/x"]);
    run(&work, &["config", "remote.pushDefault", "fork"]);
    run(&work, &["commit", "--allow-empty", "-m", "feature"]);
    perform_push(&work).await.unwrap();
    assert_eq!(
        git_output(&fork, &["rev-parse", "refs/heads/feat/x"]),
        git_output(&work, &["rev-parse", "HEAD"])
    );
}

#[tokio::test]
async fn push_local_tracking_publishes() {
    let (_dir, bare, work) = repo();
    run(&work, &["checkout", "-b", "feat/x", "--track", "main"]);
    run(&work, &["commit", "--allow-empty", "-m", "feature"]);
    perform_push(&work).await.unwrap();
    assert_eq!(
        git_output(&bare, &["rev-parse", "refs/heads/feat/x"]),
        git_output(&work, &["rev-parse", "HEAD"])
    );
}

#[tokio::test]
async fn push_recreates_gone_own_upstream() {
    let (_dir, bare, work) = repo();
    run(&work, &["checkout", "-b", "feat/x"]);
    run(&work, &["commit", "--allow-empty", "-m", "feature"]);
    run(&work, &["push", "-u", "origin", "feat/x"]);
    run(&bare, &["update-ref", "-d", "refs/heads/feat/x"]);
    run(&work, &["fetch", "--prune", "origin"]);
    perform_push(&work).await.unwrap();
    assert_eq!(
        git_output(&bare, &["rev-parse", "refs/heads/feat/x"]),
        git_output(&work, &["rev-parse", "HEAD"])
    );
}

#[tokio::test]
async fn push_skips_when_tracked_up_to_date() {
    let (_dir, _, work) = repo();
    run(&work, &["checkout", "-b", "feat/x"]);
    run(&work, &["commit", "--allow-empty", "-m", "feature"]);
    run(&work, &["push", "-u", "origin", "feat/x"]);
    let result = perform_push(&work).await.unwrap();
    assert_eq!(result.push.status, GitPushStepStatus::SkippedUpToDate);
}

#[tokio::test]
async fn rejected_non_fast_forward_is_classified() {
    let (dir, bare, work) = repo();
    run(&work, &["checkout", "-b", "feat/x"]);
    run(&work, &["commit", "--allow-empty", "-m", "feature"]);
    run(&work, &["push", "-u", "origin", "feat/x"]);
    let other = dir.path().join("other");
    run(
        dir.path(),
        &["clone", bare.to_str().unwrap(), other.to_str().unwrap()],
    );
    run(&other, &["checkout", "feat/x"]);
    run(&other, &["commit", "--allow-empty", "-m", "remote"]);
    run(&other, &["push", "origin", "feat/x"]);
    run(&work, &["commit", "--allow-empty", "-m", "local"]);
    let error = perform_push(&work).await.unwrap_err().error;
    assert_eq!(
        error,
        GitActionError::Precondition(
            "The remote has commits this branch doesn't have. Pull or rebase, then push again."
                .into()
        )
    );
}

#[cfg(unix)]
#[tokio::test]
async fn authentication_failure_is_classified() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, _, work) = repo();
    let fake = dir.path().join("fake-ssh");
    std::fs::write(
        &fake,
        "#!/bin/sh\nprintf '%s\\n' 'Permission denied (publickey).' >&2\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    run(&work, &["checkout", "-b", "feat/x"]);
    run(&work, &["commit", "--allow-empty", "-m", "feature"]);
    run(
        &work,
        &["config", "core.sshCommand", fake.to_str().unwrap()],
    );
    run(
        &work,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            "ssh://invalid.test/repo",
        ],
    );
    let error = perform_push(&work).await.unwrap_err().error;
    assert_eq!(
        error,
        GitActionError::Unavailable("Git command exited with a non-zero status.".into())
    );
}

#[tokio::test]
async fn review_prefixed_branch_with_upstream_never_updates_main() {
    let (_dir, bare, work) = repo();
    let main = git_output(&bare, &["rev-parse", "refs/heads/main"]);
    run(
        &work,
        &[
            "checkout",
            "-b",
            "origin/main",
            "--track",
            "refs/remotes/origin/main",
        ],
    );
    run(&work, &["commit", "--allow-empty", "-m", "feature"]);
    perform_push(&work).await.unwrap();
    assert_eq!(git_output(&bare, &["rev-parse", "refs/heads/main"]), main);
    assert_eq!(
        git_output(&bare, &["rev-parse", "refs/heads/origin/main"]),
        git_output(&work, &["rev-parse", "HEAD"])
    );
}

#[tokio::test]
async fn review_prefixed_branch_without_upstream_never_updates_main() {
    let (_dir, bare, work) = repo();
    let main = git_output(&bare, &["rev-parse", "refs/heads/main"]);
    run(&work, &["checkout", "-b", "origin/main", "--no-track"]);
    run(&work, &["commit", "--allow-empty", "-m", "feature"]);
    perform_push(&work).await.unwrap();
    assert_eq!(git_output(&bare, &["rev-parse", "refs/heads/main"]), main);
    assert_eq!(
        git_output(&bare, &["rev-parse", "refs/heads/origin/main"]),
        git_output(&work, &["rev-parse", "HEAD"])
    );
}

#[tokio::test]
async fn review_push_publishes_feature_at_shared_base() {
    let (_dir, bare, work) = repo();
    run(
        &work,
        &["checkout", "-b", "feat/x", "--track", "origin/main"],
    );
    let result = perform_push(&work).await.unwrap();
    assert_eq!(result.push.status, GitPushStepStatus::Pushed);
    assert_eq!(
        git_output(&bare, &["rev-parse", "refs/heads/feat/x"]),
        git_output(&work, &["rev-parse", "HEAD"])
    );
}

struct FakePr;
#[async_trait]
impl ForgePrDriver for FakePr {
    async fn check_ready(&self, _: &Path) -> Result<(), GitActionError> {
        Ok(())
    }
    async fn find_open_pr(
        &self,
        _: &Path,
        _: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError> {
        Ok(None)
    }
    async fn create_pr(
        &self,
        _: &Path,
        input: CreatePrInput,
    ) -> Result<PullRequestSummary, GitActionError> {
        Ok(PullRequestSummary {
            host: "test.invalid".into(),
            repository: "owner/repo".into(),
            number: std::num::NonZeroU32::new(1).unwrap(),
            url: "https://test.invalid/pr/1".into(),
            state: goat2_contracts::PullRequestState::Open,
            title: input.title,
            head_branch: input.head_branch,
            base_branch: input.base_branch,
            is_draft: false,
            updated_at: None,
            synced_at: "2026-01-01".into(),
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
        })
    }
}

#[tokio::test]
async fn review_create_pr_publishes_feature_at_shared_base() {
    let (_dir, bare, work) = repo();
    run(
        &work,
        &["checkout", "-b", "feat/x", "--track", "origin/main"],
    );
    let input = StackedActionInput {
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
    };
    let result = run_stacked_action(&Git::default(), &FakePr, input)
        .await
        .unwrap();
    assert_eq!(result.push.status, GitPushStepStatus::Pushed);
    assert_eq!(
        git_output(&bare, &["rev-parse", "refs/heads/feat/x"]),
        git_output(&work, &["rev-parse", "HEAD"])
    );
}

#[tokio::test]
async fn review_push_republishes_deleted_remote_without_prior_fetch() {
    let (_dir, bare, work) = repo();
    run(&work, &["checkout", "-b", "feat/x"]);
    run(&work, &["commit", "--allow-empty", "-m", "feature"]);
    run(&work, &["push", "-u", "origin", "feat/x"]);
    run(&bare, &["update-ref", "-d", "refs/heads/feat/x"]);
    let result = perform_push(&work).await.unwrap();
    assert_eq!(result.push.status, GitPushStepStatus::Pushed);
    assert_eq!(
        git_output(&bare, &["rev-parse", "refs/heads/feat/x"]),
        git_output(&work, &["rev-parse", "HEAD"])
    );
}

#[tokio::test]
async fn review_push_republishes_rewound_remote_without_prior_fetch() {
    let (_dir, bare, work) = repo();
    run(&work, &["checkout", "-b", "feat/x"]);
    run(&work, &["commit", "--allow-empty", "-m", "feature"]);
    run(&work, &["push", "-u", "origin", "feat/x"]);
    let earlier = git_output(&work, &["rev-parse", "HEAD^"]);
    run(&bare, &["update-ref", "refs/heads/feat/x", &earlier]);
    let result = perform_push(&work).await.unwrap();
    assert_eq!(result.push.status, GitPushStepStatus::Pushed);
    assert_eq!(
        git_output(&bare, &["rev-parse", "refs/heads/feat/x"]),
        git_output(&work, &["rev-parse", "HEAD"])
    );
}

#[tokio::test]
async fn review_push_rejects_unresolvable_destination() {
    let (_dir, bare, work) = repo();
    run(&work, &["checkout", "-b", "feat/x"]);
    run(&work, &["tag", "base"]);
    run(&work, &["push", "origin", "refs/tags/base"]);
    run(
        &work,
        &[
            "config",
            "--add",
            "remote.origin.fetch",
            "+refs/tags/*:refs/tags/*",
        ],
    );
    run(&work, &["config", "branch.feat/x.remote", "origin"]);
    run(&work, &["config", "branch.feat/x.merge", "refs/tags/base"]);
    run(&work, &["config", "push.default", "current"]);
    run(&work, &["commit", "--allow-empty", "-m", "feature"]);
    let status = read_git_status(&Git::default(), &work).await.unwrap();
    assert!(status.has_upstream, "test needs a live non-branch upstream");
    let error = perform_push(&work).await.unwrap_err().error;
    assert!(
        matches!(error, GitActionError::Precondition(_)),
        "{error:?}"
    );
    let output = goat2_host_testkit::git()
        .current_dir(&bare)
        .args(["show-ref", "--verify", "--quiet", "refs/heads/feat/x"])
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "raw git push published the feature branch"
    );
}

#[tokio::test]
async fn round2_slashed_remote_never_pushes_feature_into_main() {
    let (_dir, bare, work) = repo();
    let main = git_output(&bare, &["rev-parse", "refs/heads/main"]);
    run(&work, &["remote", "rename", "origin", "team/origin"]);
    run(
        &work,
        &[
            "checkout",
            "-b",
            "origin/main",
            "--track",
            "refs/remotes/team/origin/main",
        ],
    );
    run(&work, &["commit", "--allow-empty", "-m", "feature"]);
    perform_push(&work).await.unwrap();
    assert_eq!(git_output(&bare, &["rev-parse", "refs/heads/main"]), main);
    assert_eq!(
        git_output(&bare, &["rev-parse", "refs/heads/origin/main"]),
        git_output(&work, &["rev-parse", "HEAD"])
    );
}

struct RecordingPr {
    bare: PathBuf,
    expected: String,
    calls: std::sync::atomic::AtomicUsize,
    published_at_create: std::sync::atomic::AtomicBool,
}
#[async_trait]
impl ForgePrDriver for RecordingPr {
    async fn check_ready(&self, _: &Path) -> Result<(), GitActionError> {
        Ok(())
    }
    async fn find_open_pr(
        &self,
        _: &Path,
        _: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError> {
        Ok(None)
    }
    async fn create_pr(
        &self,
        cwd: &Path,
        input: CreatePrInput,
    ) -> Result<PullRequestSummary, GitActionError> {
        use std::sync::atomic::Ordering;
        self.calls.fetch_add(1, Ordering::SeqCst);
        let out = goat2_host_testkit::git()
            .current_dir(&self.bare)
            .args(["rev-parse", "--verify", "refs/heads/feat/x"])
            .output()
            .unwrap();
        self.published_at_create.store(
            out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == self.expected,
            Ordering::SeqCst,
        );
        FakePr.create_pr(cwd, input).await
    }
}

async fn create_pr_with(
    work: &Path,
    driver: &RecordingPr,
) -> Result<GitActionResult, GitActionFailure> {
    run_stacked_action(
        &Git::default(),
        driver,
        StackedActionInput {
            cwd: work.to_owned(),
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
    )
    .await
}

#[tokio::test]
async fn round2_create_pr_republishes_deleted_branch_before_creation() {
    use std::sync::atomic::Ordering;
    let (_dir, bare, work) = repo();
    run(&work, &["checkout", "-b", "feat/x"]);
    run(&work, &["commit", "--allow-empty", "-m", "feature"]);
    run(&work, &["push", "-u", "origin", "feat/x"]);
    let expected = git_output(&work, &["rev-parse", "HEAD"]);
    run(&bare, &["update-ref", "-d", "refs/heads/feat/x"]);
    let driver = RecordingPr {
        bare,
        expected,
        calls: 0.into(),
        published_at_create: false.into(),
    };
    let result = create_pr_with(&work, &driver).await.unwrap();
    assert_eq!(result.push.status, GitPushStepStatus::Pushed);
    assert_eq!(driver.calls.load(Ordering::SeqCst), 1);
    assert!(
        driver.published_at_create.load(Ordering::SeqCst),
        "branch must exist before PR creation"
    );
}

#[tokio::test]
async fn round2_create_pr_stops_if_rewound_remote_rejects_push() {
    use std::sync::atomic::Ordering;
    let (dir, bare, work) = repo();
    run(&work, &["checkout", "-b", "feat/x"]);
    run(&work, &["commit", "--allow-empty", "-m", "feature"]);
    run(&work, &["push", "-u", "origin", "feat/x"]);
    let expected = git_output(&work, &["rev-parse", "HEAD"]);
    let base = git_output(&work, &["rev-parse", "HEAD^"]);
    run(&bare, &["update-ref", "refs/heads/feat/x", &base]);
    let other = dir.path().join("other");
    run(
        dir.path(),
        &["clone", bare.to_str().unwrap(), other.to_str().unwrap()],
    );
    run(&other, &["checkout", "feat/x"]);
    run(&other, &["commit", "--allow-empty", "-m", "other"]);
    run(&other, &["push", "origin", "feat/x"]);
    let driver = RecordingPr {
        bare,
        expected,
        calls: 0.into(),
        published_at_create: false.into(),
    };
    let failure = create_pr_with(&work, &driver).await.unwrap_err();
    assert!(
        matches!(failure.error, GitActionError::Precondition(_)),
        "{:?}",
        failure.error
    );
    assert_eq!(
        driver.calls.load(Ordering::SeqCst),
        0,
        "PR creation must not run after rejected push"
    );
}

/// A push whose upstream bookkeeping meets another git's config.lock still records the upstream.
#[cfg(unix)]
#[tokio::test]
async fn recording_the_upstream_waits_out_a_config_lock() {
    let (_dir, _, work) = repo();
    let lock = super::git_config::testing::LockedConfig::new(&work, 2);
    let changed = record_pushed_upstream(&lock.git, &work, "topic", "origin", "topic")
        .await
        .unwrap();
    assert!(changed);
    assert_eq!(lock.writes(), 4, "two refused writes, then one per key");
    let git = Git::default();
    for (key, value) in [("remote", "origin"), ("merge", "refs/heads/topic")] {
        let read = read_config_value(&git, &work, &format!("branch.topic.{key}")).await;
        assert_eq!(read.as_deref(), Some(value));
    }
}

/// The git that held the lock recorded the base itself: its value stays and the push goes on.
#[cfg(unix)]
#[tokio::test]
async fn a_base_recorded_by_the_lock_holder_stays() {
    let (_dir, _, work) = repo();
    let lock = super::git_config::testing::LockedConfig::new(&work, 100);
    let upstream = push::Upstream {
        reference: "origin/main".into(),
        remote: "origin".into(),
        branch: "main".into(),
    };
    let config = work.join(".git/config");
    let before = std::fs::read_to_string(&config).unwrap();
    let holder = async {
        while lock.writes() == 0 {
            tokio::task::yield_now().await;
        }
        let recorded = "[branch \"topic\"]\n\tgoat2-merge-base = develop\n";
        std::fs::write(&config, format!("{before}{recorded}")).unwrap();
    };
    let (kept, ()) = tokio::join!(
        push::preserve_base(&lock.git, &work, "topic", &upstream),
        holder
    );
    kept.unwrap();
    assert_eq!(lock.writes(), 1);
    let git = Git::default();
    let base = read_config_value(&git, &work, "branch.topic.goat2-merge-base").await;
    assert_eq!(base.as_deref(), Some("develop"));
}
