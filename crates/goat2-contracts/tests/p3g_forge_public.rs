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
fn read_frames_are_closed_and_reject_invalid_pr_identity_without_echo() {
    use goat2_contracts::{ClientFrame, codegen};
    use serde_json::json;
    let schema = codegen::schema_value::<ClientFrame>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let reference = json!({"host":"github.com","repository":"example/repo","number":42});
    let frames = [
        json!({"type":"subscribe_pull_request","subId":"s","threadId":"t","pullRequest":reference}),
        json!({"type":"forge_providers","reqId":"r","clientRequestId":"c","projectId":"p"}),
        json!({"type":"pr_for_thread","reqId":"r","clientRequestId":"c","threadId":"t"}),
        json!({"type":"pr_get","reqId":"r","clientRequestId":"c","threadId":"t","pullRequest":reference,"fresh":true}),
    ];
    for frame in frames {
        assert!(validator.is_valid(&frame), "{frame}");
        let decoded: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), frame);
        let mut invalid = frame.clone();
        invalid["SECRET_SENTINEL"] = json!("SECRET_SENTINEL");
        assert!(!validator.is_valid(&invalid));
        let error = serde_json::from_value::<ClientFrame>(invalid)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("invalid client frame") && !error.contains("SECRET_SENTINEL"),
            "{error}"
        );
        if frame.get("pullRequest").is_some() {
            for bad in [
                json!({"host":"github.com","repository":"","number":42}),
                json!({"host":"github.com","repository":"x","number":0}),
                json!({"host":"github.com","repository":"x","number":"SECRET_SENTINEL"}),
                json!({"host":"github.com","repository":"x","number":1,"SECRET_SENTINEL":true}),
            ] {
                let mut invalid = frame.clone();
                invalid["pullRequest"] = bad;
                assert!(!validator.is_valid(&invalid), "{invalid}");
                let error = serde_json::from_value::<ClientFrame>(invalid)
                    .unwrap_err()
                    .to_string();
                assert!(
                    error.contains("invalid client frame") && !error.contains("SECRET_SENTINEL"),
                    "{error}"
                );
            }
        }
    }
}

#[test]
fn write_frames_are_closed_bounded_and_fixed_error() {
    use goat2_contracts::{ClientFrame, codegen};
    use serde_json::json;
    let schema = codegen::schema_value::<ClientFrame>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let reference = json!({"host":"github.com","repository":"example/repo","number":42});
    for kind in ["pr_link", "pr_unlink", "pr_link_many", "pr_unlink_many"] {
        let many = kind.ends_with("_many");
        let key = if many { "pullRequests" } else { "pullRequest" };
        for item in [
            reference.clone(),
            json!("https://github.com/example/repo/pull/42"),
            // Exactly 2048 code points (4096 UTF-8 bytes): the schema and serde both accept it.
            json!("é".repeat(2048)),
        ] {
            let mut frame = json!({"type":kind,"reqId":"r","clientRequestId":"c","threadId":"t"});
            frame[key] = if many { json!([item]) } else { item };
            assert!(validator.is_valid(&frame), "{frame}");
            let decoded: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
            assert_eq!(serde_json::to_value(decoded).unwrap(), frame);
            let mut bad = frame.clone();
            bad["SECRET_SENTINEL"] = json!(true);
            let mut cases = vec![bad];
            for input in [
                json!({"host":"","repository":"a/b","number":1}),
                json!({"host":"x","repository":"a/b","number":0}),
                json!({"host":"x","repository":"a/b","number":1,"SECRET_SENTINEL":true}),
                json!("x".repeat(2049)),
                json!("é".repeat(2049)),
            ] {
                let mut bad = frame.clone();
                bad[key] = if many { json!([input]) } else { input };
                cases.push(bad);
            }
            if many {
                for list in [
                    json!([]),
                    json!(vec![reference.clone(); 33]),
                    json!([reference, reference]),
                ] {
                    let mut bad = frame.clone();
                    bad[key] = list;
                    cases.push(bad);
                }
            }
            for bad in cases {
                assert!(!validator.is_valid(&bad), "{bad}");
                let err = serde_json::from_value::<ClientFrame>(bad)
                    .unwrap_err()
                    .to_string();
                assert!(
                    err.contains("invalid client frame") && !err.contains("SECRET_SENTINEL"),
                    "{err}"
                );
            }
        }
    }
}

#[test]
fn a_batch_of_exactly_thirty_two_distinct_pull_requests_is_accepted() {
    use goat2_contracts::{ClientFrame, codegen};
    use serde_json::json;
    let schema = codegen::schema_value::<ClientFrame>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let refs: Vec<_> = (1..=32)
        .map(|n| json!({"host":"github.com","repository":"example/repo","number":n}))
        .collect();
    for kind in ["pr_link_many", "pr_unlink_many"] {
        let frame = json!({"type":kind,"reqId":"r","clientRequestId":"c","threadId":"t","pullRequests":refs});
        assert!(validator.is_valid(&frame), "{kind}");
        serde_json::from_value::<ClientFrame>(frame).unwrap();
    }
}
