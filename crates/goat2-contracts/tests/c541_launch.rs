use goat2_contracts::{
    LaunchLineage, LaunchLineageKind, LaunchLineageVia, LogEvent, LogLine, ProjectText, ThreadCard,
    ThreadLaunchMcpInput, ThreadLaunchMcpResult,
};
use serde_json::{Value, json};

#[test]
fn launch_bounds_roundtrip_and_refusals() {
    let v = json!({"title":"Launch", "modelSelection":{"instanceId":"codex","model":"m"}, "workspaceStrategy":{"type":"worktree","baseRef":"main","branch":"branch"}, "references":[{"mode":"snapshot","repositoryKey":"github.com/a/b","files":["src/main.rs"],"host":null}], "message":"hello", "notifyOnCompletion":true});
    let mut input: ThreadLaunchMcpInput = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(serde_json::to_value(&input).unwrap(), v);
    for invalid in [
        json!({"title":" "}),
        json!({"title":"ok", "message":"x".repeat(120001)}),
        json!({"title":"ok", "references":[{"mode":"snapshot","repositoryKey":"github.com/a/b","files":["../secret"]}]}),
        json!({"title":"ok", "attachments":[{"type":"image","id":"id","name":"a","mimeType":"text/plain","sizeBytes":4}]}),
        json!({"title":"ok", "runtimeMode":"bad_secret"}),
        json!({"title":"ok", "modelSelection":{"instanceId":"codex", "model":"m", "options":null}}),
        json!({"title":"ok", "modelSelection":{"instanceId":" ", "model":"m"}}),
        json!({"title":"ok", "notifyOnCompletion":null}),
    ] {
        assert_eq!(
            serde_json::from_value::<ThreadLaunchMcpInput>(invalid)
                .unwrap_err()
                .to_string(),
            "invalid thread launch input"
        );
    }
    input.message = Some("x".repeat(120001));
    assert_eq!(
        serde_json::to_value(input).unwrap_err().to_string(),
        "invalid thread launch input"
    );
}
#[test]
fn launch_result_requires_nullable_fields() {
    let result = json!({"threadId":"thread","projectId":"project","modelSelection":{"instanceId":"codex","model":"m"},"runId":null,"status":null,"watching":true,"standingInstructionsVersion":null});
    let parsed: ThreadLaunchMcpResult = serde_json::from_value(result.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), result);
    let mut missing = result;
    missing.as_object_mut().unwrap().remove("runId");
    assert!(serde_json::from_value::<ThreadLaunchMcpResult>(missing).is_err());
    let mut bad: Value = serde_json::json!({"title":"x"});
    bad["projectId"] = Value::Null;
    assert!(serde_json::from_value::<ThreadLaunchMcpInput>(bad).is_err());
}

#[test]
fn forwarded_launch_boundaries_apply_on_read_and_write() {
    let blanked = json!({"title":"work", "permissionProfileCeiling":{"id":"worker","runtimeModeCeiling":"auto","capabilities":[],"maxLanes":1,"maxTurns":0}});
    assert_eq!(
        serde_json::from_value::<ThreadLaunchMcpInput>(blanked)
            .unwrap_err()
            .to_string(),
        "invalid thread launch input"
    );
    let invalid_revision = json!({"title":"work", "references":[{"mode":"snapshot","repositoryKey":"github.com/demo/repo","files":["README.md"],"revision":format!(" {}", "a".repeat(40))}]});
    assert_eq!(
        serde_json::from_value::<ThreadLaunchMcpInput>(invalid_revision)
            .unwrap_err()
            .to_string(),
        "invalid thread launch input"
    );
    let mut input:ThreadLaunchMcpInput=serde_json::from_value(json!({"title":"work", "permissionProfileCeiling":{"id":"worker","runtimeModeCeiling":"auto","capabilities":[],"maxLanes":1,"maxTurns":1}})).unwrap();
    input
        .permission_profile_ceiling
        .as_mut()
        .unwrap()
        .max_turns
        .as_mut()
        .unwrap()
        .0 = 0;
    assert_eq!(
        serde_json::to_value(input).unwrap_err().to_string(),
        "invalid thread launch input"
    );
    let invalid_model = json!({"threadId":"thread","projectId":"project","modelSelection":{"instanceId":"codex","model":" ","options":[]},"runId":null,"status":null,"watching":true,"standingInstructionsVersion":null});
    assert!(serde_json::from_value::<ThreadLaunchMcpResult>(invalid_model).is_err());
}

#[test]
fn launch_result_refusal_does_not_echo_status() {
    let result = json!({"threadId":"thread","projectId":"project","modelSelection":{"instanceId":"codex","model":"m"},"runId":null,"status":"sensitive-unknown","watching":true,"standingInstructionsVersion":null});
    assert_eq!(
        serde_json::from_value::<ThreadLaunchMcpResult>(result)
            .unwrap_err()
            .to_string(),
        "invalid thread launch result"
    );
}

#[test]
fn thread_card_and_created_launched_by_roundtrip_and_reject_null() {
    let card_schema = serde_json::to_value(schemars::schema_for!(ThreadCard)).unwrap();
    let card_validator = jsonschema::validator_for(&card_schema).unwrap();
    let line_schema = serde_json::to_value(schemars::schema_for!(LogLine)).unwrap();
    let line_validator = jsonschema::validator_for(&line_schema).unwrap();

    // Absent launchedBy stays absent on roundtrip for both ThreadCard and ThreadCreated.
    let card_base: Value =
        serde_json::from_str(include_str!("fixtures/thread_card/example.json")).unwrap();
    let parsed_card: ThreadCard = serde_json::from_value(card_base.clone()).unwrap();
    assert_eq!(parsed_card.launched_by, None);
    let roundtripped_card = serde_json::to_value(&parsed_card).unwrap();
    assert_eq!(roundtripped_card, card_base);
    assert!(roundtripped_card.get("launchedBy").is_none());
    assert!(card_validator.is_valid(&roundtripped_card));

    let line_base: Value =
        serde_json::from_str(include_str!("fixtures/log_line/thread_created.json")).unwrap();
    let parsed_line: LogLine = serde_json::from_value(line_base.clone()).unwrap();
    match &parsed_line.event {
        LogEvent::ThreadCreated(created) => assert_eq!(created.launched_by, None),
        other => panic!("expected ThreadCreated, got {other:?}"),
    }
    let roundtripped_line = serde_json::to_value(&parsed_line).unwrap();
    assert_eq!(roundtripped_line, line_base);
    assert!(roundtripped_line.get("launchedBy").is_none());
    assert!(line_validator.is_valid(&roundtripped_line));

    // Present launchedBy roundtrips identically and passes JSON Schema for local & remote cases.
    let expected_local = LaunchLineage {
        kind: LaunchLineageKind::Launch,
        thread_id: ProjectText::parse("thr_parent").unwrap(),
        environment_id: None,
        environment_label: None,
        thread_title: Some("Coordinator".into()),
        via: Some(LaunchLineageVia::ThreadLaunch),
        work_kind: None,
        run_id: None,
    };
    let expected_remote = LaunchLineage {
        kind: LaunchLineageKind::Launch,
        thread_id: ProjectText::parse("thr_origin").unwrap(),
        environment_id: Some(ProjectText::parse("peer-a").unwrap()),
        environment_label: Some("Mac Studio".into()),
        thread_title: Some("Origin Coordinator".into()),
        via: Some(LaunchLineageVia::DelegateTask),
        work_kind: None,
        run_id: None,
    };
    for (lineage_json, expected) in [
        (
            json!({
                "kind": "launch",
                "threadId": "thr_parent",
                "environmentId": null,
                "environmentLabel": null,
                "threadTitle": "Coordinator",
                "via": "thread_launch"
            }),
            expected_local,
        ),
        (
            json!({
                "kind": "launch",
                "threadId": "thr_origin",
                "environmentId": "peer-a",
                "environmentLabel": "Mac Studio",
                "threadTitle": "Origin Coordinator",
                "via": "delegate_task"
            }),
            expected_remote,
        ),
    ] {
        let mut card_with = card_base.clone();
        card_with["launchedBy"] = lineage_json.clone();
        assert!(card_validator.is_valid(&card_with));
        let card: ThreadCard = serde_json::from_value(card_with.clone()).unwrap();
        assert_eq!(card.launched_by.as_ref(), Some(&expected));
        assert_eq!(serde_json::to_value(&card).unwrap(), card_with);

        let mut line_with = line_base.clone();
        line_with["launchedBy"] = lineage_json;
        assert!(line_validator.is_valid(&line_with));
        let line: LogLine = serde_json::from_value(line_with.clone()).unwrap();
        match &line.event {
            LogEvent::ThreadCreated(created) => {
                assert_eq!(created.launched_by.as_ref(), Some(&expected));
            }
            other => panic!("expected ThreadCreated, got {other:?}"),
        }
        assert_eq!(serde_json::to_value(&line).unwrap(), line_with);
    }

    // Explicit null is invalid on both ThreadCard and ThreadCreated (absent-only contract).
    let mut card_null = card_base;
    card_null["launchedBy"] = Value::Null;
    assert!(!card_validator.is_valid(&card_null));
    assert!(serde_json::from_value::<ThreadCard>(card_null).is_err());

    let mut line_null = line_base;
    line_null["launchedBy"] = Value::Null;
    assert!(!line_validator.is_valid(&line_null));
    assert!(serde_json::from_value::<LogLine>(line_null).is_err());
}
