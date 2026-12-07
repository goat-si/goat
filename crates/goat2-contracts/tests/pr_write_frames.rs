use goat2_contracts::ClientFrame;
use serde_json::json;

#[test]
fn pr_write_and_candidate_frames_round_trip_and_refuse_unknown_fields() {
    let inputs = [
        ("pull_request_run_action", json!({"action":"close"})),
        ("pull_request_update", json!({"title":"new"})),
        ("pull_request_comment", json!({"body":"hello"})),
        (
            "pull_request_update_comment",
            json!({"commentId":"c", "kind":"issue-comment", "body":"hello"}),
        ),
        (
            "pull_request_submit_review",
            json!({"verdict":"comment", "body":"hello", "comments":[]}),
        ),
        (
            "pull_request_reply_thread",
            json!({"threadId":"t", "body":"hello"}),
        ),
        (
            "pull_request_set_thread_resolution",
            json!({"threadId":"t", "resolved":true}),
        ),
        (
            "pull_request_set_reaction",
            json!({"content":"thumbs-up", "reacted":true}),
        ),
        (
            "pull_request_request_reviewers",
            json!({"reviewers":[], "requested":true}),
        ),
        (
            "pull_request_set_labels",
            json!({"labels":[], "applied":true}),
        ),
        ("pull_request_reviewer_candidates", json!({"query":"a"})),
        ("pull_request_label_candidates", json!({})),
        ("pull_request_base_candidates", json!({})),
    ];
    for (kind, input) in inputs {
        let frame = json!({"type":kind, "reqId":"r", "clientRequestId":"c", "cwd":"/repo", "pullRequest":{"host":"github.com", "repository":"org/repo", "number":1}, "input":input});
        let parsed: ClientFrame =
            serde_json::from_value(frame.clone()).unwrap_or_else(|e| panic!("{kind}: {e}"));
        assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
        let mut invalid = frame;
        invalid["unexpected"] = json!(true);
        assert!(
            serde_json::from_value::<ClientFrame>(invalid).is_err(),
            "{kind}"
        );
    }
}

#[test]
fn pr_capabilities_frame_carries_expected_account() {
    let frame = json!({"type":"pull_request_capabilities", "reqId":"r", "clientRequestId":"c", "cwd":"/repo", "pullRequest":{"host":"github.com", "repository":"org/repo", "number":1}, "expectedAccountId":"account"});
    let parsed: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
}
