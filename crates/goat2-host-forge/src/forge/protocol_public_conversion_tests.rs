//! Wire validation and public conversion tests for the forge protocol DTOs.

use super::*;

fn detail_fixture() -> (Value, PullRequestRef) {
    let detail: Value = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/pull_request_detail/full.json"
    ))
    .unwrap();
    let request = PullRequestRef {
        cwd: "/repo".into(),
        host: "github.com".into(),
        repository: "goat-si/goat".into(),
        number: 7712u32.try_into().unwrap(),
    };
    (detail, request)
}

#[test]
fn required_contexts_are_validated_and_preserved() {
    let (mut detail, request) = detail_fixture();
    detail["requiredContexts"] = serde_json::json!(["build", "lint"]);
    let value: goat2_contracts::PullRequestDetail =
        validate_detail(detail.clone(), &request).unwrap().into();
    assert_eq!(serde_json::to_value(value).unwrap(), detail);
    for bad in [
        serde_json::json!(null),
        serde_json::json!([""]),
        serde_json::json!([42]),
        serde_json::json!(vec!["x"; 101]),
    ] {
        detail["requiredContexts"] = bad;
        assert!(validate_detail(detail.clone(), &request).is_err());
    }
}

#[test]
fn detail_milestone_distinguishes_missing_from_cleared() {
    let (detail, request) = detail_fixture();
    for milestone in [
        serde_json::json!({"current":null}),
        serde_json::json!({"current":{"number":1,"title":"v1","description":null,"dueOn":null}}),
    ] {
        let mut input = detail.clone();
        input["milestone"] = milestone;
        let public: goat2_contracts::PullRequestDetail =
            validate_detail(input.clone(), &request).unwrap().into();
        assert_eq!(serde_json::to_value(public).unwrap(), input);
    }
    for invalid in [
        serde_json::json!(null),
        serde_json::json!({}),
        serde_json::json!({"current":null,"extra":1}),
    ] {
        let mut input = detail.clone();
        input["milestone"] = invalid;
        assert!(validate_detail(input, &request).is_err());
    }
}

#[test]
fn required_policy_is_closed_bounded_and_preserved() {
    let (mut detail, request) = detail_fixture();
    let value: goat2_contracts::PullRequestDetail =
        validate_detail(detail.clone(), &request).unwrap().into();
    assert_eq!(serde_json::to_value(value).unwrap(), detail);
    for bad in [
        serde_json::json!(null),
        serde_json::json!({"state":"complete","contexts":[{"name":"ci"}],"checkApps":[]}),
        serde_json::json!({"state":"other","contexts":[],"checkApps":[]}),
        serde_json::json!({"state":"complete","contexts":[],"checkApps":[{"name":"ci","url":null,"appId":0}]}),
    ] {
        detail["requiredPolicy"] = bad;
        assert!(validate_detail(detail.clone(), &request).is_err());
    }
}

#[test]
fn detail_assignees_are_validated_and_preserved_without_changing_legacy_dto() {
    let (detail, request) = detail_fixture();
    for assignees in [
        None,
        Some(serde_json::json!([])),
        Some(serde_json::json!([
            {"login":"octo", "name":null, "avatarUrl":null, "isBot":true}
        ])),
    ] {
        let mut input = detail.clone();
        if let Some(assignees) = &assignees {
            input["assignees"] = assignees.clone();
        }
        let envelope = validate_detail(input.clone(), &request).unwrap();
        assert_eq!(serde_json::to_value(&envelope).unwrap(), input);
        let public: goat2_contracts::PullRequestDetail = envelope.into();
        assert_eq!(serde_json::to_value(public).unwrap(), input);
    }
    for invalid in [
        serde_json::json!(null),
        serde_json::json!([{}]),
        serde_json::json!("octo"),
    ] {
        let mut input = detail.clone();
        input["assignees"] = invalid;
        assert!(matches!(
            validate_detail(input, &request),
            Err(ForgeError::Transport)
        ));
    }
    let mut unknown = detail;
    unknown["unexpected"] = serde_json::json!(true);
    assert!(matches!(
        validate_detail(unknown, &request),
        Err(ForgeError::Transport)
    ));
}

#[test]
fn maintainer_edits_are_validated_on_detail() {
    let (mut detail, request) = detail_fixture();
    detail["maintainerCanModify"] = serde_json::json!(false);
    detail["canEditMaintainerEdits"] = serde_json::json!(true);
    assert!(validate_detail(detail.clone(), &request).is_ok());
    detail["canEditMaintainerEdits"] = serde_json::json!(null);
    assert!(validate_detail(detail, &request).is_err());
}

#[test]
fn merge_state_survives_detail_wire() {
    let (mut detail, request) = detail_fixture();
    detail["mergeStateStatus"] = serde_json::json!("FUTURE_STATE");
    detail["behindBy"] = serde_json::json!(3);
    let private = validate_detail(detail.clone(), &request).unwrap();
    let public: goat2_contracts::PullRequestDetail = private.into();
    // A state GitHub adds later is never shown as mergeable: it reaches the panel as UNKNOWN.
    detail["mergeStateStatus"] = serde_json::json!("UNKNOWN");
    assert_eq!(serde_json::to_value(public).unwrap(), detail);
    detail["mergeStateStatus"] = serde_json::json!("blocked");
    let private = validate_detail(detail.clone(), &request).unwrap();
    assert_eq!(
        private.detail.merge_state_status,
        Some(MergeStateStatus::Blocked)
    );
    for invalid in [
        serde_json::json!(null),
        serde_json::json!(-1),
        serde_json::json!(4294967296u64),
    ] {
        detail["behindBy"] = invalid;
        assert!(validate_detail(detail.clone(), &request).is_err());
    }
    detail.as_object_mut().unwrap().remove("behindBy");
    detail["mergeStateStatus"] = Value::Null;
    assert!(validate_detail(detail, &request).is_err());
}

#[test]
fn closing_issues_are_bounded_and_validate_their_fields() {
    let (mut detail, request) = detail_fixture();
    assert!(validate_detail(detail.clone(), &request).is_ok());
    detail["closingIssues"] = serde_json::json!({"totalCount": 12, "issues": [{"number": 5, "title": "Fix", "state": "closed", "url": "https://github.com/other/repo/issues/5", "repository": "other/repo"}]});
    let result = validate_detail(detail.clone(), &request).unwrap();
    assert_eq!(
        result.detail.closing_issues.unwrap().issues[0].repository,
        "other/repo"
    );
    for bad in [
        serde_json::json!(null),
        serde_json::json!({"totalCount": 0, "issues": [{"number": 0}]}),
        serde_json::json!({"totalCount": 1, "issues": [{"number": 1, "title":"x", "state":"unknown", "url":"x", "repository":"a/b"}]}),
        serde_json::json!({"totalCount": 0, "issues": [], "extra":true}),
    ] {
        detail["closingIssues"] = bad;
        assert!(validate_detail(detail.clone(), &request).is_err());
    }
}

#[test]
fn activity_author_bot_type_survives_wire_validation() {
    let activity = validate_activity(serde_json::json!({
        "comments": [{"id":"IC_fixture", "kind":"issue-comment",
            "author":{"login":"automation", "name":null, "avatarUrl":null, "isBot":true},
            "body":"automated review", "createdAt":"2026-01-01T00:00:00Z",
            "editedAt":null, "url":null, "path":null, "reviewState":null}],
        "commentsTruncated":false, "reviewThreadsTruncated":false,
        "viewer":"agent", "checkRuns":[]
    }))
    .unwrap();
    assert_eq!(
        activity.comments[0].author.as_ref().unwrap().is_bot,
        Some(true)
    );
}

#[test]
fn provider_scope_diagnostics_are_bounded_and_pass_through() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/forge_provider_status/full.json"
    ))
    .unwrap();
    let validated = validate_providers(serde_json::json!([fixture.clone()])).unwrap();
    let public: goat2_contracts::ForgeProviderStatus = validated.into_iter().next().unwrap().into();
    assert_eq!(serde_json::to_value(public).unwrap(), fixture);
    for bad in [
        serde_json::json!({"kind":"fine-grained","missingScopes":["repo"]}),
        serde_json::json!({"kind":"classic","missingScopes":["repo","repo"]}),
        serde_json::json!({"kind":"classic","missingScopes":["untrusted"]}),
        serde_json::json!({"kind":"classic","extra":"secret"}),
    ] {
        let mut invalid = fixture.clone();
        invalid["tokenDiagnostics"] = bad;
        assert!(validate_providers(serde_json::json!([invalid])).is_err());
    }
}
