use goat2_contracts::ClientFrame;
use serde_json::json;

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
    let reject = |bad: serde_json::Value| {
        assert!(!validator.is_valid(&bad), "schema accepted {bad}");
        let err = serde_json::from_value::<ClientFrame>(bad).unwrap_err();
        assert_eq!(err.to_string(), "invalid client frame");
    };
    for command in [
        json!({"type":"open_machine"}),
        json!({"type":"retry_machine"}),
        json!({"type":"set_machine_enabled","enabled":true}),
        json!({"type":"set_machine_enabled","enabled":false}),
        json!({"type":"set_machine_interest","level":"focus"}),
        json!({"type":"set_machine_interest","level":"visible"}),
        json!({"type":"set_machine_interest","level":"summary"}),
    ] {
        let mut good =
            json!({"reqId":"r","clientRequestId":"c","machine":{"nodeId":"n1","name":"Mac"}});
        good.as_object_mut()
            .unwrap()
            .extend(command.as_object().unwrap().clone());
        let parsed: ClientFrame = serde_json::from_value(good.clone()).unwrap();
        assert_eq!(parsed.client_request_id(), Some("c"));
        assert_eq!(serde_json::to_value(parsed).unwrap(), good);
        assert!(validator.is_valid(&good));

        for key in good
            .as_object()
            .unwrap()
            .keys()
            .filter(|key| *key != "type")
        {
            let mut missing = good.clone();
            missing.as_object_mut().unwrap().remove(key);
            reject(missing);
            let mut null = good.clone();
            null[key] = json!(null);
            reject(null);
        }
        for key in ["extra", "secret-sentinel"] {
            let mut extra = good.clone();
            extra[key] = json!(true);
            reject(extra);
            let mut nested = good.clone();
            nested["machine"][key] = json!(true);
            reject(nested);
        }
        good["machine"]["nodeId"] = json!("secret/sentinel");
        reject(good);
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
