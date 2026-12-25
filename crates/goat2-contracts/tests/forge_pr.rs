use goat2_contracts::{
    PullRequestActivity, PullRequestDiffArgs, PullRequestDiffResult, PullRequestReaction,
};
use serde_json::json;

#[test]
fn list_server_filtered_fields_are_closed_and_unique() {
    let base: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/pull_request_list_result/full.json")).unwrap();
    let schema = goat2_contracts::codegen::schema_value::<goat2_contracts::PullRequestListResult>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(serde_json::from_value::<goat2_contracts::PullRequestListResult>(base.clone()).is_ok());
    assert!(validator.is_valid(&base));
    for fields in [
        json!(null),
        json!([]),
        json!(["labels", "labels"]),
        json!(["unknown"]),
    ] {
        let mut value = base.clone();
        value["serverFilteredFields"] = fields;
        assert!(
            serde_json::from_value::<goat2_contracts::PullRequestListResult>(value.clone())
                .is_err()
        );
        assert!(!validator.is_valid(&value));
    }
}

#[test]
fn detail_assignees_are_additive_and_round_trip() {
    let mut value: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/pull_request_detail/full.json")).unwrap();
    value["assignees"] = value["reviewers"].clone();
    let detail: goat2_contracts::PullRequestDetail = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(detail).unwrap(), value);
    value.as_object_mut().unwrap().remove("assignees");
    let detail: goat2_contracts::PullRequestDetail = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(detail).unwrap(), value);
}

#[test]
fn summary_label_requires_nullable_valid_color() {
    use goat2_contracts::PullRequestSummaryLabel;
    let schema = goat2_contracts::codegen::schema_value::<PullRequestSummaryLabel>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for value in [
        json!({"name":"release", "color":null}),
        json!({"name":"bug", "color":"aabbcc"}),
    ] {
        assert!(validator.is_valid(&value), "{value}");
        assert!(serde_json::from_value::<PullRequestSummaryLabel>(value).is_ok());
    }
    assert!(!validator.is_valid(&json!({"name":"release"})));
    assert!(!validator.is_valid(&json!({"name":"bug", "color":"bad"})));
    assert!(serde_json::from_value::<PullRequestSummaryLabel>(json!({"name":"release"})).is_err());
}

#[test]
fn merge_queue_removal_roundtrip() {
    let value = json!({"summary":{"host":"github.com","repository":"a/b","number":1,"url":"https://github.com/a/b/pull/1","state":"open","title":"x","headBranch":"x","baseBranch":"main","isDraft":false,"updatedAt":null,"syncedAt":"now"},"mergeQueueRemoval":{"id":"event-1","removedAt":"2026-01-01T00:00:00Z","reason":"failed"}});
    let detail: goat2_contracts::PullRequestDetail = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(detail).unwrap(), value);
}

#[test]
fn maintainer_edit_fields_roundtrip_and_reject_null() {
    let mut value: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/pull_request_detail/full.json")).unwrap();
    value["maintainerCanModify"] = json!(false);
    value["canEditMaintainerEdits"] = json!(true);
    let detail: goat2_contracts::PullRequestDetail = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(detail).unwrap(), value);
    value["canEditMaintainerEdits"] = json!(null);
    assert!(serde_json::from_value::<goat2_contracts::PullRequestDetail>(value).is_err());
}

#[test]
fn activity_roundtrip_and_reject_empty_comment_id() {
    let value = json!({"comments":[{"id":"c1","kind":"review","author":null,"body":"ok","createdAt":"2026-12-04T00:00:00Z","url":null,"path":null,"reviewState":"APPROVED"}],"commentCount":1,"commentsTruncated":false,"reviewThreads":[],"commits":[]});
    let parsed: PullRequestActivity = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), value);
    let mut invalid = value;
    invalid["comments"][0]["id"] = json!("");
    assert!(serde_json::from_value::<PullRequestActivity>(invalid).is_err());
    let mut invalid_actor = value_with_actor();
    invalid_actor["comments"][0]["author"] = json!({"login":""});
    assert!(serde_json::from_value::<PullRequestActivity>(invalid_actor).is_err());
}

fn value_with_actor() -> serde_json::Value {
    json!({"comments":[{"id":"c1","kind":"review","author":{"login":"alice","name":null,"avatarUrl":null},"body":"ok","createdAt":"date","url":null,"path":null,"reviewState":null}],"commentCount":1,"commentsTruncated":false,"reviewThreads":[],"commits":[]})
}

#[test]
fn diff_args_reject_oversize_path() {
    let valid = json!({"reference":{"host":"github.com","repository":"owner/repo","number":1},"path":"file"});
    let parsed: PullRequestDiffArgs = serde_json::from_value(valid.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), valid);
    let mut invalid = valid.clone();
    invalid["path"] = json!("x".repeat(4097));
    assert!(serde_json::from_value::<PullRequestDiffArgs>(invalid).is_err());
    let mut invalid_cursor = valid;
    invalid_cursor["cursor"] = json!("");
    assert!(serde_json::from_value::<PullRequestDiffArgs>(invalid_cursor).is_err());
    let schema = goat2_contracts::codegen::schema_value::<PullRequestDiffResult>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(!validator.is_valid(&json!({"patch":"","truncated":false,"nextCursor":""})));
    assert!(
        serde_json::from_value::<PullRequestDiffResult>(
            json!({"patch":"","truncated":false,"nextCursor":""})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<PullRequestReaction>(
            json!({"content":"heart","count":1,"actors":[""],"viewerHasReacted":false})
        )
        .is_err()
    );
}

#[test]
fn linked_threads_reject_empty_ids() {
    assert!(
        serde_json::from_value::<goat2_contracts::PullRequestLinkedThreads>(
            json!({"threads":[{"id":"","projectId":"p","title":"Thread","archivedAt":null}]})
        )
        .is_err()
    );
}
#[test]
fn linked_threads_carry_thread_metadata() {
    let value = serde_json::json!({"threads":[{"id":"t1","projectId":"p1","title":"Thread","archivedAt":null,"settled":false}]});
    let result: goat2_contracts::PullRequestLinkedThreads =
        serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(result).unwrap(), value);
}

#[test]
fn linked_thread_allows_null_project_id_but_requires_the_field() {
    let value =
        json!({"threads":[{"id":"t1","projectId":null,"title":"Thread","archivedAt":null}]});
    let parsed: goat2_contracts::PullRequestLinkedThreads =
        serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), value);
    let missing = json!({"threads":[{"id":"t1","title":"Thread","archivedAt":null}]});
    assert!(serde_json::from_value::<goat2_contracts::PullRequestLinkedThreads>(missing).is_err());
}

#[test]
fn workflow_dispatch_fields_are_optional_and_roundtrip() {
    use goat2_contracts::{PullRequestActionWireInput, PullRequestWorkflowRuns};
    let old: PullRequestWorkflowRuns =
        serde_json::from_value(json!({"runs":[],"jobs":[],"truncated":false})).unwrap();
    assert_eq!(
        serde_json::to_value(old).unwrap(),
        json!({"runs":[],"jobs":[],"truncated":false})
    );
    let value: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/workflow_dispatch/response.json")).unwrap();
    let parsed: PullRequestWorkflowRuns = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), value);
    let action: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/workflow_dispatch/action.json")).unwrap();
    let parsed: PullRequestActionWireInput = serde_json::from_value(action.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), action);
    let mut frame = json!({"type":"pull_request_workflow_runs","reqId":"r","clientRequestId":"c","cwd":"/repo","pullRequest":{"host":"github.com","repository":"owner/repo","number":1}});
    let older: goat2_contracts::ClientFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(older).unwrap(), frame);
    frame["includeWorkflows"] = json!(true);
    let opt_in: goat2_contracts::ClientFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(opt_in).unwrap(), frame);
    frame["runId"] = json!(1);
    assert!(serde_json::from_value::<goat2_contracts::ClientFrame>(frame).is_err());
}

#[test]
fn issue_detail_and_read_frame_roundtrip() {
    let value: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/issue_detail/full.json")).unwrap();
    let parsed: goat2_contracts::IssueDetail = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), value);
    let request: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/client_frame/issue_get.json")).unwrap();
    let frame: goat2_contracts::ClientFrame = serde_json::from_value(request.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), request);
}

#[test]
fn issue_search_accepts_literal_punctuation_but_rejects_control_characters() {
    let mut request: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/client_frame/issue_search.json")).unwrap();
    request["input"]["query"] = "C++ repo:other/repo".into();
    request["input"]["labels"] = serde_json::json!(["needs \"review\""]);
    assert!(serde_json::from_value::<goat2_contracts::ClientFrame>(request.clone()).is_ok());
    request["input"]["query"] = "bad\nquery".into();
    assert!(serde_json::from_value::<goat2_contracts::ClientFrame>(request).is_err());
}

#[test]
fn issue_recheck_search_rejects_unsafe_or_combined_qualifiers() {
    let mut frame: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/client_frame/issue_search.json")).unwrap();
    frame["input"] = serde_json::json!({"state":"open","query":"","labels":[],"assignedToMe":false,"page":1,"createdSince":"2026-12-08T12:00:00Z","expectedAccountId":"viewer-1","expectedHost":"github.com","expectedRepository":"owner/repo"});
    assert!(serde_json::from_value::<goat2_contracts::ClientFrame>(frame.clone()).is_ok());
    frame["input"]["createdSince"] = "2026-12-08T12:00:00Z repo:evil/repo".into();
    assert!(serde_json::from_value::<goat2_contracts::ClientFrame>(frame.clone()).is_err());
    frame["input"]["createdSince"] = "2026-12-08T12:00:00Z".into();
    frame["input"]["query"] = "qualifier".into();
    assert!(serde_json::from_value::<goat2_contracts::ClientFrame>(frame).is_err());
}

fn pr_frame(kind: &str, extra: serde_json::Value) -> serde_json::Value {
    let mut frame = json!({"type":kind,"reqId":"r","clientRequestId":"c","cwd":"/repo","pullRequest":{"host":"github.com","repository":"owner/repo","number":1}});
    for (key, value) in extra.as_object().unwrap() {
        frame[key] = value.clone();
    }
    frame
}

fn assert_frames(kind: &str, good: &[serde_json::Value], bad: &[serde_json::Value]) {
    for extra in good {
        let frame = pr_frame(kind, extra.clone());
        let parsed: goat2_contracts::ClientFrame =
            serde_json::from_value(frame.clone()).unwrap_or_else(|e| panic!("{extra}: {e}"));
        assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
    }
    for extra in bad {
        let frame = pr_frame(kind, extra.clone());
        assert!(
            serde_json::from_value::<goat2_contracts::ClientFrame>(frame).is_err(),
            "{extra}"
        );
    }
}

#[test]
fn diff_batch_options_are_closed_and_exclusive() {
    let many: Vec<String> = (0..21).map(|n| format!("f{n}")).collect();
    assert_frames(
        "pull_request_diff",
        &[
            json!({}),
            json!({"patchesDeferred": true}),
            json!({"patchesDeferred": true, "cursor": "next"}),
            json!({"cursor": "page", "paths": ["a", "b c"]}),
        ],
        &[
            json!({"patchesDeferred": null}),
            json!({"patchesDeferred": true, "mergeProof": true}),
            json!({"patchesDeferred": true, "path": "a"}),
            json!({"patchesDeferred": true, "commit": "abc1234"}),
            json!({"patchesDeferred": true, "cursor": "page", "paths": ["a"]}),
            json!({"paths": ["a"]}),
            json!({"cursor": "page", "paths": []}),
            json!({"cursor": "page", "paths": ["a", "a"]}),
            json!({"cursor": "page", "paths": [""]}),
            json!({"cursor": "page", "paths": many}),
            json!({"cursor": "page", "paths": ["a"], "mergeProof": true}),
        ],
    );
}

#[test]
fn artifact_queries_are_closed_and_exclusive() {
    assert_frames(
        "pull_request_workflow_runs",
        &[
            json!({}),
            json!({"artifacts": {}}),
            json!({"artifacts": {"artifactId": 7}}),
            json!({"artifacts": {"artifactId": 7, "entry": "logs/out.txt"}}),
        ],
        &[
            json!({"artifacts": null}),
            json!({"artifacts": {"artifactId": 0}}),
            json!({"artifacts": {"entry": "logs/out.txt"}}),
            json!({"artifacts": {"artifactId": 7, "entry": ""}}),
            json!({"artifacts": {"unknown": 1}}),
            json!({"artifacts": {}, "runId": 3}),
            json!({"artifacts": {}, "includeWorkflows": true}),
        ],
    );
}
