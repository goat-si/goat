use goat2_contracts::{GitPreparePullRequestThreadMode, GitPreparePullRequestThreadResult};

#[test]
fn checkout_result_round_trips_with_a_nullable_worktree() {
    let value = serde_json::json!({
        "pullRequest": {"number": 7, "title": "Fix", "url": "https://example.test/pull/7", "baseBranch": "main", "headBranch": "fix", "state": "open"},
        "branch": "fix", "worktreePath": null, "isOnPullRequestHead": true
    });
    let parsed: GitPreparePullRequestThreadResult = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), value);
    assert_eq!(
        serde_json::to_string(&GitPreparePullRequestThreadMode::Worktree).unwrap(),
        "\"worktree\""
    );
}
