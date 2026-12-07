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
        ("pull_request_assignee_candidates", json!({"query":"a"})),
        ("pull_request_assignee_candidates", json!({})),
        (
            "pull_request_set_assignees",
            json!({"assignees":["alice"], "assigned":false}),
        ),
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

#[test]
fn assignee_capabilities_and_candidates_round_trip() {
    let candidate = json!({"candidates":[{"id":"u1","login":"alice","name":null,"avatarUrl":null,"isAssigned":true}],"truncated":false});
    let value = json!({"pullRequestAssigneeCandidates":candidate});
    let parsed: goat2_contracts::CommandValue = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), value);

    let caps = json!({"diff":true,"comment":true,"actions":[],"mergeMethods":[],"search":true,"review":{"inlineComment":true,"reply":true,"resolve":true,"verdicts":[]},"reviewers":{"request":true,"listCandidates":true},"assignees":false});
    let parsed: goat2_contracts::PullRequestCapabilities =
        serde_json::from_value(caps.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), caps);
    let viewer = json!({"actions":[],"comment":true,"resolve":true,"verdicts":[],"requestReviewers":true,"assignees":true});
    let parsed: goat2_contracts::PullRequestViewerPermissions =
        serde_json::from_value(viewer.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), viewer);
}

#[test]
fn assignee_frames_reject_null_and_unknown_input_fields() {
    for (kind, input) in [
        ("pull_request_assignee_candidates", json!({"query":null})),
        ("pull_request_assignee_candidates", json!({"unknown":true})),
        (
            "pull_request_set_assignees",
            json!({"assignees":["alice"],"assigned":true,"unknown":true}),
        ),
        ("pull_request_set_assignees", json!({"assignees":["alice"]})),
    ] {
        let frame = json!({"type":kind,"reqId":"r","clientRequestId":"c","cwd":"/repo","pullRequest":{"host":"github.com","repository":"org/repo","number":1},"input":input});
        assert!(
            serde_json::from_value::<ClientFrame>(frame).is_err(),
            "{kind}"
        );
    }
}

#[test]
fn milestone_frames_and_results_enforce_nullable_contract() {
    let base = json!({"reqId":"r","clientRequestId":"c","cwd":"/repo","pullRequest":{"host":"github.com","repository":"org/repo","number":1}});
    for (kind, input) in [
        ("pull_request_milestone_candidates", json!({})),
        (
            "pull_request_milestone_candidates",
            json!({"query":"later"}),
        ),
        ("pull_request_set_milestone", json!({"milestone":null})),
        ("pull_request_set_milestone", json!({"milestone":7})),
    ] {
        let mut frame = base.clone();
        frame["type"] = json!(kind);
        frame["input"] = input;
        let parsed: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
    }
    for (kind, input) in [
        ("pull_request_milestone_candidates", json!({"unknown":true})),
        ("pull_request_milestone_candidates", json!({"query":null})),
        ("pull_request_set_milestone", json!({})),
        (
            "pull_request_set_milestone",
            json!({"milestone":null,"unknown":true}),
        ),
    ] {
        let mut frame = base.clone();
        frame["type"] = json!(kind);
        frame["input"] = input;
        assert!(serde_json::from_value::<ClientFrame>(frame).is_err());
    }
    let result = json!({"pullRequestMilestoneCandidates":{"candidates":[{"number":7,"title":"Release","description":null,"dueOn":null,"isCurrent":true}],"truncated":false}});
    let parsed: goat2_contracts::CommandValue = serde_json::from_value(result.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), result);
    for candidate in [
        json!({"number":7,"title":"Release","dueOn":null,"isCurrent":true}),
        json!({"number":0,"title":"Release","description":null,"dueOn":null,"isCurrent":true}),
        json!({"number":7,"title":"Release","description":null,"dueOn":null,"isCurrent":true,"extra":true}),
    ] {
        assert!(
            serde_json::from_value::<goat2_contracts::PullRequestMilestoneCandidateList>(
                json!({"candidates":[candidate],"truncated":false})
            )
            .is_err()
        );
    }
    for value in [json!({}), json!({"current":null,"extra":true})] {
        assert!(
            serde_json::from_value::<goat2_contracts::PullRequestMilestoneDetail>(value).is_err()
        );
    }
    let detail = json!({"current":null});
    let parsed: goat2_contracts::PullRequestMilestoneDetail =
        serde_json::from_value(detail.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), detail);
}
