use goat2_contracts::*;
use serde_json::{Value, json};

#[test]
fn non_snooze_actions_reject_snooze_time() {
    let input = json!({"action":"pin","snoozedUntil":"2026-01-01T00:00:00Z"});
    assert!(serde_json::from_value::<ThreadOrganizeInput>(input.clone()).is_err());
    let schema = serde_json::to_value(schemars::schema_for!(ThreadOrganizeInput)).unwrap();
    assert!(!jsonschema::validator_for(&schema).unwrap().is_valid(&input));
}

#[test]
fn unknown_status_wrapper_rejects_known_tags() {
    assert!(
        serde_json::from_value::<WorktreeMcpSetupScriptStatusUnknown>(json!({"status":"started"}))
            .is_err()
    );
    assert!(
        serde_json::from_value::<WorktreeMcpContinuationStatusUnknown>(
            json!({"status":"scheduled"})
        )
        .is_err()
    );
}

#[test]
fn unknown_status_retains_all_fields() {
    let setup = json!({"status":"future","scriptName":null,"nested":{"x":[1,true]}});
    let continuation = json!({"status":"future","delivery":null,"newField":[1,2]});
    let a: WorktreeMcpSetupScriptStatus = serde_json::from_value(setup.clone()).unwrap();
    let b: WorktreeMcpContinuationStatus = serde_json::from_value(continuation.clone()).unwrap();
    assert_eq!(serde_json::to_value(a).unwrap(), setup);
    assert_eq!(serde_json::to_value(b).unwrap(), continuation);
}

#[test]
fn schemas_reject_missing_known_payloads_and_accept_unknown_fields() {
    fn check<T: schemars::JsonSchema>(value: Value, valid: bool) {
        let schema = serde_json::to_value(schemars::schema_for!(T)).unwrap();
        let validator = jsonschema::validator_for(&schema).unwrap();
        assert_eq!(validator.is_valid(&value), valid, "{value}");
    }
    check::<ThreadOrganizeInput>(json!({"action":"snooze"}), false);
    check::<WorktreeMcpSetupScriptStatus>(json!({"status":"started"}), false);
    check::<WorktreeMcpSetupScriptStatus>(json!({"status":"failed"}), false);
    check::<WorktreeMcpContinuationStatus>(json!({"status":"scheduled"}), false);
    check::<WorktreeMcpContinuationStatus>(json!({"status":"failed"}), false);
    check::<WorktreeMcpSetupScriptStatus>(json!({"status":"future","scriptName":null}), true);
    check::<WorktreeMcpContinuationStatus>(json!({"status":"future","delivery":null}), true);
}

#[test]
fn typescript_declarations_are_tagged_and_unknown_is_branded() {
    use ts_rs::TS;
    let cfg = ts_rs::Config::default();
    let organize = ThreadOrganizeInput::decl(&cfg);
    let setup = WorktreeMcpSetupScriptStatusKnown::decl(&cfg);
    let continuation = WorktreeMcpContinuationStatusKnown::decl(&cfg);
    let unknown_setup = WorktreeMcpSetupScriptStatusUnknown::decl(&cfg);
    let unknown_continuation = WorktreeMcpContinuationStatusUnknown::decl(&cfg);
    assert!(organize.contains("snoozedUntil: IsoDateTime"));
    assert!(setup.contains("scriptName: string, terminalId: string"));
    assert!(continuation.contains("delivery: WorktreeContinuationDelivery"));
    assert!(unknown_setup.contains("unique symbol"));
    assert!(unknown_continuation.contains("unique symbol"));
    println!("{organize}\n{setup}\n{continuation}\n{unknown_setup}\n{unknown_continuation}");
}

#[test]
fn known_variants_round_trip_and_reject_invalid_payloads() {
    for value in [
        json!({"status":"started","scriptName":"setup","terminalId":"t"}),
        json!({"status":"no-script"}),
        json!({"status":"skipped"}),
        json!({"status":"failed","detail":"failed"}),
    ] {
        let parsed: WorktreeMcpSetupScriptStatus = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), value);
    }
    for value in [
        json!({"status":"scheduled","delivery":"started"}),
        json!({"status":"skipped"}),
        json!({"status":"failed","detail":"failed"}),
    ] {
        let parsed: WorktreeMcpContinuationStatus = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), value);
    }
    for value in [
        json!({"status":"started","scriptName":"private"}),
        json!({"status":"failed"}),
    ] {
        let error = serde_json::from_value::<WorktreeMcpSetupScriptStatus>(value)
            .unwrap_err()
            .to_string();
        assert_eq!(error, "invalid input");
    }
    let input: ThreadOrganizeInput =
        serde_json::from_value(json!({"action":"pin","threadId":"  abc  "})).unwrap();
    assert_eq!(
        serde_json::to_value(input).unwrap(),
        json!({"action":"pin","threadId":"abc"})
    );
}

#[test]
fn new_setup_statuses_are_known_bounded_and_old_readers_keep_them() {
    let schema = schemars::schema_for!(WorktreeMcpSetupScriptStatus);
    let validator = jsonschema::validator_for(&serde_json::to_value(schema).unwrap()).unwrap();
    for value in [
        json!({"status":"completed","scriptName":"setup","exitCode":0,"outputTail":"ok\n"}),
        json!({"status":"started-in-background","scriptName":"setup"}),
    ] {
        assert!(validator.is_valid(&value), "{value}");
        let decoded: WorktreeMcpSetupScriptStatus = serde_json::from_value(value.clone()).unwrap();
        assert!(matches!(decoded, WorktreeMcpSetupScriptStatus::Known(_)));
        assert_eq!(serde_json::to_value(decoded).unwrap(), value);
        // A previous version treats these as unknown and preserves all fields.
        #[derive(serde::Deserialize, serde::Serialize)]
        struct OldUnknown {
            status: String,
            #[serde(flatten)]
            fields: std::collections::BTreeMap<String, Value>,
        }
        let old: OldUnknown = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(old).unwrap(), value);
    }
    for value in [
        json!({"status":"completed","scriptName":"setup","exitCode":0}),
        json!({"status":"completed","scriptName":"setup","exitCode":null,"outputTail":""}),
        json!({"status":"started-in-background"}),
        json!({"status":"completed","scriptName":"setup","exitCode":2147483648_i64,"outputTail":""}),
        json!({"status":"completed","scriptName":"setup","exitCode":0,"outputTail":"x".repeat(6001)}),
    ] {
        assert!(!validator.is_valid(&value), "{value}");
        assert!(serde_json::from_value::<WorktreeMcpSetupScriptStatus>(value).is_err());
    }
    for tail in ["😀".repeat(151), vec!["x"; 41].join("\n")] {
        let value =
            json!({"status":"completed","scriptName":"setup","exitCode":0,"outputTail":tail});
        assert!(serde_json::from_value::<WorktreeMcpSetupScriptStatus>(value).is_err());
    }
    let valid_tail = vec!["x".repeat(299); 20].join("\n");
    assert_eq!(valid_tail.len(), 5999);
    let valid =
        json!({"status":"completed","scriptName":"setup","exitCode":-1,"outputTail":valid_tail});
    assert!(validator.is_valid(&valid));
    assert!(serde_json::from_value::<WorktreeMcpSetupScriptStatus>(valid).is_ok());
    let invalid =
        WorktreeMcpSetupScriptStatus::Known(WorktreeMcpSetupScriptStatusKnown::Completed {
            script_name: serde_json::from_value(json!("setup")).unwrap(),
            exit_code: 0,
            output_tail: "x".repeat(301),
        });
    assert!(serde_json::to_value(invalid).is_err());
    for tag in ["completed", "started-in-background"] {
        assert!(
            serde_json::from_value::<WorktreeMcpSetupScriptStatusUnknown>(json!({"status":tag}))
                .is_err()
        );
    }
}
