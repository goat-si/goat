use goat2_contracts::{ClientFrame, TurnItemBody};
use serde_json::{Value, json};

#[test]
fn setup_commands_are_additive_and_validate_inputs() {
    let start = json!({"type":"start_thread","reqId":"r","clientRequestId":"c","kind":"user"});
    let retry = json!({"type":"retry_thread","reqId":"r","clientRequestId":"c","threadId":"t"});
    let schema = jsonschema::validator_for(
        &serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap(),
    )
    .unwrap();
    let old: ClientFrame = serde_json::from_value(start.clone()).unwrap();
    assert_eq!(serde_json::to_value(old).unwrap(), start);
    assert!(schema.is_valid(&start));
    let mut value = retry;
    let old: ClientFrame = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(old).unwrap(), value);
    value["skipSetup"] = json!(true);
    value["expectedRunId"] = json!("prep-b");
    assert_eq!(
        serde_json::to_value(serde_json::from_value::<ClientFrame>(value.clone()).unwrap())
            .unwrap(),
        value
    );
    assert!(schema.is_valid(&value));
    value["expectedRunId"] = Value::Null;
    assert!(serde_json::from_value::<ClientFrame>(value.clone()).is_err());
    assert!(!schema.is_valid(&value));
    value["expectedRunId"] = json!("prep-b");
    value["skipSetup"] = Value::Null;
    assert!(serde_json::from_value::<ClientFrame>(value.clone()).is_err());
    assert!(!schema.is_valid(&value));
    let approval = json!({"type":"approve_setup_script","reqId":"r","clientRequestId":"c","threadId":"t","projectId":"p","expectedDigest":"a".repeat(64)});
    assert!(serde_json::from_value::<ClientFrame>(approval.clone()).is_err());
    assert!(!schema.is_valid(&approval));
}

/// `approve_worktree_script` is fenced to the refusal the person saw: its run and the exact
/// lowercase SHA-256 shown. No `machine` (never forwarded), no extra fields.
#[test]
fn approve_worktree_script_is_a_closed_fenced_frame() {
    let schema = jsonschema::validator_for(
        &serde_json::to_value(schemars::schema_for!(ClientFrame)).unwrap(),
    )
    .unwrap();
    let ok = json!({"type":"approve_worktree_script","reqId":"r","clientRequestId":"c","threadId":"t","expectedRunId":"prep-1","expectedDigest":"0123456789abcdef".repeat(4)});
    let frame: ClientFrame = serde_json::from_value(ok.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), ok);
    assert!(schema.is_valid(&ok));
    let refused = |patch: Value| {
        let mut value = ok.clone();
        for (k, v) in patch.as_object().unwrap() {
            if v.is_null() {
                value.as_object_mut().unwrap().remove(k);
            } else {
                value[k] = v.clone();
            }
        }
        assert!(
            serde_json::from_value::<ClientFrame>(value.clone()).is_err(),
            "{value}"
        );
        assert!(!schema.is_valid(&value), "{value}");
    };
    refused(json!({"expectedDigest": "A".repeat(64)}));
    refused(json!({"expectedDigest": "a".repeat(63)}));
    refused(json!({"expectedDigest": "g".repeat(64)}));
    refused(json!({"expectedDigest": null}));
    refused(json!({"expectedRunId": null}));
    refused(json!({"machine": {"nodeId": "n", "name": "m"}}));
    refused(json!({"projectId": "p"}));
}

#[test]
fn worktree_hook_refusal_roundtrips() {
    let item = json!({"type":"workspace_preparation","error":"hook refused","canRetry":true,"log":null,"reason":"worktree_hook","setupScriptApproval":{"name":"post-checkout","command":"/repo/.git/hooks/post-checkout","digest":"b".repeat(64)}});
    let body: TurnItemBody = serde_json::from_value(item.clone()).unwrap();
    assert_eq!(serde_json::to_value(body).unwrap(), item);
    let schema = jsonschema::validator_for(
        &serde_json::to_value(schemars::schema_for!(TurnItemBody)).unwrap(),
    )
    .unwrap();
    assert!(schema.is_valid(&item));
}

#[test]
fn preparation_approval_roundtrips_and_legacy_items_remain_valid() {
    let mut item = json!({"type":"workspace_preparation","error":"approval required","canRetry":true,"log":null});
    let old: TurnItemBody = serde_json::from_value(item.clone()).unwrap();
    assert_eq!(serde_json::to_value(old).unwrap(), item);
    item["reason"] = json!("setup_script");
    item["setupScriptApproval"] =
        json!({"name":"Setup","command":"make setup","digest":"a".repeat(64)});
    let body: TurnItemBody = serde_json::from_value(item.clone()).unwrap();
    assert_eq!(serde_json::to_value(body).unwrap(), item);
    let schema = jsonschema::validator_for(
        &serde_json::to_value(schemars::schema_for!(TurnItemBody)).unwrap(),
    )
    .unwrap();
    assert!(schema.is_valid(&item));
}
