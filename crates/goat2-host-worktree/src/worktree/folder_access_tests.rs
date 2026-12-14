//! #4106: a project folder GOAT cannot read (unmounted, refused, failing or stalled) is reported as
//! such and can be retried; only a readable folder git calls no repository is "not a Git repository".

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use goat2_contracts::PreparationFailureReason;

use super::folder_access::{
    FolderAccessError, FolderProblem, classify_git_failure, classify_io, git_system_error,
    test_hooks,
};
use super::git::Git;
use super::preflight::{PreflightError, WorktreeLaunch, check_worktree_base};
use super::prepare::{PrepareExtras, PrepareRequest, prepare};

/// A fake git that fails every command the way git does when it cannot read its folder.
fn failing_git(dir: &Path, stderr: &str) -> Git {
    let path = dir.join("fake-git");
    std::fs::write(
        &path,
        format!("#!/bin/sh\nprintf '%s\\n' '{stderr}' >&2\nexit 128\n"),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    Git::new(path)
}

fn launch(root: &Path) -> WorktreeLaunch<'_> {
    WorktreeLaunch {
        project_title: "goat2",
        workspace_root: root,
        base_ref: "goat2",
        branch: None,
        start_from_origin: true,
    }
}

fn request(root: &Path, data: &Path) -> PrepareRequest {
    PrepareRequest {
        project_title: "goat2".into(),
        project_root: root.to_path_buf(),
        strategy: serde_json::from_value(serde_json::json!({
            "type": "worktree", "baseRef": "goat2", "branch": "lane-x", "startFromOrigin": true
        }))
        .unwrap(),
        default_dir: data.join("worktrees"),
        worktrees_directory: String::new(),
        home: None,
        shell: super::setup_script::default_shell(),
        extras: PrepareExtras::default(),
        resume: None,
        planned_branch: None,
    }
}

fn unavailable(e: &PreflightError) -> FolderProblem {
    match e {
        PreflightError::FolderUnavailable { problem, .. } => problem.problem,
        other => panic!("expected a folder problem, got {other:?}: {other}"),
    }
}

/// The issue's case: git exits 128 with EINTR on an external SSD.
#[tokio::test]
async fn git_unable_to_read_its_folder_is_an_io_error_not_a_missing_repository() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("checkout");
    std::fs::create_dir(&root).unwrap();
    let git = failing_git(
        dir.path(),
        "fatal: Unable to read current working directory: Interrupted system call",
    );
    let e = check_worktree_base(&git, &launch(&root)).await.unwrap_err();
    assert_eq!(unavailable(&e), FolderProblem::Io, "{e}");
    let text = e.to_string();
    assert!(!text.contains("is not a Git repository"), "{text}");
    assert!(text.contains("Interrupted system call"), "{text}");
    assert!(text.contains(&root.display().to_string()), "{text}");

    let failure = prepare(&git, &request(&root, dir.path()))
        .await
        .unwrap_err();
    assert_eq!(failure.reason, PreparationFailureReason::FolderIoError);
    assert!(
        failure.can_retry,
        "a stalled volume can be retried once it answers"
    );
    assert!(
        !failure.error.contains("is not a Git repository"),
        "{}",
        failure.error
    );
}

#[tokio::test]
async fn git_refused_by_the_system_is_a_permission_problem_with_a_hint() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("checkout");
    std::fs::create_dir(&root).unwrap();
    let git = failing_git(
        dir.path(),
        "fatal: Unable to read current working directory: Operation not permitted",
    );
    let e = check_worktree_base(&git, &launch(&root)).await.unwrap_err();
    assert_eq!(unavailable(&e), FolderProblem::PermissionDenied, "{e}");
    assert!(e.to_string().contains("not allowed to open it"), "{e}");
    let failure = prepare(&git, &request(&root, dir.path()))
        .await
        .unwrap_err();
    assert_eq!(
        failure.reason,
        PreparationFailureReason::FolderPermissionDenied
    );
    assert!(failure.can_retry);
}

/// A folder that is not there (an unmounted volume) is found before git runs: the fake git
/// would answer "not a git repository".
#[tokio::test]
async fn a_missing_folder_is_reported_missing_before_git_is_asked() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Volumes/SSD/goat2");
    let git = failing_git(
        dir.path(),
        "fatal: not a git repository (or any of the parent directories): .git",
    );
    let e = check_worktree_base(&git, &launch(&root)).await.unwrap_err();
    assert_eq!(unavailable(&e), FolderProblem::Missing, "{e}");
    assert!(e.to_string().contains("may not be mounted"), "{e}");
    let failure = prepare(&git, &request(&root, dir.path()))
        .await
        .unwrap_err();
    assert_eq!(failure.reason, PreparationFailureReason::FolderMissing);
    assert!(failure.can_retry);
}

/// Filesystem errors from reading the folder (faked), each with its own reason.
#[tokio::test]
async fn filesystem_errors_of_the_folder_map_to_their_reason() {
    let dir = tempfile::tempdir().unwrap();
    let git = failing_git(
        dir.path(),
        "fatal: not a git repository (or any of the parent directories): .git",
    );
    let io = PreparationFailureReason::FolderIoError;
    let denied = PreparationFailureReason::FolderPermissionDenied;
    for (code, want, reason) in [
        (libc::EIO, FolderProblem::Io, io.clone()),
        (libc::ENXIO, FolderProblem::Io, io.clone()),
        (libc::ESTALE, FolderProblem::Io, io),
        (libc::EPERM, FolderProblem::PermissionDenied, denied.clone()),
        (libc::EACCES, FolderProblem::PermissionDenied, denied),
        (
            libc::ENOENT,
            FolderProblem::Missing,
            PreparationFailureReason::FolderMissing,
        ),
    ] {
        let root = dir.path().join(format!("checkout-{code}"));
        std::fs::create_dir(&root).unwrap();
        let _fault = test_hooks::fail(&root, code);
        let e = check_worktree_base(&git, &launch(&root)).await.unwrap_err();
        assert_eq!(unavailable(&e), want, "errno {code}: {e}");
        let failure = prepare(&git, &request(&root, dir.path()))
            .await
            .unwrap_err();
        assert_eq!(failure.reason, reason, "errno {code}");
        assert!(failure.can_retry, "errno {code}");
    }
}

/// A folder whose reads never return (a stalled volume, an unanswered privacy prompt) fails
/// after the probe's bound instead of hanging, and git is never started on it.
#[tokio::test]
async fn a_folder_that_does_not_answer_is_an_io_error() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("stuck");
    std::fs::create_dir(&root).unwrap();
    let ran = dir.path().join("git-ran");
    let fake = dir.path().join("fake-git");
    std::fs::write(
        &fake,
        format!("#!/bin/sh\ntouch '{}'\nexit 128\n", ran.display()),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let stuck = goat2_engine_api::fs_gate::test_hooks::stick(&root);
    let e = check_worktree_base(&Git::new(&fake), &launch(&root))
        .await
        .unwrap_err();
    // A second workspace check can occupy the spare slot. Further retries must fail fast.
    let again = super::folder_access::probe_folder(&root).await.unwrap_err();
    let cached = super::folder_access::probe_folder(&root).await.unwrap_err();
    assert_eq!(
        stuck.entered(),
        goat2_engine_api::fs_gate::PROBES_PER_FOLDER
    );
    stuck.release();
    assert!(again.detail.contains("ms elapsed"), "{again:?}");
    assert!(cached.detail.contains("No new read"), "{cached:?}");
    assert!(!cached.detail.contains("5 seconds"), "{cached:?}");
    assert_eq!(unavailable(&e), FolderProblem::Io, "{e}");
    assert!(e.to_string().contains("did not answer"), "{e}");
    assert!(!ran.exists(), "git ran on a folder that did not answer");
}

/// The first read stays in the kernel even after a remount. Retry can read through the link.
#[tokio::test]
async fn retry_can_read_a_symlink_while_one_old_probe_is_still_parked() {
    use goat2_engine_api::fs_gate;
    let dir = tempfile::tempdir().unwrap();
    let link = dir.path().join("checkout");
    std::os::unix::fs::symlink(dir.path(), &link).unwrap();
    let (release, parked) = std::sync::mpsc::channel::<()>();
    let timeout = fs_gate::probe(&link, move || parked.recv()).await;
    assert!(matches!(
        timeout,
        Err(fs_gate::FsGateError::NotResponding { .. })
    ));
    assert!(fs_gate::is_not_responding(&link));
    let retry = super::folder_access::probe_folder(&link).await;
    let marked = fs_gate::is_not_responding(&link);
    drop(release);
    assert_eq!(retry, Ok(()));
    assert!(!marked);
}

/// A readable folder git calls no repository stays "not a Git repository", not retryable.
#[tokio::test]
async fn a_readable_folder_that_is_no_repository_is_still_not_a_repository() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("plain");
    std::fs::create_dir(&root).unwrap();
    let git = failing_git(
        dir.path(),
        "fatal: not a git repository (or any of the parent directories): .git",
    );
    let e = check_worktree_base(&git, &launch(&root)).await.unwrap_err();
    assert!(
        matches!(
            e,
            PreflightError::NotRepository {
                check_failed: None,
                ..
            }
        ),
        "{e}"
    );
    let failure = prepare(&git, &request(&root, dir.path()))
        .await
        .unwrap_err();
    assert_eq!(failure.reason, PreparationFailureReason::InvalidInput);
    assert!(!failure.can_retry);
}

/// Review r1: a system error about another file (git's own config) is a failed check, retryable,
/// never blamed on the project folder.
#[tokio::test]
async fn a_system_error_about_another_file_is_a_failed_check_not_a_folder_problem() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("checkout");
    std::fs::create_dir(&root).unwrap();
    let git = failing_git(
        dir.path(),
        "fatal: unable to access '/home/a/.config/git/config': Permission denied",
    );
    let e = check_worktree_base(&git, &launch(&root)).await.unwrap_err();
    match &e {
        PreflightError::NotRepository {
            check_failed: Some(why),
            ..
        } => assert!(why.contains(".config/git/config"), "{why}"),
        other => panic!("expected a failed check, got {other:?}"),
    }
    let failure = prepare(&git, &request(&root, dir.path()))
        .await
        .unwrap_err();
    assert_eq!(failure.reason, PreparationFailureReason::Add);
    assert!(failure.can_retry);
}

/// Review r1: when git cannot start, the folder is read again; a folder gone since the first read
/// is named, one still there leaves git's own error.
#[tokio::test]
async fn a_git_that_cannot_start_reads_the_folder_again() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("checkout");
    std::fs::create_dir(&root).unwrap();
    let git = Git::new(dir.path().join("no-such-git"));
    let e = check_worktree_base(&git, &launch(&root)).await.unwrap_err();
    match &e {
        PreflightError::NotRepository {
            check_failed: Some(why),
            ..
        } => assert!(why.contains("Failed to spawn Git process"), "{why}"),
        other => panic!("expected a failed check, got {other:?}"),
    }
    let _gone = test_hooks::fail_after(&root, libc::EIO, 1);
    let e = check_worktree_base(&git, &launch(&root)).await.unwrap_err();
    assert_eq!(unavailable(&e), FolderProblem::Io, "{e}");
}

#[test]
fn git_messages_and_system_errors_are_classified() {
    let io = |code| classify_io(&std::io::Error::from_raw_os_error(code));
    assert_eq!(io(libc::ENOENT), FolderProblem::Missing);
    assert_eq!(io(libc::ENOTDIR), FolderProblem::Missing);
    assert_eq!(io(libc::EACCES), FolderProblem::PermissionDenied);
    assert_eq!(io(libc::EPERM), FolderProblem::PermissionDenied);
    for code in [
        libc::EIO,
        libc::EINTR,
        libc::ESTALE,
        libc::ENXIO,
        libc::ENODEV,
        libc::ETIMEDOUT,
    ] {
        assert_eq!(io(code), FolderProblem::Io, "errno {code}");
    }
    let git = |stderr: &str| classify_git_failure(stderr).map(|e| e.problem);
    assert_eq!(
        git("fatal: Unable to read current working directory: Input/output error\n"),
        Some(FolderProblem::Io)
    );
    assert_eq!(
        git("fatal: cannot change to '/Volumes/SSD/goat2': No such file or directory"),
        Some(FolderProblem::Missing)
    );
    assert_eq!(
        git("fatal: Unable to read current working directory: Stale NFS file handle"),
        Some(FolderProblem::Io)
    );
    assert_eq!(
        git("fatal: not a git repository (or any of the parent directories): .git"),
        None
    );
    assert_eq!(
        git("fatal: detected dubious ownership in repository at '/x'"),
        None
    );
    let config = "fatal: unable to access '/home/a/.config/git/config': Permission denied";
    assert_eq!(git(config), None, "not about the project folder");
    assert_eq!(
        git_system_error(config).as_deref(),
        Some("unable to access '/home/a/.config/git/config': Permission denied")
    );
    assert_eq!(
        git_system_error("fatal: not a git repository (or any of the parent directories): .git"),
        None
    );
    assert_eq!(
        classify_git_failure(
            "fatal: Unable to read current working directory: Interrupted system call"
        ),
        Some(FolderAccessError {
            problem: FolderProblem::Io,
            detail: "git: Unable to read current working directory: Interrupted system call".into(),
        })
    );
}
