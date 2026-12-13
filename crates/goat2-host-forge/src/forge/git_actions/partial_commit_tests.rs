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
        pr_template_path: None,
        pr_target_parent: false,
        validated_fork_target: None,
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

#[cfg(windows)]
#[tokio::test]
async fn partial_commit_with_a_locked_file_preserves_the_staged_version() {
    use std::os::windows::fs::OpenOptionsExt;

    let (_dir, work) = init_repo(&[]);
    std::fs::write(work.join("b.txt"), "staged version\n").unwrap();
    git_ok(&work, &["add", "b.txt"]);
    std::fs::write(work.join("b.txt"), "different working copy\n").unwrap();
    let selected = work.join("c.txt");
    std::fs::write(&selected, "selected edit\n").unwrap();
    let head = git_ok(&work, &["rev-parse", "HEAD"]);
    let index_tree = git_ok(&work, &["write-tree"]);
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&selected)
        .unwrap();
    assert!(std::fs::read(&selected).is_err());

    let failure = run_stacked_action(
        &Git::default(),
        &NoPrDriver,
        commit_input(&work, &["c.txt"]),
    )
    .await
    .expect_err("staging the locked path must fail");
    assert!(
        matches!(
            &failure.error,
            GitActionError::LockedFile(locked)
                if locked.locked_path.as_deref() == Some("c.txt")
                    && locked.preserved_index_tree.as_deref() == Some(index_tree.as_str())
                    && !locked.retry_guidance.is_empty()
        ),
        "expected structured LockedFile error, got {:?}",
        failure.error
    );
    assert!(!failure.mutated);
    assert_eq!(git_ok(&work, &["rev-parse", "HEAD"]), head);
    git_fails(&work, &["rev-parse", "--verify", "--quiet", "ORIG_HEAD"]);
    assert_eq!(git_ok(&work, &["write-tree"]), index_tree);
    assert_eq!(git_ok(&work, &["show", ":b.txt"]), "staged version");

    drop(lock);
    run_stacked_action(
        &Git::default(),
        &NoPrDriver,
        commit_input(&work, &["c.txt"]),
    )
    .await
    .map_err(|failure| failure.error)
    .expect("the same selection can be committed after releasing the file");
    assert_eq!(git_ok(&work, &["show", "HEAD:c.txt"]), "selected edit");
    assert_eq!(git_ok(&work, &["diff", "--cached", "--name-only"]), "");
    assert_eq!(
        std::fs::read_to_string(work.join("b.txt")).unwrap(),
        "different working copy\n"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn partial_commit_updates_the_target_of_a_linked_index() {
    let (_dir, work) = init_repo(&[]);
    let index = work.join(".git/index");
    let target = work.join(".git/linked-index");
    std::fs::rename(&index, &target).unwrap();
    std::os::unix::fs::symlink("linked-index", &index).unwrap();
    std::fs::write(work.join("c.txt"), "selected edit\n").unwrap();

    run_stacked_action(
        &Git::default(),
        &NoPrDriver,
        commit_input(&work, &["c.txt"]),
    )
    .await
    .map_err(|failure| failure.error)
    .expect("the linked index should allow a selected commit");

    assert_eq!(
        std::fs::read_link(&index).unwrap(),
        Path::new("linked-index")
    );
    assert_eq!(git_ok(&work, &["show", ":c.txt"]), "selected edit");
    assert_eq!(git_ok(&work, &["show", "HEAD:c.txt"]), "selected edit");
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

/// Review R1 P1: git's `--git-path` lines are paths, so leading spaces belong to them (a relative
/// git dir may start with a space); only the line break is dropped, and a missing line is a
/// failed check, not "no operation".
#[test]
fn git_path_lines_keep_leading_spaces_and_require_every_line() {
    use super::partial_commit::parse_git_path_lines;
    assert_eq!(
        parse_git_path_lines(" gd/MERGE_HEAD\n gd/CHERRY_PICK_HEAD\n", 2),
        Some(vec![" gd/MERGE_HEAD", " gd/CHERRY_PICK_HEAD"])
    );
    assert_eq!(
        parse_git_path_lines(".git/MERGE_HEAD\r\n", 1),
        Some(vec![".git/MERGE_HEAD"])
    );
    assert_eq!(parse_git_path_lines(".git/MERGE_HEAD\n", 2), None);
    assert_eq!(parse_git_path_lines(".git/MERGE_HEAD\n\n", 2), None);
}

/// Review R1 P2: a cut-off unmerged-path list cannot prove that every conflict is selected, so
/// the check fails instead of letting reset drop the missing conflict's stages.
#[tokio::test]
async fn unmerged_path_check_fails_closed_on_cut_off_output() {
    let (_dir, work) = init_repo(&[]);
    let long = "a-conflicted-file-with-a-long-name.txt";
    std::fs::write(work.join(long), "base\n").unwrap();
    git_ok(&work, &["add", long]);
    git_ok(&work, &["commit", "-qm", "long"]);
    std::fs::write(work.join(long), "stashed\n").unwrap();
    git_ok(&work, &["stash"]);
    std::fs::write(work.join(long), "committed\n").unwrap();
    git_ok(&work, &["commit", "-qam", "change"]);
    git_fails(&work, &["stash", "pop"]);
    let selected = vec!["c.txt".to_owned()];
    let git = Git::default();
    assert!(
        super::partial_commit::has_unselected_conflicts(&git, &work, &selected)
            .await
            .unwrap(),
        "full output sees the unselected conflict"
    );
    let capped =
        super::partial_commit::has_unselected_conflicts_capped(&git, &work, &selected, Some(4))
            .await;
    assert!(
        capped.is_err(),
        "a cut-off list must fail the check, got {capped:?}"
    );
}

/// Review R2 P2: a cut-off `rev-parse --symbolic-full-name` answer cannot prove the ref is not
/// an open operation, so the check fails instead of reading as "no operation".
#[tokio::test]
async fn operation_ref_check_fails_closed_on_cut_off_output() {
    let (_dir, work) = init_repo(&[]);
    let git = Git::default();
    git_ok(&work, &["update-ref", "REVERT_HEAD", "HEAD"]);
    let capped =
        super::partial_commit::is_operation_ref_capped(&git, &work, "REVERT_HEAD", Some(4)).await;
    assert!(
        capped.is_err(),
        "a cut-off answer must fail the check, got {capped:?}"
    );
}

/// A rooted staging path names a file outside the repository: `/x` on Unix, and on Windows
/// also `\\x` and `/x` (no drive letter, so `Path::is_absolute` is false there: the root of
/// the current drive). The action refuses it before running git, with the selected file and
/// HEAD untouched.
#[tokio::test]
async fn rooted_staging_paths_are_refused_before_git() {
    let (_dir, work) = init_repo(&[]);
    std::fs::write(work.join("a.txt"), "selected\n").unwrap();
    let before = git_ok(&work, &["rev-parse", "HEAD"]);
    let mut rooted = vec!["/x", "/a.txt"];
    if cfg!(windows) {
        rooted.extend(["\\x", "\\a.txt", "/", "\\"]);
    }
    for path in rooted {
        let result = run_stacked_action(
            &Git::default(),
            &NoPrDriver,
            commit_input(&work, &["a.txt", path]),
        )
        .await;
        match result {
            Err(failure) => assert!(
                matches!(
                    &failure.error,
                    GitActionError::InvalidRequest(message)
                        if message == "Commit file paths must be relative to the repository."
                ),
                "{path:?} must be refused as a non-relative path, got {:?}",
                failure.error
            ),
            Ok(result) => panic!("{path:?} must be refused, the action ran: {result:?}"),
        }
        assert_eq!(git_ok(&work, &["rev-parse", "HEAD"]), before, "{path:?}");
        assert_eq!(
            git_ok(&work, &["status", "--porcelain"]),
            "?? a.txt",
            "{path:?}"
        );
    }
}

/// `[P1 B3]` RED -> GREEN regression: when `git commit` fails after staging selected paths
/// (e.g. a failing pre-commit hook or transient error), previously staged user hunks on other
/// files must remain 100% atomically preserved in `.git/index` (never dropped by an early index
/// replacement or destructive `git reset`).
#[cfg(unix)]
#[tokio::test]
async fn partial_commit_preserves_prestaged_hunks_when_commit_fails() {
    use std::os::unix::fs::PermissionsExt;

    let (_dir, work) = init_repo(&[]);
    std::fs::write(work.join("b.txt"), "staged version\n").unwrap();
    git_ok(&work, &["add", "b.txt"]);
    std::fs::write(work.join("b.txt"), "different working copy\n").unwrap();
    std::fs::write(work.join("c.txt"), "selected edit\n").unwrap();

    let hook = work.join(".git/hooks/pre-commit");
    std::fs::write(&hook, "#!/bin/sh\necho 'hook refused commit' >&2\nexit 1\n").unwrap();
    let mut perms = std::fs::metadata(&hook).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&hook, perms).unwrap();

    let head = git_ok(&work, &["rev-parse", "HEAD"]);
    let index_tree = git_ok(&work, &["write-tree"]);

    let failure = run_stacked_action(
        &Git::default(),
        &NoPrDriver,
        commit_input(&work, &["c.txt"]),
    )
    .await
    .expect_err("pre-commit hook failure must fail the commit");

    assert_eq!(git_ok(&work, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        git_ok(&work, &["write-tree"]),
        index_tree,
        "previously staged index tree must be 100% preserved when commit fails"
    );
    assert_eq!(
        git_ok(&work, &["show", ":b.txt"]),
        "staged version",
        "previously staged file content must not be dropped"
    );
    assert!(
        !failure.mutated,
        "failed pre-commit must report mutated == false when HEAD and index are unchanged"
    );
}

/// `[P1 B3]` RED -> GREEN regression: when full commit staging (`file_paths: None`, as in
/// Commit & Push) fails because a working-tree file is locked (`ERROR_SHARING_VIOLATION` /
/// `EBUSY`), previously staged hunks are 100% preserved, `mutated` is `false`, and the error
/// carries the locked path plus retry guidance.
#[cfg(unix)]
#[tokio::test]
async fn commit_all_locked_file_preserves_staged_hunks_with_retry_guidance() {
    use std::os::unix::fs::PermissionsExt;

    let (dir, work) = init_repo(&[]);
    std::fs::write(work.join("b.txt"), "staged hunk\n").unwrap();
    git_ok(&work, &["add", "b.txt"]);
    std::fs::write(work.join("b.txt"), "unstaged edit\n").unwrap();
    std::fs::write(work.join("locked.txt"), "held by another process\n").unwrap();

    let head = git_ok(&work, &["rev-parse", "HEAD"]);
    let index_tree = git_ok(&work, &["write-tree"]);

    // Wrapper git that delegates all commands except `add -A`, simulating Windows sharing violation.
    let real_git = String::from_utf8(
        std::process::Command::new("which")
            .arg("git")
            .output()
            .expect("locate git")
            .stdout,
    )
    .unwrap();
    let real_git = real_git.trim();
    let wrapper = dir.path().join("fake-git-lock.sh");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nfor arg in \"$@\"; do\n  if [ \"$arg\" = \"add\" ]; then\n    echo 'error: open(\"locked.txt\"): Permission denied (ERROR_SHARING_VIOLATION)' >&2\n    echo 'error: unable to index file '\''locked.txt'\''' >&2\n    exit 128\n  fi\ndone\nexec '{real_git}' \"$@\"\n"
        ),
    )
    .unwrap();
    let mut perms = std::fs::metadata(&wrapper).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&wrapper, perms).unwrap();

    let mut input = commit_input(&work, &[]);
    input.file_paths = None;

    let failure = run_stacked_action(&Git::new(&wrapper), &NoPrDriver, input)
        .await
        .expect_err("locked working-tree file must fail staging");

    assert_eq!(git_ok(&work, &["rev-parse", "HEAD"]), head);
    assert_eq!(git_ok(&work, &["write-tree"]), index_tree);
    assert_eq!(git_ok(&work, &["show", ":b.txt"]), "staged hunk");
    assert!(
        !failure.mutated,
        "failed locked-file staging must leave mutated == false"
    );
    assert!(
        matches!(
            &failure.error,
            GitActionError::LockedFile(locked)
                if locked.locked_path.as_deref() == Some("locked.txt")
                    && locked.kind == super::LockedFileErrorKind::SharingViolation
                    && locked.preserved_index_tree.as_deref() == Some(index_tree.as_str())
                    && locked.retry_guidance.to_ascii_lowercase().contains("retry")
        ),
        "expected structured LockedFile error with preserved tree, got {:?}",
        failure.error
    );
    let msg = failure.error.to_string();
    assert!(
        msg.contains("locked.txt") && msg.to_ascii_lowercase().contains("retry"),
        "expected locked path and retry guidance, got: {msg}"
    );
}

#[test]
fn classify_locked_file_error_distinguishes_locks_from_generic_unix_eacces() {
    use super::partial_commit::{
        classify_locked_file_error_for_platform, is_lock_io_error_for_platform,
    };
    use super::{LockedFileErrorKind, classify_locked_file_error};

    let win = classify_locked_file_error(
        "error: open(\"dir/file.txt\"): ERROR_SHARING_VIOLATION (os error 32)",
        &[],
        Some("deadbeef".to_owned()),
    )
    .expect("sharing violation classified");
    assert_eq!(win.kind, LockedFileErrorKind::SharingViolation);
    assert_eq!(win.locked_path.as_deref(), Some("dir/file.txt"));
    assert_eq!(win.preserved_index_tree.as_deref(), Some("deadbeef"));

    let busy = classify_locked_file_error(
        "fatal: unable to index file 'busy.bin': EBUSY (Device or resource busy)",
        &[],
        None,
    )
    .expect("EBUSY classified");
    assert_eq!(busy.kind, LockedFileErrorKind::ResourceBusy);
    assert_eq!(busy.locked_path.as_deref(), Some("busy.bin"));

    let idx = classify_locked_file_error(
        "fatal: Unable to create '.git/index.lock': File exists.",
        &["unrelated.txt".to_owned()],
        None,
    )
    .expect("index.lock classified");
    assert_eq!(idx.kind, LockedFileErrorKind::IndexLock);
    assert_eq!(idx.locked_path.as_deref(), Some(".git/index.lock"));

    let transient = classify_locked_file_error(
        "fatal: Another git process seems to be running in this repository",
        &["unrelated.txt".to_owned()],
        None,
    )
    .expect("transient lock classified");
    assert_eq!(transient.kind, LockedFileErrorKind::TransientLock);
    assert_eq!(
        transient.locked_path, None,
        "transient/index lock must not falsely blame candidate_paths[0]"
    );

    // False-positive guards: hook exit codes and patch conflicts on *index.lock files must not match.
    assert!(
        classify_locked_file_error("pre-commit hook exited with code 32", &[], None).is_none(),
        "bare hook exit code 32 must not classify as SharingViolation"
    );
    assert!(
        classify_locked_file_error("error: patch failed: fixture_index.lock:1", &[], None)
            .is_none(),
        "patch conflict on a file containing index.lock must not classify as IndexLock"
    );

    // Windows checkout/apply unlink & write permission lock errors + raw OS error 32/33 publish retry.
    let win_unlink = classify_locked_file_error_for_platform(
        "error: unable to unlink old 'foo.txt': Permission denied",
        &[],
        None,
        true,
    )
    .expect("Windows unlink Permission denied classified");
    assert_eq!(win_unlink.kind, LockedFileErrorKind::SharingViolation);
    assert_eq!(win_unlink.locked_path.as_deref(), Some("foo.txt"));
    assert!(is_lock_io_error_for_platform(
        std::io::ErrorKind::Other,
        Some(32),
        true
    ));
    assert!(is_lock_io_error_for_platform(
        std::io::ErrorKind::Other,
        Some(33),
        true
    ));
    assert!(is_lock_io_error_for_platform(
        std::io::ErrorKind::ResourceBusy,
        None,
        false
    ));

    #[cfg(unix)]
    assert!(
        classify_locked_file_error(
            "error: open(\"secret.txt\"): Permission denied\nerror: unable to index file 'secret.txt'",
            &[],
            None,
        )
        .is_none(),
        "generic POSIX EACCES without lock indicator must not masquerade as LockedFile"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn partial_commit_with_split_index_preserves_real_index_on_abort() {
    use std::os::unix::fs::PermissionsExt;

    let (_dir, work) = init_repo(&[]);
    git_ok(&work, &["config", "core.splitIndex", "true"]);
    std::fs::write(work.join("b.txt"), "staged split\n").unwrap();
    git_ok(&work, &["add", "b.txt"]);
    std::fs::write(work.join("c.txt"), "selected edit\n").unwrap();

    let hook = work.join(".git/hooks/pre-commit");
    std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    let mut perms = std::fs::metadata(&hook).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&hook, perms).unwrap();

    let index_tree = git_ok(&work, &["write-tree"]);
    let failure = run_stacked_action(
        &Git::default(),
        &NoPrDriver,
        commit_input(&work, &["c.txt"]),
    )
    .await
    .expect_err("hook must abort commit");
    assert!(!failure.mutated);
    assert_eq!(git_ok(&work, &["write-tree"]), index_tree);
    assert_eq!(git_ok(&work, &["show", ":b.txt"]), "staged split");
}
