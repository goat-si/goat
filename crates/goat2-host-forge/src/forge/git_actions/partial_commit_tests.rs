//! Partial-file commit safety (lane goat2_git_sync item 4; docs/backlog/P2.md "Two git edge-case
//! divergences" part 1). GOAT 1 @ 064e2b2814d: `apps/server/src/vcs/GitVcsDriverCore.ts:1839-1914`
//! (`stageCommitChanges`: operation heads incl. reftable refs, unselected conflicts kept) and
//! `:2041-2056` (`commit --only`), `apps/server/src/vcs/commitOperationHeads.ts:1-6`.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use goat2_contracts::{GitCommitStepStatus, GitStackedAction, PullRequestSummary};

use super::{CreatePrInput, ForgePrDriver, GitActionError, StackedActionInput, run_stacked_action};
use crate::worktree::git::Git;

struct NoPrDriver;

#[async_trait]
impl ForgePrDriver for NoPrDriver {
    async fn check_ready(&self, _cwd: &Path) -> Result<(), GitActionError> {
        Ok(())
    }
    async fn find_open_pr(
        &self,
        _cwd: &Path,
        _head_branch: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError> {
        Ok(None)
    }
    async fn create_pr(
        &self,
        _cwd: &Path,
        _input: CreatePrInput,
    ) -> Result<PullRequestSummary, GitActionError> {
        Err(GitActionError::Unavailable("not used".into()))
    }
}

fn git_out(cwd: &Path, args: &[&str]) -> std::process::Output {
    goat2_host_testkit::git()
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "GOAT Test")
        .env("GIT_AUTHOR_EMAIL", "test@goat.local")
        .env("GIT_COMMITTER_NAME", "GOAT Test")
        .env("GIT_COMMITTER_EMAIL", "test@goat.local")
        .output()
        .expect("spawn git")
}

fn git_ok(cwd: &Path, args: &[&str]) -> String {
    let out = git_out(cwd, args);
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn git_fails(cwd: &Path, args: &[&str]) {
    let out = git_out(cwd, args);
    assert!(!out.status.success(), "git {args:?} was expected to fail");
}

fn init_repo(extra_init: &[&str]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let mut init = vec!["init", "--initial-branch=main"];
    init.extend_from_slice(extra_init);
    git_ok(&work, &init);
    git_ok(&work, &["config", "user.name", "GOAT Test"]);
    git_ok(&work, &["config", "user.email", "test@goat.local"]);
    git_ok(&work, &["config", "commit.gpgsign", "false"]);
    std::fs::write(work.join("c.txt"), "base\n").unwrap();
    git_ok(&work, &["add", "c.txt"]);
    git_ok(&work, &["commit", "-m", "initial"]);
    (dir, work)
}

fn commit_input(work: &Path, paths: &[&str]) -> StackedActionInput {
    StackedActionInput {
        cwd: work.to_path_buf(),
        action: GitStackedAction::Commit,
        commit_message: Some("selected only".to_owned()),
        feature_branch: false,
        branch_name: None,
        file_paths: Some(paths.iter().map(|p| (*p).to_owned()).collect()),
        pr_title: None,
        pr_body: None,
        pr_base_branch: None,
        pr_draft: false,
    }
}

fn unmerged_paths(work: &Path) -> Vec<String> {
    git_ok(work, &["diff", "--name-only", "--diff-filter=U"])
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Leaves c.txt conflicted in the index without MERGE_HEAD / CHERRY_PICK_HEAD (a `stash pop`
/// conflict), so only the unmerged-path check can protect it.
fn conflict_c_txt_with_stash_pop(work: &Path) {
    std::fs::write(work.join("c.txt"), "stashed\n").unwrap();
    git_ok(work, &["stash"]);
    std::fs::write(work.join("c.txt"), "committed\n").unwrap();
    git_ok(work, &["commit", "-am", "change c"]);
    git_fails(work, &["stash", "pop"]);
    assert_eq!(unmerged_paths(work), vec!["c.txt".to_owned()]);
}

/// v1 GitVcsDriverCore.ts:1893-1903 + :2041-2056: with an unselected conflicted file the index
/// is kept (no reset) and the commit takes only the selected paths (`commit --only`).
#[tokio::test]
async fn partial_commit_keeps_unselected_conflicts_and_commits_only_selected_paths() {
    let (_dir, work) = init_repo(&[]);
    conflict_c_txt_with_stash_pop(&work);
    // A pre-staged, unselected file must stay staged and out of the commit too.
    std::fs::write(work.join("b.txt"), "staged\n").unwrap();
    git_ok(&work, &["add", "b.txt"]);
    std::fs::write(work.join("a.txt"), "selected\n").unwrap();
    let before = git_ok(&work, &["rev-parse", "HEAD"]);

    let result = run_stacked_action(
        &Git::default(),
        &NoPrDriver,
        commit_input(&work, &["a.txt"]),
    )
    .await
    .map_err(|f| f.error)
    .expect("partial commit succeeds");
    assert_eq!(result.commit.status, GitCommitStepStatus::Created);

    assert_eq!(
        unmerged_paths(&work),
        vec!["c.txt".to_owned()],
        "the unselected conflict must still be unmerged after the partial commit"
    );
    let committed = git_ok(
        &work,
        &["diff-tree", "--no-commit-id", "--name-only", "-r", "HEAD"],
    );
    assert_eq!(committed, "a.txt", "only the selected path is committed");
    assert_eq!(git_ok(&work, &["rev-parse", "HEAD~1"]), before);
    let staged = git_ok(
        &work,
        &["diff", "--cached", "--name-only", "--diff-filter=A"],
    );
    assert_eq!(
        staged, "b.txt",
        "the pre-staged unselected file stays staged"
    );
}

/// Without unselected conflicts the selected path still commits alone and earlier staged
/// entries are unstaged first (v1 GitVcsDriverCore.ts:1902-1904, unchanged GOAT 2 behaviour).
#[tokio::test]
async fn partial_commit_without_conflicts_resets_prestaged_entries() {
    let (_dir, work) = init_repo(&[]);
    std::fs::write(work.join("b.txt"), "staged\n").unwrap();
    git_ok(&work, &["add", "b.txt"]);
    std::fs::write(work.join("a.txt"), "selected\n").unwrap();

    run_stacked_action(
        &Git::default(),
        &NoPrDriver,
        commit_input(&work, &["a.txt"]),
    )
    .await
    .map_err(|f| f.error)
    .expect("partial commit succeeds");

    let committed = git_ok(
        &work,
        &["diff-tree", "--no-commit-id", "--name-only", "-r", "HEAD"],
    );
    assert_eq!(committed, "a.txt");
    assert_eq!(git_ok(&work, &["diff", "--cached", "--name-only"]), "");
}

/// v1 commitOperationHeads.ts:5: a cherry-pick sequence whose CHERRY_PICK_HEAD was already
/// committed still has `sequencer/`, and a partial commit would break it.
#[tokio::test]
async fn partial_commit_refuses_while_a_cherry_pick_sequence_is_open() {
    let (_dir, work) = init_repo(&[]);
    git_ok(&work, &["checkout", "-q", "-b", "side"]);
    std::fs::write(work.join("c.txt"), "side one\n").unwrap();
    git_ok(&work, &["commit", "-qam", "side one"]);
    std::fs::write(work.join("d.txt"), "side two\n").unwrap();
    git_ok(&work, &["add", "d.txt"]);
    git_ok(&work, &["commit", "-qm", "side two"]);
    git_ok(&work, &["checkout", "-q", "main"]);
    std::fs::write(work.join("c.txt"), "main\n").unwrap();
    git_ok(&work, &["commit", "-qam", "main change"]);
    git_fails(&work, &["cherry-pick", "side~1", "side"]);
    std::fs::write(work.join("c.txt"), "resolved\n").unwrap();
    git_ok(&work, &["add", "c.txt"]);
    git_ok(&work, &["commit", "-qm", "resolved pick"]);
    assert!(work.join(".git/sequencer").is_dir());
    assert!(!work.join(".git/CHERRY_PICK_HEAD").exists());
    std::fs::write(work.join("a.txt"), "selected\n").unwrap();
    let head = git_ok(&work, &["rev-parse", "HEAD"]);

    let err = run_stacked_action(
        &Git::default(),
        &NoPrDriver,
        commit_input(&work, &["a.txt"]),
    )
    .await
    .expect_err("partial commit refused")
    .error;
    assert_eq!(
        err,
        GitActionError::Precondition(
            "Cannot commit selected files during a cherry-pick or revert. Commit all files to finish the cherry-pick or revert."
                .to_owned()
        )
    );
    assert_eq!(git_ok(&work, &["rev-parse", "HEAD"]), head);
}

/// v1 GitVcsDriverCore.ts:1847-1869: reftable keeps CHERRY_PICK_HEAD as a ref with no file under
/// .git. Needs git 2.45+ (`init --ref-format=reftable`).
#[tokio::test]
async fn partial_commit_refuses_reftable_cherry_pick_in_progress() {
    let probe = tempfile::tempdir().unwrap();
    if !git_out(
        probe.path(),
        &["init", "-q", "--ref-format=reftable", "probe"],
    )
    .status
    .success()
    {
        eprintln!("NOT RUN: this git has no reftable support (needs 2.45+)");
        return;
    }
    let (_dir, work) = init_repo(&["--ref-format=reftable"]);
    git_ok(&work, &["checkout", "-q", "-b", "side"]);
    std::fs::write(work.join("c.txt"), "side\n").unwrap();
    git_ok(&work, &["commit", "-qam", "side"]);
    git_ok(&work, &["checkout", "-q", "main"]);
    std::fs::write(work.join("c.txt"), "main\n").unwrap();
    git_ok(&work, &["commit", "-qam", "main change"]);
    git_fails(&work, &["cherry-pick", "side"]);
    let git_path = git_ok(&work, &["rev-parse", "--git-path", "CHERRY_PICK_HEAD"]);
    assert!(
        !work.join(git_path).exists(),
        "reftable keeps CHERRY_PICK_HEAD as a ref, not a file"
    );
    std::fs::write(work.join("a.txt"), "selected\n").unwrap();

    let err = run_stacked_action(
        &Git::default(),
        &NoPrDriver,
        commit_input(&work, &["a.txt"]),
    )
    .await
    .expect_err("partial commit refused")
    .error;
    assert_eq!(
        err,
        GitActionError::Precondition(
            "Cannot commit selected files during a cherry-pick. Commit all files to finish the cherry-pick."
                .to_owned()
        )
    );
}

/// v1 GitVcsDriverCore.ts:1850-1864: the ref check (the reftable path) counts the pseudo-ref
/// itself and never a branch that only shares its name. Runs on any git: the files backend
/// resolves the pseudo-ref the same way.
#[tokio::test]
async fn operation_ref_check_ignores_a_same_named_branch() {
    let (_dir, work) = init_repo(&[]);
    let git = Git::default();
    git_ok(&work, &["branch", "CHERRY_PICK_HEAD"]);
    assert!(
        !super::partial_commit::is_operation_ref(&git, &work, "CHERRY_PICK_HEAD")
            .await
            .unwrap(),
        "a branch named CHERRY_PICK_HEAD is no cherry-pick in progress"
    );
    assert_eq!(
        super::partial_commit::in_progress_operation(&git, &work)
            .await
            .unwrap(),
        None
    );
    git_ok(&work, &["update-ref", "REVERT_HEAD", "HEAD"]);
    assert!(
        super::partial_commit::is_operation_ref(&git, &work, "REVERT_HEAD")
            .await
            .unwrap()
    );
    assert_eq!(
        super::partial_commit::in_progress_operation(&git, &work)
            .await
            .unwrap(),
        Some("revert")
    );
}
