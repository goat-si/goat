//! Deterministic unit tests for the `git_write` domain store.

use super::*;

fn sample_snapshot(has_conflicts: bool) -> GitRepoSnapshot {
    GitRepoSnapshot {
        environment_id: "env-1".into(),
        repo_path: "/repo/goat".into(),
        current_branch: "main".into(),
        has_merge_conflicts: has_conflicts,
        files: vec![
            GitWorkingFile {
                path: "src/lib.rs".into(),
                status: GitFileStatus::Modified,
                staged: true,
                unstaged: true,
                untracked: false,
                conflicted: false,
            },
            GitWorkingFile {
                path: "README.md".into(),
                status: GitFileStatus::Untracked,
                staged: false,
                unstaged: false,
                untracked: true,
                conflicted: false,
            },
        ],
        branches: vec!["main".into(), "feat/existing".into()],
        worktrees: vec![GitWorktreeSummary {
            path: "/repo/goat".into(),
            branch: "main".into(),
            head_sha: "abc1234".into(),
            is_current: true,
        }],
    }
}

#[test]
fn staging_unstaging_and_commit_validation() {
    let mut store = GitWriteStore::new("env-1", "/repo/goat");
    store.apply_snapshot(sample_snapshot(false));

    // Path traversal is rejected.
    assert!(matches!(
        store.select_for_stage(&["../etc/passwd".into()]),
        Err(GitWriteDomainError::InvalidPath { .. })
    ));

    store
        .select_for_stage(&["src/lib.rs".into(), "README.md".into()])
        .expect("select stage");
    let stage_req = store.build_stage_request().expect("stage req");
    assert_eq!(stage_req.method, "git.stage");
    assert!(stage_req.params_json.contains("README.md"));

    // Untracked file cannot be selected for unstage.
    assert!(matches!(
        store.select_for_unstage(&["README.md".into()]),
        Err(GitWriteDomainError::InvalidPath { .. })
    ));
    store
        .select_for_unstage(&["src/lib.rs".into()])
        .expect("select unstage");
    let unstage_req = store.build_unstage_request().expect("unstage req");
    assert_eq!(unstage_req.method, "git.unstage");

    // Empty commit message rejected.
    store.set_commit_draft("   ", "", false);
    assert_eq!(
        store.build_commit_request(),
        Err(GitWriteDomainError::EmptyCommitMessage)
    );

    // Valid commit builds request.
    store.set_commit_draft("feat: add store", "detailed body", false);
    let commit_req = store.build_commit_request().expect("commit req");
    assert_eq!(commit_req.method, "git.commit");
    assert!(
        commit_req
            .params_json
            .contains("feat: add store\\n\\ndetailed body")
    );
}

#[test]
fn commit_rejects_merge_conflicts_and_no_staged_files() {
    let mut store = GitWriteStore::new("env-1", "/repo/goat");
    store.apply_snapshot(sample_snapshot(true));
    store.set_commit_draft("fix: resolve", "", false);
    assert_eq!(
        store.build_commit_request(),
        Err(GitWriteDomainError::MergeConflict)
    );

    // Snapshot without any staged files rejects non-amend commits, allows amend.
    let mut clean = sample_snapshot(false);
    clean.files[0].staged = false;
    store.apply_snapshot(clean);
    assert_eq!(
        store.build_commit_request(),
        Err(GitWriteDomainError::NoStagedFiles)
    );
    store.set_commit_draft("fix: reword", "", true);
    assert!(store.build_commit_request().is_ok());
}

#[test]
fn branch_and_worktree_request_validation() {
    let mut store = GitWriteStore::new("env-1", "/repo/goat");
    store.apply_snapshot(sample_snapshot(false));

    assert!(matches!(
        store.build_create_branch_request("feat/existing", None, true),
        Err(GitWriteDomainError::BranchAlreadyExists { .. })
    ));
    for bad in ["", "-flag", "a..b", "foo.lock", "bad space", "a//b", "x~1"] {
        assert!(
            matches!(
                store.build_create_branch_request(bad, None, false),
                Err(GitWriteDomainError::InvalidBranchName { .. })
            ),
            "expected rejection for {bad:?}"
        );
    }

    let br_req = store
        .build_create_branch_request("feat/new-branch", Some("main"), true)
        .expect("create branch");
    assert_eq!(br_req.method, "git.branch.create");

    let wt_req = store
        .build_create_worktree_request("feat/wt", "/repo/goat-wt", Some("main"))
        .expect("create worktree");
    assert_eq!(wt_req.method, "git.worktree.create");

    assert!(matches!(
        store.build_create_worktree_request("feat/wt", "/repo/../escape", None),
        Err(GitWriteDomainError::WorktreePathInvalid { .. })
    ));

    let sw_req = store
        .build_switch_worktree_request("/repo/goat-wt")
        .expect("switch worktree");
    assert_eq!(sw_req.method, "git.worktree.switch");
}

#[test]
fn destructive_discard_and_stash_require_single_use_matching_token() {
    let mut store = GitWriteStore::new("env-1", "/repo/goat");
    store.apply_snapshot(sample_snapshot(false));

    // Missing confirmation token fails closed.
    assert!(matches!(
        store.build_discard_request(&["src/lib.rs".into()], None, 1_000),
        Err(GitWriteDomainError::ConfirmationRequired { .. })
    ));
    assert!(matches!(
        store.build_stash_request(Some("wip"), true, None, 1_000),
        Err(GitWriteDomainError::ConfirmationRequired { .. })
    ));

    // Mint challenge for discard.
    let challenge = store
        .request_confirmation(
            GitWriteAction::DiscardChanges,
            &["src/lib.rs".into()],
            1_000,
        )
        .expect("issue challenge");

    // Token bound to different path is refused.
    assert_eq!(
        store.build_discard_request(&["README.md".into()], Some(&challenge.token), 1_500),
        Err(GitWriteDomainError::InvalidConfirmationToken)
    );

    // Token bound to wrong action (stash) is refused.
    assert_eq!(
        store.build_stash_request(None, false, Some(&challenge.token), 1_500),
        Err(GitWriteDomainError::InvalidConfirmationToken)
    );

    // Valid token succeeds once and is consumed.
    let discard_req = store
        .build_discard_request(&["src/lib.rs".into()], Some(&challenge.token), 1_500)
        .expect("discard succeeds");
    assert_eq!(discard_req.method, "git.discard");

    // Replay of consumed token fails.
    assert_eq!(
        store.build_discard_request(&["src/lib.rs".into()], Some(&challenge.token), 1_600),
        Err(GitWriteDomainError::InvalidConfirmationToken)
    );

    // Expired token is rejected.
    let stash_challenge = store
        .request_confirmation(GitWriteAction::Stash, &["include_untracked".into()], 10_000)
        .expect("stash challenge");
    assert_eq!(
        store.build_stash_request(
            Some("wip"),
            true,
            Some(&stash_challenge.token),
            10_000 + CONFIRMATION_TTL_MS + 1
        ),
        Err(GitWriteDomainError::ConfirmationExpired)
    );
}

#[test]
fn change_queue_drains_within_budget() {
    let mut store = GitWriteStore::new("env-1", "/repo/goat");
    store.apply_snapshot(sample_snapshot(false));
    store.set_commit_draft("a", "", false);
    store.set_commit_draft("b", "", false);
    assert_eq!(store.pending_changes(), 3);

    let batch1 = store.drain_changes(100);
    assert_eq!(batch1.changes.len(), 1);
    assert!(batch1.has_more);

    let batch2 = store.drain_changes(0);
    assert_eq!(batch2.changes.len(), 2);
    assert!(!batch2.has_more);
    assert_eq!(batch2.revision, store.revision());
}
