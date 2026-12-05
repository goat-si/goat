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

#[test]
fn checkout_frame_accepts_a_pull_request_number() {
    let frame = serde_json::json!({"type":"git_prepare_pull_request_thread", "reqId":"r", "clientRequestId":"c", "cwd":"/repo", "reference":7, "mode":"local"});
    let parsed: goat2_contracts::ClientFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
    let mut bad = frame.clone();
    bad["reference"] = " ".into();
    assert!(serde_json::from_value::<goat2_contracts::ClientFrame>(bad).is_err());
    let mut extra = frame;
    extra["extra"] = true.into();
    assert!(serde_json::from_value::<goat2_contracts::ClientFrame>(extra).is_err());
}
