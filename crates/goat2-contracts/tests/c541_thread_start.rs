use goat2_contracts::{ThreadStartMcpInput, ThreadStartMcpResult};
use serde_json::{Value, json};

#[test]
fn child_interaction_mode_contract() {
    let schema = goat2_contracts::codegen::schema_value::<ThreadStartMcpInput>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for mode in ["inherit", "default", "plan"] {
        let value = json!({"task":"work", "interactionMode":mode});
        assert!(validator.is_valid(&value), "{mode}");
        let input: ThreadStartMcpInput = serde_json::from_value(value).unwrap();
        assert_eq!(
            serde_json::to_value(input).unwrap()["interactionMode"],
            mode
        );
    }
    let invalid = json!({"task":"work", "interactionMode":"future"});
    assert!(!validator.is_valid(&invalid));
    assert!(serde_json::from_value::<ThreadStartMcpInput>(invalid).is_err());
    let null = json!({"task":"work", "interactionMode":null});
    assert!(!validator.is_valid(&null));
    assert!(serde_json::from_value::<ThreadStartMcpInput>(null).is_err());
}

#[test]
fn thread_start_boundaries_and_fixed_errors() {
    for bad in [
        json!({"task":"  "}),
        json!({"task":"x".repeat(65537)}),
        json!({"task":"ok","timeoutMs":9007199254740992_u64}),
        json!({"task":"ok","model":"a","target":{"model":"b"}}),
        json!({"task":"ok","target":{"host":"remote"}}),
        json!({"task":"ok","target":{"driverKind":"codex"}}),
        json!({"task":"ok","runtimeMode":"future"}),
        json!({"task":"ok","target":{"options":[{"id":" x ","value":true},{"id":"x","value":false}]}}),
        json!({"task":"ok","target":{"options":{"id":"  "}}}),
        json!({"task":"ok","target":{"options":[{"id":"x","value":true},{"id":"x","value":false}]}}),
    ] {
        let err = serde_json::from_value::<ThreadStartMcpInput>(bad)
            .unwrap_err()
            .to_string();
        assert_eq!(err, "invalid thread start input");
    }
    let mut input: ThreadStartMcpInput = serde_json::from_value(json!({"task":"work","timeoutMs":60000,"target":{"options":{"z":true,"a":"low"}},"runtimeMode":"auto"})).unwrap();
    let encoded = serde_json::to_value(&input).unwrap();
    assert_eq!(
        encoded["target"]["options"],
        json!([{"id":"a","value":"low"},{"id":"z","value":true}])
    );
    input.task = " ".into();
    assert_eq!(
        serde_json::to_value(&input).unwrap_err().to_string(),
        "invalid thread start input"
    );
    input.task = "ok".into();
    input.timeout_ms = Some(60001);
    assert!(serde_json::to_value(&input).is_ok());
    input.timeout_ms = Some(goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER + 1);
    assert!(serde_json::to_value(&input).is_err());
}

#[test]
fn retry_metadata_is_optional_but_not_null() {
    let retry = json!({"started":{"childThreadId":"child","title":"Work","link":"link"}});
    let parsed: ThreadStartMcpResult = serde_json::from_value(retry.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), retry);
    for key in [
        "providerInstanceId",
        "model",
        "options",
        "runtimeMode",
        "mode",
    ] {
        let mut invalid = retry.clone();
        invalid["started"][key] = Value::Null;
        assert!(
            serde_json::from_value::<ThreadStartMcpResult>(invalid).is_err(),
            "{key}"
        );
    }
}

#[test]
fn target_refusal_and_schema_model_conflict() {
    let err = serde_json::from_value::<goat2_contracts::ThreadStartMcpTarget>(
        json!({"sensitive-unknown":true}),
    )
    .unwrap_err();
    assert_eq!(err.to_string(), "invalid thread start input");
    let schema = goat2_contracts::codegen::schema_value::<ThreadStartMcpInput>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    assert!(!validator.is_valid(&json!({"task":"x","model":"a","target":{"model":"b"}})));
    assert!(validator.is_valid(&json!({"task":"x","model":"a","target":{"model":null}})));
}

/// target.instanceId (the thread.launch modelSelection spelling) is an alias of
/// providerInstanceId; it is written back canonically, and two different values are refused.
#[test]
fn target_instance_id_alias_roundtrips_canonically() {
    let alias: goat2_contracts::ThreadStartMcpTarget =
        serde_json::from_value(json!({"instanceId":"codex","model":"gpt-6.1-terra"})).unwrap();
    assert_eq!(alias.provider_instance_id.as_deref(), Some("codex"));
    assert_eq!(
        serde_json::to_value(&alias).unwrap(),
        json!({"providerInstanceId":"codex","model":"gpt-6.1-terra"})
    );
    let same: goat2_contracts::ThreadStartMcpTarget =
        serde_json::from_value(json!({"providerInstanceId":"codex","instanceId":"codex"})).unwrap();
    assert_eq!(same.provider_instance_id.as_deref(), Some("codex"));
    let err = serde_json::from_value::<goat2_contracts::ThreadStartMcpTarget>(
        json!({"providerInstanceId":"codex","instanceId":"claudeAgent"}),
    )
    .unwrap_err();
    assert_eq!(err.to_string(), "invalid thread start input");
    assert!(
        serde_json::from_value::<goat2_contracts::ThreadStartMcpTarget>(
            json!({"providerInstanceId":" codex ","instanceId":"codex"}),
        )
        .is_err()
    );
    let input: ThreadStartMcpInput =
        serde_json::from_value(json!({"task":"x","target":{"instanceId":"codex"}})).unwrap();
    assert_eq!(
        input.target.unwrap().provider_instance_id.as_deref(),
        Some("codex")
    );
}

#[test]
fn review_continuation_fields_roundtrip() {
    let value =
        json!({"task":"Review","role":"review","continueFrom":"prior","isolation":"worktree"});
    let parsed: ThreadStartMcpInput = serde_json::from_value(value).unwrap();
    let output = serde_json::to_value(parsed).unwrap();
    assert_eq!(output["role"], "review");
    assert_eq!(output["continueFrom"], "prior");
    assert_eq!(output["isolation"], "worktree");
    for bad in [
        json!({"task":"x","role":"nope"}),
        json!({"task":"x","continueFrom":null}),
        json!({"task":"x","isolation":"other"}),
    ] {
        assert_eq!(
            serde_json::from_value::<ThreadStartMcpInput>(bad)
                .unwrap_err()
                .to_string(),
            "invalid thread start input"
        );
    }
    let result = json!({"started":{"childThreadId":"x","title":"x","link":"x"},"reviewRound":{"continuedFrom":"previous","conversation":"compacted"}});
    assert_eq!(
        serde_json::to_value(
            serde_json::from_value::<ThreadStartMcpResult>(result.clone()).unwrap()
        )
        .unwrap(),
        result
    );
}

#[test]
fn start_result_refusal_does_not_echo_wait_variant() {
    let result = json!({"started":{"childThreadId":"child","title":"Work","link":"link"},"wait":{"released":"sensitive-unknown"}});
    let err = serde_json::from_value::<ThreadStartMcpResult>(result)
        .unwrap_err()
        .to_string();
    assert_eq!(err, "invalid thread start result");
}

#[test]
fn option_lists_are_sorted_and_only_normalized_uniqueness_is_serde_only() {
    let schema = goat2_contracts::codegen::schema_value::<ThreadStartMcpInput>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let input = json!({"task":"work", "timeoutMs":60001,"target":{"options":[{"id":"z","value":true},{"id":" a ","value":" low "}]}});
    assert!(validator.is_valid(&input));
    let parsed: ThreadStartMcpInput = serde_json::from_value(input).unwrap();
    let output = serde_json::to_value(parsed).unwrap();
    assert_eq!(
        output["target"]["options"],
        json!([{"id":"a","value":"low"},{"id":"z","value":true}])
    );
    assert_eq!(output["timeoutMs"], 60001);
    let duplicate = json!({"task":"work","target":{"options":[{"id":"a","value":true},{"id":" a ","value":false}]}});
    assert!(validator.is_valid(&duplicate));
    assert!(serde_json::from_value::<ThreadStartMcpInput>(duplicate).is_err());
    let duplicate_map = json!({"task":"work","target":{"options":{"a":true," a ":false}}});
    assert!(validator.is_valid(&duplicate_map));
    assert!(serde_json::from_value::<ThreadStartMcpInput>(duplicate_map).is_err());
    let unsorted = goat2_contracts::ThreadStartMcpOptions::List(vec![
        goat2_contracts::ProviderOptionSelection {
            id: "z".into(),
            value: goat2_contracts::ProviderOptionSelectionValue::Flag(true),
        },
        goat2_contracts::ProviderOptionSelection {
            id: "a".into(),
            value: goat2_contracts::ProviderOptionSelectionValue::Flag(false),
        },
    ]);
    assert_eq!(
        serde_json::to_value(unsorted).unwrap(),
        json!([{"id":"a","value":false},{"id":"z","value":true}])
    );
    for bad in [
        json!({"task":"work","target":{"options":{" ":true}}}),
        json!({"task":"work","target":{"options":{"x":" "}}}),
    ] {
        assert!(!validator.is_valid(&bad));
        assert!(serde_json::from_value::<ThreadStartMcpInput>(bad).is_err());
    }
}

#[test]
fn timeout_accepts_safe_wire_integers_and_refuses_one_over() {
    let schema = goat2_contracts::codegen::schema_value::<ThreadStartMcpInput>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for timeout in [
        60_000,
        60_001,
        goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER,
    ] {
        let value = json!({"task":"work","timeoutMs":timeout});
        assert!(validator.is_valid(&value));
        let parsed: ThreadStartMcpInput = serde_json::from_value(value).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap()["timeoutMs"], timeout);
    }
    let value =
        json!({"task":"work","timeoutMs":goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER + 1});
    assert!(!validator.is_valid(&value));
    assert!(serde_json::from_value::<ThreadStartMcpInput>(value).is_err());
}
