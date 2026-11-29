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
