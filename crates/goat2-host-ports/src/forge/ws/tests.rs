use super::*;

#[test]
fn disabled_and_missing_credentials_have_distinct_reasons() {
    let disabled = map_forge_error(ForgeHostError::Disabled(
        "forge service is not configured on this host".into(),
    ));
    let credentials = map_forge_error(ForgeHostError::Unavailable(
        "forge credential unavailable".into(),
    ));
    assert_eq!(disabled.reason, "forge_disabled");
    assert_eq!(credentials.reason, "not_available");
}

#[test]
fn partial_checkout_exposes_nonretryable_recovery_steps() {
    let error = map_forge_error(ForgeHostError::Partial {
        message: "Checkout needs attention".into(),
        recovery: vec!["Inspect the created worktree.".into()],
    });
    assert_eq!(error.reason, "partial_checkout");
    assert!(!error.retryable);
    assert!(error.message.contains("Inspect the created worktree."));
    assert_eq!(
        error.details,
        Some(serde_json::json!({"partial":true,"recovery":["Inspect the created worktree."]}))
    );
}

#[test]
fn partial_rerun_is_nonretryable_and_exposes_only_accepted_count() {
    let error = map_forge_error(ForgeHostError::PartialRerunUnknown { accepted_runs: 2 });
    assert_eq!(error.code, AgentSurfaceErrorCode::UnknownOutcome);
    assert!(!error.retryable);
    assert_eq!(error.details, Some(serde_json::json!({"acceptedRuns":2})));
}

#[test]
fn pr_read_frames_are_taken_for_dispatch() {
    for kind in [
        "pull_request_check_log",
        "pull_request_timeline",
        "pull_request_diff",
        "pull_request_linked_threads",
        "pull_request_diff_file_contents",
    ] {
        let mut value = serde_json::json!({"type": kind, "reqId":"r", "clientRequestId":"c", "cwd":"/repo", "pullRequest":{"host":"github.com","repository":"owner/repo","number":1}});
        if kind == "pull_request_check_log" {
            value["checkUrl"] = "https://github.com/owner/repo/actions/runs/1/job/2".into();
        }
        if kind == "pull_request_diff_file_contents" {
            value["changeType"] = "change".into();
            value["oldPath"] = "a".into();
            value["newPath"] = "a".into();
        }
        let frame = serde_json::from_value(value).unwrap();
        assert!(take_read_frame(frame).is_ok(), "{kind}");
    }
}

#[test]
fn base_candidates_are_taken_as_a_scoped_read() {
    let frame = serde_json::from_value(serde_json::json!({"type":"pull_request_base_candidates","reqId":"r","clientRequestId":"c","cwd":"/repo","pullRequest":{"host":"github.com","repository":"owner/repo","number":1},"input":{}})).unwrap();
    let read = take_read_frame(frame).expect("candidate read routed");
    assert_eq!(read.req_id, "r");
    assert_eq!(read.key(), "c");
}

#[test]
fn moved_pull_request_head_is_retryable_failed_precondition() {
    let message = "The pull request head moved while checking out; try again.";
    let error = map_forge_error(ForgeHostError::RetryablePrecondition(message.into()));
    assert_eq!(error.code, AgentSurfaceErrorCode::FailedPrecondition);
    assert_eq!(error.reason, "failed_precondition");
    assert_eq!(error.message, message);
    assert!(error.retryable);
}
