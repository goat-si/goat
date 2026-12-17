use goat2_contracts::{ClientFrame, HostFrame, codegen};
use serde_json::{Value, json};

fn schema<T: schemars::JsonSchema>(value: &Value) -> bool {
    jsonschema::validator_for(&codegen::schema_value::<T>())
        .unwrap()
        .is_valid(value)
}

fn machine() -> Value {
    json!({"nodeId": "device-b", "name": "Mac Studio"})
}

#[test]
fn settings_and_provider_client_frames_roundtrip_optional_machine() {
    let cases: Vec<Value> = vec![
        json!({
            "type": "reset_bot_memory", "reqId": "reset", "clientRequestId": "reset-key",
            "botId": "goat", "machine": machine(),
            "expectedPoolOwner": {"nodeId":"device-b", "clusterId":"pool", "generation":"2", "rosterRevision":"3"}
        }),
        json!({
            "type": "subscribe_settings",
            "subId": "sub-s1",
            "machine": machine()
        }),
        json!({
            "type": "subscribe_providers",
            "subId": "sub-p1",
            "machine": machine()
        }),
        json!({
            "type": "update_settings",
            "reqId": "r1",
            "clientRequestId": "c1",
            "computerUseEnabled": false,
            "machine": machine()
        }),
        json!({
            "type": "set_provider_instance",
            "reqId": "r2",
            "clientRequestId": "c2",
            "instanceId": "codex",
            "driver": "codex",
            "enabled": true,
            "config": {"binaryPath": "/opt/homebrew/bin/codex"},
            "machine": machine()
        }),
        json!({
            "type": "delete_provider_instance",
            "reqId": "r3",
            "clientRequestId": "c3",
            "instanceId": "codex-work",
            "machine": machine()
        }),
        json!({
            "type": "refresh_providers",
            "reqId": "r4",
            "clientRequestId": "c4",
            "instanceId": "codex",
            "refreshModels": true,
            "machine": machine()
        }),
    ];

    for raw in cases {
        assert!(schema::<ClientFrame>(&raw), "schema rejected {raw}");
        let parsed: ClientFrame =
            serde_json::from_value(raw.clone()).unwrap_or_else(|e| panic!("{raw}: {e}"));
        let encoded = serde_json::to_value(&parsed).unwrap();
        assert_eq!(encoded["machine"], machine(), "{encoded}");
        assert!(
            schema::<ClientFrame>(&encoded),
            "re-encoded schema failed {encoded}"
        );

        // Closed machine ref rejects unknown fields.
        let mut bad_machine = raw.clone();
        bad_machine["machine"] = json!({"nodeId": "device-b", "name": "Mac Studio", "extra": 1});
        assert!(
            !schema::<ClientFrame>(&bad_machine),
            "schema should reject unknown field in machine: {bad_machine}"
        );
        assert!(
            serde_json::from_value::<ClientFrame>(bad_machine).is_err(),
            "serde should reject unknown field in machine"
        );

        // Null machine is refused (absent-only optional).
        let mut null_machine = raw.clone();
        null_machine["machine"] = Value::Null;
        assert!(
            serde_json::from_value::<ClientFrame>(null_machine).is_err(),
            "serde should reject null machine"
        );

        // Legacy frame without machine stays valid and omits machine on re-encode.
        let mut without_machine = raw;
        without_machine.as_object_mut().unwrap().remove("machine");
        assert!(
            schema::<ClientFrame>(&without_machine),
            "schema rejected frame without machine: {without_machine}"
        );
        let parsed_local: ClientFrame = serde_json::from_value(without_machine).unwrap();
        let encoded_local = serde_json::to_value(&parsed_local).unwrap();
        assert!(encoded_local.get("machine").is_none(), "{encoded_local}");
    }

    // Closed refresh_providers still rejects unknown top-level fields.
    let bad_refresh = json!({
        "type": "refresh_providers",
        "reqId": "r5",
        "clientRequestId": "c5",
        "machine": machine(),
        "unknownField": true
    });
    assert!(!schema::<ClientFrame>(&bad_refresh));
    assert!(serde_json::from_value::<ClientFrame>(bad_refresh).is_err());
}

#[test]
fn settings_and_providers_host_frames_echo_optional_machine() {
    let settings_frame = json!({
        "type": "settings",
        "subId": "sub-s1",
        "machine": machine(),
        "settings": serde_json::to_value(goat2_contracts::HostSettings::default()).unwrap(),
        "externalMcpInjectionEnabled": true
    });
    assert!(
        schema::<HostFrame>(&settings_frame),
        "schema rejected settings frame: {settings_frame}"
    );
    let parsed: HostFrame = serde_json::from_value(settings_frame.clone()).unwrap();
    let encoded = serde_json::to_value(&parsed).unwrap();
    assert_eq!(encoded["machine"], machine(), "{encoded}");

    let mut local_settings = settings_frame.clone();
    local_settings.as_object_mut().unwrap().remove("machine");
    assert!(schema::<HostFrame>(&local_settings));
    let parsed_local: HostFrame = serde_json::from_value(local_settings).unwrap();
    assert!(
        serde_json::to_value(&parsed_local)
            .unwrap()
            .get("machine")
            .is_none()
    );

    let mut null_settings = settings_frame;
    null_settings["machine"] = Value::Null;
    assert!(serde_json::from_value::<HostFrame>(null_settings).is_err());

    let providers_frame = json!({
        "type": "providers",
        "subId": "sub-p1",
        "machine": machine(),
        "providers": []
    });
    assert!(
        schema::<HostFrame>(&providers_frame),
        "schema rejected providers frame: {providers_frame}"
    );
    let parsed: HostFrame = serde_json::from_value(providers_frame.clone()).unwrap();
    let encoded = serde_json::to_value(&parsed).unwrap();
    assert_eq!(encoded["machine"], machine(), "{encoded}");

    let mut local_providers = providers_frame.clone();
    local_providers.as_object_mut().unwrap().remove("machine");
    assert!(schema::<HostFrame>(&local_providers));
    let parsed_local: HostFrame = serde_json::from_value(local_providers).unwrap();
    assert!(
        serde_json::to_value(&parsed_local)
            .unwrap()
            .get("machine")
            .is_none()
    );

    let mut null_providers = providers_frame;
    null_providers["machine"] = Value::Null;
    assert!(serde_json::from_value::<HostFrame>(null_providers).is_err());
}

#[test]
fn host_status_remote_settings_flag_roundtrips_and_omits_false() {
    let base = json!({
        "type": "host_status",
        "subId": "hs",
        "pressure": {
            "level": "normal",
            "since": "2026-12-04T00:00:00Z",
            "reasons": [],
            "loadPerCore": null,
            "eventLoopDelayMs": null
        },
        "disk": {
            "level": "normal",
            "since": "2026-12-04T00:00:00Z",
            "availableBytes": 100_000_000_000u64,
            "totalBytes": 500_000_000_000u64
        },
        "admission": {
            "running": 0,
            "waiting": 0,
            "waitingThreadIds": [],
            "maxRuns": null
        }
    });

    assert!(schema::<HostFrame>(&base));
    let frame_false: HostFrame = serde_json::from_value(base.clone()).unwrap();
    let encoded_false = serde_json::to_value(&frame_false).unwrap();
    assert!(
        encoded_false.get("remoteSettings").is_none(),
        "{encoded_false}"
    );

    let mut with_true = base;
    with_true["remoteSettings"] = json!(true);
    assert!(schema::<HostFrame>(&with_true));
    let frame_true: HostFrame = serde_json::from_value(with_true).unwrap();
    let encoded_true = serde_json::to_value(&frame_true).unwrap();
    assert_eq!(
        encoded_true["remoteSettings"],
        json!(true),
        "{encoded_true}"
    );
}
