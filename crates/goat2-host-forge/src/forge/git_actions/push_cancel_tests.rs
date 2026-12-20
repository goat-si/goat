//! Tests proving `git_actions::push` preserves `GitActionError::Cancelled` (including on pinned
//! fork URLs) without swallowing cancellation into a generic `GitFailed`.

use super::*;
use crate::worktree::git::CancellationToken;

#[tokio::test]
async fn pinned_push_preserves_cancelled_error_instead_of_swallowing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let cancel = CancellationToken::new();
    cancel.cancel();

    let err = run_push(
        &Git::default(),
        dir.path(),
        &["push", "--", "origin", "HEAD:refs/heads/main"],
        Some(("origin", "https://example.invalid/owner/repo.git")),
        None,
        Some(&cancel),
    )
    .await
    .expect_err("pre-cancelled pinned push must fail");

    assert!(
        matches!(err, GitActionError::Cancelled(_)),
        "expected GitActionError::Cancelled, got {err:?}"
    );
}
