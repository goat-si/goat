use goat2_contracts::{ForgeAuthStatus, ForgeDiscoveryStatus, PullRequestCheckStatus};

#[test]
fn future_statuses_survive_json_roundtrip() {
    fn check<T: serde::de::DeserializeOwned + serde::Serialize>(raw: &str) {
        let value = serde_json::Value::String(raw.into());
        let parsed: T = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), value);
    }
    check::<PullRequestCheckStatus>("future-check");
    check::<ForgeAuthStatus>("future-auth");
    check::<ForgeDiscoveryStatus>("future-discovery");
    check::<goat2_contracts::GitBranchStepStatus>("future-branch-step");
    check::<goat2_contracts::GitCommitStepStatus>("future-commit-step");
    check::<goat2_contracts::GitPushStepStatus>("future-push-step");
    check::<goat2_contracts::GitPrStepStatus>("future-pr-step");
}

#[test]
fn optional_fields_reject_null_and_required_nullable_fields_cannot_be_omitted() {
    use goat2_contracts::{PullRequestCheck, codegen};
    let mut value =
        serde_json::json!({"name":"CI", "status":"success", "description":null, "url":null});
    let validator =
        jsonschema::validator_for(&codegen::schema_value::<PullRequestCheck>()).unwrap();
    assert!(validator.is_valid(&value));
    assert!(serde_json::from_value::<PullRequestCheck>(value.clone()).is_ok());
    value["required"] = serde_json::Value::Null;
    assert!(!validator.is_valid(&value));
    assert!(serde_json::from_value::<PullRequestCheck>(value.clone()).is_err());
    value.as_object_mut().unwrap().remove("required");
    value.as_object_mut().unwrap().remove("description");
    assert!(!validator.is_valid(&value));
    assert!(serde_json::from_value::<PullRequestCheck>(value).is_err());
}

#[test]
fn forge_and_git_client_frames_are_closed_and_never_echo_rejected_inputs() {
    use goat2_contracts::{ClientFrame, HostFrame};
    use serde_json::json;

    let schema = serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();

    let valid_frames = vec![
        json!({"type":"git_pull","reqId":"pull","clientRequestId":"pull-key","cwd":"/work/repo","threadId":"t1"}),
        json!({"type":"git_status","reqId":"r1","clientRequestId":"c1","cwd":"/work/repo"}),
        json!({"type":"git_status","reqId":"r2","clientRequestId":"c2","cwd":"/work/repo","threadId":"t1","includePr":true}),
        json!({"type":"git_status","reqId":"templates","clientRequestId":"templates","cwd":"/work/repo","prTemplatesBase":"main"}),
        json!({"type":"git_status","reqId":"both","clientRequestId":"both","cwd":"/work/repo","prTemplatesBase":"main","prTemplatesTargetParent":true,"includeRepositoryParent":true}),
        json!({"type":"git_run_action","reqId":"r3","clientRequestId":"c3","cwd":"/work/repo","action":"commit_push_pr","commitMessage":"feat: test","threadId":"t1"}),
        json!({"type":"git_run_action","reqId":"r3b","clientRequestId":"c3b","cwd":"/work/repo","action":"create_pr","prTemplatePath":".github/PULL_REQUEST_TEMPLATE/bug.md"}),
        json!({"type":"forge_providers","reqId":"r4","clientRequestId":"c4"}),
        json!({"type":"pull_request_get","reqId":"r5","clientRequestId":"c5","cwd":"/work/repo","pullRequest":{"host":"github.com","repository":"owner/repo","number":42},"includeDetail":true}),
        json!({"type":"thread_pull_request","reqId":"r6","clientRequestId":"c6","threadId":"t1","refresh":false}),
        json!({"type":"subscribe_pull_request","subId":"s1","cwd":"/work/repo","pullRequest":{"host":"github.com","repository":"owner/repo","number":42}}),
    ];

    for mut frame in valid_frames {
        assert!(validator.is_valid(&frame), "schema rejected {frame}");
        let parsed: ClientFrame = serde_json::from_value(frame.clone()).expect("serde");
        assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
        frame["secretKey"] = json!("secret_value_sentinel");
        let err = serde_json::from_value::<ClientFrame>(frame.clone())
            .unwrap_err()
            .to_string();
        assert_eq!(err, "invalid client frame");
        assert!(!validator.is_valid(&frame), "schema accepted extra field");
    }

    // Invalid payloads must fail closed without echoing input.
    for bad in [
        json!({"type":"git_status","reqId":"r","clientRequestId":"c","cwd":"/w","prTemplatesBase":"main","prTemplatesTargetParent":null}),
        json!({"type":"git_run_action","reqId":"r","clientRequestId":"c","cwd":"/w","action":"commit","commitMessage":"   "}),
        json!({"type":"git_run_action","reqId":"r","clientRequestId":"c","cwd":"/w","action":"commit","filePaths":[]}),
        json!({"type":"git_run_action","reqId":"r","clientRequestId":"c","cwd":"/w","action":"create_pr","prTemplatePath":"../../secret"}),
        json!({"type":"git_run_action","reqId":"r","clientRequestId":"c","cwd":"/w","action":"create_pr","prTemplatePath":"/etc/passwd"}),
        json!({"type":"git_run_action","reqId":"r","clientRequestId":"c","cwd":"/w","action":"create_pr","prTemplatePath":"C:\\secret"}),
        json!({"type":"pull_request_get","reqId":"r","clientRequestId":"c","cwd":"/w","pullRequest":{"host":"github.com","repository":"noslash","number":1}}),
        json!({"type":"pull_request_get","reqId":"r","clientRequestId":"c","cwd":"/w","pullRequest":{"host":"github.com","repository":"owner/repo","number":0}}),
        json!({"type":"subscribe_pull_request","subId":"s","cwd":"/w","pullRequest":{"host":"user@github.com","repository":"owner/repo","number":1}}),
    ] {
        let err = serde_json::from_value::<ClientFrame>(bad.clone())
            .unwrap_err()
            .to_string();
        assert_eq!(err, "invalid client frame", "{bad}");
    }

    for path in ["../../secret", "/etc/passwd", "C:\\secret"] {
        let bad = json!({"type":"git_run_action","reqId":"r","clientRequestId":"c","cwd":"/w","action":"create_pr","prTemplatePath":path});
        assert!(
            !validator.is_valid(&bad),
            "schema accepted unsafe template path: {path}"
        );
    }

    // HostFrame::PullRequestChanged roundtrips cleanly.
    let host_frame = json!({
        "type": "pull_request_changed",
        "subId": "s1",
        "detail": {
            "summary": {
                "host": "github.com",
                "repository": "owner/repo",
                "number": 42,
                "url": "https://github.com/owner/repo/pull/42",
                "state": "open",
                "title": "Add forge wiring",
                "headBranch": "feat/forge",
                "baseBranch": "main",
                "isDraft": false,
                "updatedAt": null,
                "syncedAt": "2026-12-01T08:00:00Z"
            }
        }
    });
    let parsed: HostFrame = serde_json::from_value(host_frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), host_frame);

    // PullRequestRef rejects unknown fields in both serde and schema.
    let pr_ref_schema = jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<
        goat2_contracts::PullRequestRef,
    >())
    .unwrap();
    let bad_pr_ref = json!({"host":"github.com","repository":"owner/repo","number":1,"extra":true});
    assert!(!pr_ref_schema.is_valid(&bad_pr_ref));
    assert!(serde_json::from_value::<goat2_contracts::PullRequestRef>(bad_pr_ref).is_err());

    // HostFrame::HostStatus omits `forge` when false and emits `forge: true` when true.
    let mut base_status: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    let status_off: HostFrame = serde_json::from_value(base_status.clone()).unwrap();
    assert!(
        serde_json::to_value(&status_off)
            .unwrap()
            .get("forge")
            .is_none()
    );
    base_status["forge"] = json!(true);
    let status_on: HostFrame = serde_json::from_value(base_status).unwrap();
    assert_eq!(
        serde_json::to_value(&status_on).unwrap()["forge"],
        json!(true)
    );
}
#[test]
fn pr_read_frames_accept_valid_and_reject_invalid_references() {
    for kind in [
        "pull_request_timeline",
        "pull_request_diff",
        "pull_request_linked_threads",
    ] {
        let frame = serde_json::json!({"type":kind,"reqId":"r","clientRequestId":"c","cwd":"/repo","pullRequest":{"host":"github.com","repository":"owner/repo","number":1}});
        let parsed: goat2_contracts::ClientFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
        let mut invalid = frame;
        invalid["pullRequest"]["repository"] = "invalid".into();
        assert!(serde_json::from_value::<goat2_contracts::ClientFrame>(invalid).is_err());
    }
}

#[test]
fn pull_request_list_refresh_roundtrips() {
    let frame = serde_json::json!({"type":"pull_request_list","reqId":"r","clientRequestId":"c","cwd":"/repo","state":"open","involvement":"all","limit":10,"refresh":true});
    let parsed: goat2_contracts::ClientFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
}

#[test]
fn pr_read_schema_rejects_empty_diff_arguments() {
    let validator = jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<
        goat2_contracts::ClientFrame,
    >())
    .unwrap();
    for frame in [
        serde_json::json!({"type":"pull_request_diff","reqId":"r","clientRequestId":"c","cwd":"/repo","pullRequest":{"host":"github.com","repository":"a/b","number":1},"cursor":""}),
        serde_json::json!({"type":"pull_request_diff_file_contents","reqId":"r","clientRequestId":"c","cwd":"/repo","pullRequest":{"host":"github.com","repository":"a/b","number":1},"changeType":"change","oldPath":"","newPath":"a"}),
    ] {
        assert!(!validator.is_valid(&frame), "{frame}");
        assert!(serde_json::from_value::<goat2_contracts::ClientFrame>(frame).is_err());
    }
}

#[test]
fn git_run_action_fork_target_is_additive_and_closed() {
    let input = serde_json::json!({"type":"git_run_action","reqId":"r","clientRequestId":"c","cwd":"/repo","action":"create_pr","prBaseBranch":"main","prTargetParent":true});
    let frame: goat2_contracts::ClientFrame = serde_json::from_value(input.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap()["prTargetParent"], true);
    let mut null = input;
    null["prTargetParent"] = serde_json::Value::Null;
    assert!(serde_json::from_value::<goat2_contracts::ClientFrame>(null).is_err());
}
