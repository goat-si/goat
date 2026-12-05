use goat2_contracts::ClientFrame;
use serde_json::json;

#[test]
fn set_machine_enabled_is_closed_and_matches_schema() {
    let schema = goat2_contracts::codegen::schema_value::<ClientFrame>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for enabled in [true, false] {
        let good = json!({"type":"set_machine_enabled","reqId":"r","clientRequestId":"c","machine":{"nodeId":"n1","name":"Mac"},"enabled":enabled});
        let frame: ClientFrame = serde_json::from_value(good.clone()).unwrap();
        assert_eq!(frame.client_request_id(), Some("c"));
        assert_eq!(serde_json::to_value(frame).unwrap(), good);
        assert!(validator.is_valid(&good));
        for key in ["reqId", "clientRequestId", "machine", "enabled"] {
            let mut missing = good.clone();
            missing.as_object_mut().unwrap().remove(key);
            let mut null = good.clone();
            null[key] = json!(null);
            for bad in [missing, null] {
                assert!(!validator.is_valid(&bad));
                assert!(serde_json::from_value::<ClientFrame>(bad).is_err());
            }
        }
        for nested in [false, true] {
            let mut bad = good.clone();
            if nested {
                bad["machine"]["extra"] = json!(true);
            } else {
                bad["extra"] = json!(true);
            }
            assert!(!validator.is_valid(&bad));
            assert!(serde_json::from_value::<ClientFrame>(bad).is_err());
        }
    }
}

#[test]
fn long_identifiers_and_future_interest_follow_shared_limits_without_error_echo() {
    let long = "secret-sentinel".repeat(1000);
    for kind in ["open_machine", "set_machine_interest"] {
        let mut frame = json!({"type":kind,"reqId":"r","clientRequestId":"c","machine":{"nodeId":"n","name":"Mac"}});
        if kind == "set_machine_interest" {
            frame["level"] = json!(long);
        }
        let parsed: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
        frame["machine"]["nodeId"] = json!(long);
        let error = serde_json::from_value::<ClientFrame>(frame)
            .unwrap_err()
            .to_string();
        assert_eq!(error, "invalid client frame");
        assert!(!error.contains("secret-sentinel"));
    }
}

#[test]
fn machine_interest_preserves_future_values() {
    let input = json!({"type":"set_machine_interest","reqId":"r","clientRequestId":"c","machine":{"nodeId":"n1","name":"Mac"},"level":"future"});
    let frame: ClientFrame = serde_json::from_value(input.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), input);
}

#[test]
fn machine_commands_are_closed_and_match_the_schema() {
    let schema = goat2_contracts::codegen::schema_value::<ClientFrame>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for (kind, levels) in [
        ("open_machine", vec![None]),
        (
            "set_machine_interest",
            vec![Some("focus"), Some("visible"), Some("summary")],
        ),
    ] {
        for level in levels {
            let mut good = json!({"type":kind,"reqId":"r","clientRequestId":"c","machine":{"nodeId":"n1","name":"Mac"}});
            if let Some(level) = level {
                good["level"] = json!(level);
            }
            let parsed: ClientFrame = serde_json::from_value(good.clone()).unwrap();
            assert_eq!(parsed.client_request_id(), Some("c"));
            assert_eq!(serde_json::to_value(parsed).unwrap(), good);
            assert!(validator.is_valid(&good));
            let mut bads = vec![];
            for key in ["reqId", "clientRequestId", "machine"] {
                let mut missing = good.clone();
                missing.as_object_mut().unwrap().remove(key);
                bads.push(missing);
                let mut null = good.clone();
                null[key] = json!(null);
                bads.push(null);
            }
            let mut extra = good.clone();
            extra["secret-sentinel"] = json!(true);
            bads.push(extra);
            let mut nested = good.clone();
            nested["machine"]["secret-sentinel"] = json!(true);
            bads.push(nested);
            let mut nested = good.clone();
            nested["machine"]["nodeId"] = json!("secret/sentinel");
            bads.push(nested);
            if level.is_some() {
                let mut bad = good.clone();
                bad["level"] = json!(null);
                bads.push(bad);
                let mut missing = good.clone();
                missing.as_object_mut().unwrap().remove("level");
                bads.push(missing);
            }
            for bad in bads {
                assert!(!validator.is_valid(&bad), "schema accepted {bad}");
                let err = serde_json::from_value::<ClientFrame>(bad)
                    .unwrap_err()
                    .to_string();
                assert_eq!(err, "invalid client frame");
            }
        }
    }
}

#[test]
fn start_thread_routes_and_keeps_legacy_extra_field_behavior() {
    let input = json!({"type":"start_thread","reqId":"r","clientRequestId":"c","kind":"worker","machine":{"nodeId":"n1","name":"Mac"}});
    let frame: ClientFrame = serde_json::from_value(input.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), input);
    let mut invalid = input;
    invalid["secret-sentinel"] = json!(true);
    assert!(serde_json::from_value::<ClientFrame>(invalid).is_ok());
}

#[test]
fn retry_machine_is_closed_and_matches_schema() {
    let schema = goat2_contracts::codegen::schema_value::<ClientFrame>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let good = json!({"type":"retry_machine","reqId":"r","clientRequestId":"c","machine":{"nodeId":"n1","name":"Mac"}});
    let parsed: ClientFrame = serde_json::from_value(good.clone()).unwrap();
    assert_eq!(parsed.client_request_id(), Some("c"));
    assert_eq!(serde_json::to_value(parsed).unwrap(), good);
    assert!(validator.is_valid(&good));
    for key in ["reqId", "clientRequestId", "machine"] {
        let mut missing = good.clone();
        missing.as_object_mut().unwrap().remove(key);
        let mut null = good.clone();
        null[key] = json!(null);
        for bad in [missing, null] {
            assert!(!validator.is_valid(&bad));
            assert!(serde_json::from_value::<ClientFrame>(bad).is_err());
        }
    }
    for nested in [false, true] {
        let mut bad = good.clone();
        if nested {
            bad["machine"]["extra"] = json!(true);
        } else {
            bad["extra"] = json!(true);
        }
        assert!(!validator.is_valid(&bad));
        assert!(serde_json::from_value::<ClientFrame>(bad).is_err());
    }
}

#[test]
fn machine_link_wire_and_schema() {
    use goat2_contracts::MachineStatus;
    let schema = goat2_contracts::codegen::schema_value::<MachineStatus>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let old = json!({"machine":{"nodeId":"n","name":"Mac"},"state":"online"});
    let parsed: MachineStatus = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), old);
    for phase in ["idle", "connecting", "connected", "reconnecting", "future"] {
        for reason in [
            "unreachable",
            "timeout",
            "refused",
            "disconnected",
            "future",
        ] {
            let mut good = old.clone();
            good["link"] = json!({"phase":phase,"retryAt":9007199254740991u64,"reason":reason});
            let parsed: MachineStatus = serde_json::from_value(good.clone()).unwrap();
            assert_eq!(serde_json::to_value(parsed).unwrap(), good);
            assert!(validator.is_valid(&good));
        }
    }
    let mut invalid_write: MachineStatus = serde_json::from_value(old.clone()).unwrap();
    invalid_write.link = Some(goat2_contracts::MachineLinkStatus {
        phase: goat2_contracts::MachineLinkPhase::Idle,
        retry_at: Some(9007199254740992),
        reason: None,
    });
    assert!(serde_json::to_value(invalid_write).is_err());
    let mut good = old.clone();
    good["link"] = json!({"phase":"idle", "futureField":true});
    assert!(validator.is_valid(&good));
    assert!(serde_json::from_value::<MachineStatus>(good).is_ok());
    for link in [
        json!(null),
        json!({}),
        json!({"phase":null}),
        json!({"phase":"idle","retryAt":null}),
        json!({"phase":"idle","reason":null}),
        json!({"phase":"idle","retryAt":9007199254740992u64}),
        json!({"phase":"idle","retryAt":-1}),
    ] {
        let mut bad = old.clone();
        bad["link"] = link;
        assert!(!validator.is_valid(&bad), "{bad}");
        assert!(serde_json::from_value::<MachineStatus>(bad).is_err());
    }
}
