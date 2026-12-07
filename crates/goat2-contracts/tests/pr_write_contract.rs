use goat2_contracts::PullRequestCapabilities;
use serde_json::json;

#[test]
fn write_inputs_reuse_read_enums_but_refuse_review_comment_updates() {
    let _: goat2_contracts::PullRequestCommentUpdateKind =
        goat2_contracts::PullRequestCommentUpdateKind::IssueComment;
    let position = goat2_contracts::PullRequestReviewPosition::Context {
        old_line: 1.try_into().unwrap(),
        new_line: 1.try_into().unwrap(),
        side: goat2_contracts::PullRequestDiffSide::Left,
    };
    let input: goat2_contracts::PullRequestReactionInput = serde_json::from_value(
        json!({"projectId":"p","repository":"a/b","number":1,"content":"heart","reacted":true}),
    )
    .unwrap();
    let _: goat2_contracts::PullRequestReactionContent = input.content;
    assert!(matches!(
        position,
        goat2_contracts::PullRequestReviewPosition::Context { .. }
    ));
    let value = json!({"projectId":"p","repository":"a/b","number":1,"commentId":"c","kind":"review","body":"hello"});
    assert!(
        serde_json::from_value::<goat2_contracts::PullRequestCommentUpdateInput>(value.clone())
            .is_err()
    );
    let valid: goat2_contracts::PullRequestCommentUpdateInput = serde_json::from_value(json!({"projectId":"p","repository":"a/b","number":1,"commentId":"c","kind":"issue-comment","body":"hello"})).unwrap();
    assert_eq!(
        serde_json::to_value(valid).unwrap()["kind"],
        "issue-comment"
    );
    let schema = schemars::schema_for!(goat2_contracts::PullRequestCommentUpdateInput);
    assert!(
        !jsonschema::validator_for(&serde_json::to_value(schema).unwrap())
            .unwrap()
            .is_valid(&value)
    );
}

#[test]
fn comment_input_rejects_unknown_fields() {
    let value =
        json!({"projectId":"p", "repository":"a/b", "number":1, "body":"hello", "surprise":true});
    assert!(
        serde_json::from_value::<goat2_contracts::PullRequestCommentInput>(value.clone()).is_err()
    );
}

#[test]
fn base_ref_update_is_optional_non_null_and_roundtrips() {
    let value = json!({"baseRefName":"release"});
    let input: goat2_contracts::PullRequestUpdateWireInput =
        serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(input).unwrap(), value);
    assert!(
        serde_json::from_value::<goat2_contracts::PullRequestUpdateWireInput>(
            json!({"baseRefName":null})
        )
        .is_err()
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

#[test]
fn milestone_nullable_fields_are_required_in_schema_and_serde() {
    let schema = schemars::schema_for!(goat2_contracts::PullRequestMilestoneChangeInput);
    let validator = jsonschema::validator_for(&serde_json::to_value(schema).unwrap()).unwrap();
    for (milestone, valid) in [
        (None, false),
        (Some(json!(null)), true),
        (Some(json!(7)), true),
        (Some(json!(0)), false),
    ] {
        let mut value = json!({"projectId":"p","repository":"a/b","number":1});
        if let Some(milestone) = milestone {
            value["milestone"] = milestone;
        }
        assert_eq!(
            serde_json::from_value::<goat2_contracts::PullRequestMilestoneChangeInput>(
                value.clone()
            )
            .is_ok(),
            valid
        );
        assert_eq!(validator.is_valid(&value), valid);
    }
    let schema = schemars::schema_for!(goat2_contracts::PullRequestMilestoneDetail);
    let validator = jsonschema::validator_for(&serde_json::to_value(schema).unwrap()).unwrap();
    assert!(!validator.is_valid(&json!({})));
    assert!(validator.is_valid(&json!({"current":null})));
    assert!(!validator.is_valid(&json!({"current":null,"unexpected":true})));
}
