use goat2_contracts::{ClientFrame, HostSettings, ProviderProbeResult};
use serde_json::{Value, json};

fn probe() -> Value {
    serde_json::from_str(include_str!(
        "fixtures/provider_probe_result/claude_ready.json"
    ))
    .unwrap()
}

#[test]
fn provider_update_checks_default_on_and_preserve_false() {
    let defaults: HostSettings = serde_json::from_value(json!({})).unwrap();
    assert!(defaults.provider_update_checks);
    let disabled: HostSettings =
        serde_json::from_value(json!({"providerUpdateChecks": false})).unwrap();
    assert!(!disabled.provider_update_checks);
    assert_eq!(
        serde_json::to_value(disabled).unwrap()["providerUpdateChecks"],
        false
    );
}

#[test]
fn program_rejects_null_and_oversized_paths() {
    let mut value = probe();
    value["program"] = Value::Null;
    assert!(serde_json::from_value::<ProviderProbeResult>(value.clone()).is_err());
    value["program"] = json!({"path": "a".repeat(4097), "source": "path", "others": []});
    assert!(serde_json::from_value::<ProviderProbeResult>(value).is_err());
}

#[test]
fn program_caps_other_installs_and_preserves_future_enum_values() {
    let mut value = probe();
    value["program"] = json!({"path": "/bin/cli", "source": "future_source", "others": []});
    let decoded: ProviderProbeResult = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(decoded).unwrap()["program"]["source"],
        "future_source"
    );
    value["program"]["others"] = json!(
        (0..17)
            .map(|_| json!({"path":"/bin/cli", "origin":"path"}))
            .collect::<Vec<_>>()
    );
    assert!(serde_json::from_value::<ProviderProbeResult>(value).is_err());
}

#[test]
fn provider_update_commands_are_closed_and_do_not_echo_unknown_values() {
    for kind in [
        "update_provider",
        "cancel_provider_update",
        "restart_provider_sessions",
    ] {
        let mut value =
            json!({"type": kind, "reqId": "r", "clientRequestId": "c", "instanceId": "codex"});
        let frame = serde_json::from_value::<ClientFrame>(value.clone()).unwrap();
        assert_eq!(frame.client_request_id(), Some("c"));
        value["command"] = json!("SENTINEL_SECRET");
        let error = serde_json::from_value::<ClientFrame>(value)
            .unwrap_err()
            .to_string();
        assert!(!error.contains("SENTINEL_SECRET"));
    }
}
