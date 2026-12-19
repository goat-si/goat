use goat2_contracts::ClientFrame;
use serde_json::{Value, json};

fn start(strategy: Value) -> Value {
    json!({"type":"start_thread", "reqId":"r", "clientRequestId":"c", "kind":"user", "workspaceStrategy":strategy})
}

#[test]
fn workspace_strategy_is_closed_and_normalized() {
    let input = start(
        json!({"type":"worktree", "baseRef":"  main  ", "branch":"  feature  ", "submodules":"top-level"}),
    );
    let frame: ClientFrame = serde_json::from_value(input).unwrap();
    let output = serde_json::to_value(frame).unwrap();
    assert_eq!(output["workspaceStrategy"]["baseRef"], "main");
    assert_eq!(output["workspaceStrategy"]["branch"], "feature");
    let schema = schemars::schema_for!(ClientFrame);
    let schema = jsonschema::validator_for(&serde_json::to_value(schema).unwrap()).unwrap();
    assert!(schema.is_valid(&output));
    let omitted_base = start(json!({"type":"worktree"}));
    let omitted_frame: ClientFrame = serde_json::from_value(omitted_base.clone()).unwrap();
    let omitted_output = serde_json::to_value(omitted_frame).unwrap();
    assert_eq!(
        omitted_output["workspaceStrategy"],
        json!({"type":"worktree"})
    );
    assert!(schema.is_valid(&omitted_output));
    for invalid in [
        json!({"type":"worktree", "baseRef":null}),
        json!({"type":"worktree", "baseRef":""}),
        json!({"type":"future"}),
        json!({"type":"root", "sentinel":"SECRET_SENTINEL"}),
        json!({"type":"existing_worktree", "worktreePath":"relative"}),
        json!({"type":"existing_worktree", "worktreePath":"/tmp/\u{0000}x"}),
        json!({"type":"worktree", "baseRef":"main", "submodules":"future"}),
    ] {
        assert!(!schema.is_valid(&start(invalid.clone())));
        let error = serde_json::from_value::<ClientFrame>(start(invalid))
            .unwrap_err()
            .to_string();
        assert!(error.contains("invalid client frame"), "{error}");
        assert!(!error.contains("SECRET_SENTINEL"));
    }
    let mut extra = start(json!({"type":"root"}));
    extra["SECRET_SENTINEL"] = json!("do not echo");
    assert!(serde_json::from_value::<ClientFrame>(extra.clone()).is_ok());
    assert!(schema.is_valid(&extra));
}

#[test]
fn existing_frames_accept_extra_fields_but_reject_bad_strategies_without_echo() {
    let frames = [
        json!({"type":"start_thread", "reqId":"r", "clientRequestId":"c", "kind":"user", "extra":"forward"}),
        json!({"type":"send_input", "reqId":"r", "clientRequestId":"c", "threadId":"t", "text":"hello", "mode":"followup", "extra":"forward"}),
    ];
    let schema = schemars::schema_for!(ClientFrame);
    let schema = jsonschema::validator_for(&serde_json::to_value(schema).unwrap()).unwrap();
    for mut input in frames {
        assert!(serde_json::from_value::<ClientFrame>(input.clone()).is_ok());
        assert!(schema.is_valid(&input));
        for strategy in [
            json!({"type":"SECRET_SENTINEL"}),
            json!({"type":"root", "SECRET_SENTINEL":true}),
            json!(null),
        ] {
            input["workspaceStrategy"] = strategy;
            let error = serde_json::from_value::<ClientFrame>(input.clone())
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("invalid client frame") && !error.contains("SECRET_SENTINEL"),
                "{error}"
            );
            assert!(!schema.is_valid(&input));
        }
    }
}

#[test]
fn send_input_carries_workspace_strategy() {
    let input = json!({"type":"send_input", "reqId":"r", "clientRequestId":"c", "threadId":"t", "text":"hello", "mode":"followup", "workspaceStrategy":{"type":"root", "branch":" main "}});
    let frame: ClientFrame = serde_json::from_value(input).unwrap();
    assert_eq!(
        serde_json::to_value(frame).unwrap()["workspaceStrategy"]["branch"],
        "main"
    );
}
