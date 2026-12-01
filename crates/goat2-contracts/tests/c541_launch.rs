use goat2_contracts::{ThreadLaunchMcpInput, ThreadLaunchMcpResult};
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
