use goat2_contracts::PullRequestCapabilities;
use serde_json::json;

#[test]
fn comment_input_rejects_unknown_fields() {
    let value =
        json!({"projectId":"p", "repository":"a/b", "number":1, "body":"hello", "surprise":true});
    assert!(
        serde_json::from_value::<goat2_contracts::PullRequestCommentInput>(value.clone()).is_err()
    );
}

#[test]
fn comment_optional_host_rejects_null() {
    let value =
        json!({"projectId":"p", "host":null, "repository":"a/b", "number":1, "body":"hello"});
    assert!(
        serde_json::from_value::<goat2_contracts::PullRequestCommentInput>(value.clone()).is_err()
    );
    let schema = schemars::schema_for!(goat2_contracts::PullRequestCommentInput);
    let validator = jsonschema::validator_for(&serde_json::to_value(schema).unwrap()).unwrap();
    assert!(!validator.is_valid(&value));
}

#[test]
fn action_reply_with_summary_only_accepts_true() {
    let value = json!({"projectId":"p", "repository":"a/b", "number":1, "action":"merge", "replyWithSummary":false});
    assert!(
        serde_json::from_value::<goat2_contracts::PullRequestActionInput>(value.clone()).is_err()
    );
    let schema = schemars::schema_for!(goat2_contracts::PullRequestActionInput);
    let validator = jsonschema::validator_for(&serde_json::to_value(schema).unwrap()).unwrap();
    assert!(!validator.is_valid(&value));
}

#[test]
fn reviewer_candidate_requires_nullable_actor_fields() {
    let value = json!({"candidates":[{"id":"a", "kind":"user", "isRequested":false, "login":"a"}], "truncated":false});
    assert!(
        serde_json::from_value::<goat2_contracts::PullRequestReviewerCandidateList>(value.clone())
            .is_err()
    );
    let schema = schemars::schema_for!(goat2_contracts::PullRequestReviewerCandidateList);
    let validator = jsonschema::validator_for(&serde_json::to_value(schema).unwrap()).unwrap();
    assert!(!validator.is_valid(&value));
}

#[test]
fn capabilities_preserve_v1_permissions_and_optional_fields() {
    let value = json!({
        "diff": true, "comment": true, "actions": ["merge"],
        "mergeMethods": ["squash"], "search": false,
        "review": {"inlineComment": true, "reply": true, "resolve": false, "verdicts": ["approve"]},
        "reviewers": {"request": true, "listCandidates": true}, "labels": true
    });
    let parsed: PullRequestCapabilities = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), value);
}
