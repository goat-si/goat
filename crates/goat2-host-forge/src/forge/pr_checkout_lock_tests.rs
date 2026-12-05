use super::*;

#[tokio::test]
async fn checkout_does_not_report_ready_for_a_locked_worktree() {
    let root = repo("review_checkout_locked_release");
    let path = root.join("new-worktree");
    git(
        &root,
        &[
            "worktree",
            "add",
            "--lock",
            "-b",
            "created",
            path.to_str().unwrap(),
        ],
    );
    assert!(
        verify_released_worktree(&Git::default(), &root, &path, "created")
            .await
            .is_err()
    );
    git(&root, &["worktree", "unlock", path.to_str().unwrap()]);
    verify_released_worktree(&Git::default(), &root, &path, "created")
        .await
        .unwrap();
}
