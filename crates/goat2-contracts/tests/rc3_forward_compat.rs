use goat2_contracts::*;
use schemars::JsonSchema;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::fmt::Debug;

#[test]
fn provider_inventories_roundtrip() {
    let entry = provider_entry_with_inventories();
    let parsed: ServerProviderEntry = serde_json::from_value(entry.clone()).unwrap();
    let actual = serde_json::to_value(parsed).unwrap();
    assert_eq!(
        actual["probe"]["slashCommands"],
        entry["probe"]["slashCommands"]
    );
    assert_eq!(actual["probe"]["skills"], entry["probe"]["skills"]);
    assert_eq!(actual["workspaceSnapshots"], entry["workspaceSnapshots"]);
    assert_eq!(actual["catalogDigest"], entry["catalogDigest"]);
}

fn provider_entry_with_inventories() -> Value {
    let mut entry: Value =
        serde_json::from_str(include_str!("fixtures/server_provider_entry/codex.json")).unwrap();
    entry["probe"]["slashCommands"] = json!([{ "name": "compact" }]);
    entry["probe"]["skills"] = json!([]);
    entry["workspaceSnapshots"] = json!([{ "cwd": "/work", "checkedAt": "2026-12-02T00:00:00Z", "slashCommands": [], "skills": [] }]);
    entry["catalogDigest"] = json!("digest");
    entry
}

#[test]
fn frozen_provider_schemas_accept_additive_inventories() {
    let entry = provider_entry_with_inventories();
    for (schema, value) in [
        (
            include_str!("fixtures/baseline_provider_schemas/ProviderProbeResult.schema.json"),
            &entry["probe"],
        ),
        (
            include_str!("fixtures/baseline_provider_schemas/ServerProviderEntry.schema.json"),
            &entry,
        ),
    ] {
        let schema: Value = serde_json::from_str(schema).unwrap();
        assert!(jsonschema::validator_for(&schema).unwrap().is_valid(value));
    }
}

#[test]
fn frozen_provider_schema_accepts_remote_loopback_relay_and_terminal_callback() {
    let mut entry = provider_entry_with_inventories();
    entry["authFlow"] = json!({
        "instanceId": "claudeAgent",
        "phase": "waiting",
        "flowId": "flow-relay-1",
        "authorizationUrl": "https://claude.ai/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A45678%2Fcallback&state=s1",
        "expiresAt": "2026-12-13T00:05:00Z",
        "message": "Complete sign-in to continue.",
        "interaction": {
            "type": "terminal",
            "id": "terminal",
            "output": "Waiting for browser sign-in...",
            "outputOffset": 31,
            "acceptsCallback": true
        },
        "credentialOwner": "provider",
        "loopbackRelay": "active"
    });
    let parsed: ServerProviderEntry = serde_json::from_value(entry.clone()).unwrap();
    let roundtripped = serde_json::to_value(&parsed).unwrap();
    assert_eq!(roundtripped["authFlow"]["loopbackRelay"], "active");
    assert_eq!(
        roundtripped["authFlow"]["interaction"]["acceptsCallback"],
        true
    );
    let baseline: Value = serde_json::from_str(include_str!(
        "fixtures/baseline_provider_schemas/ServerProviderEntry.schema.json"
    ))
    .unwrap();
    assert!(
        jsonschema::validator_for(&baseline)
            .unwrap()
            .is_valid(&roundtripped),
        "frozen baseline ServerProviderEntry schema must accept additive loopbackRelay & terminal acceptsCallback"
    );
}

#[test]
fn a_refused_sign_in_names_its_reason_and_older_schemas_accept_it() {
    let mut entry = provider_entry_with_inventories();
    let flow = json!({
        "instanceId": "claude-work", "phase": "failed", "flowId": "flow-1", "authorizationUrl": null,
        "expiresAt": null, "message": "This account is already signed in as Personal.",
    });
    let plain: goat2_contracts::ProviderAuthState = serde_json::from_value(flow.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(&plain).unwrap(),
        flow,
        "absent costs nothing"
    );
    entry["authFlow"] = flow;
    entry["authFlow"]["failure"] = json!({"reason": "duplicate_account", "instanceId": "claude-personal", "alias": "Personal"});
    let parsed: ServerProviderEntry = serde_json::from_value(entry.clone()).unwrap();
    let failure = parsed.auth_flow.as_ref().unwrap().failure.clone().unwrap();
    assert_eq!(
        failure.reason,
        goat2_contracts::ProviderAuthFailureReason::DuplicateAccount
    );
    let sent = serde_json::to_value(&parsed).unwrap();
    assert_eq!(sent["authFlow"]["failure"], entry["authFlow"]["failure"]);
    let baseline: Value = serde_json::from_str(include_str!(
        "fixtures/baseline_provider_schemas/ServerProviderEntry.schema.json"
    ))
    .unwrap();
    assert!(
        jsonschema::validator_for(&baseline)
            .unwrap()
            .is_valid(&sent)
    );
    // A reason of a newer host still decodes.
    entry["authFlow"]["failure"]["reason"] = json!("a_later_reason");
    assert!(serde_json::from_value::<ServerProviderEntry>(entry).is_ok());
}

#[test]
fn refresh_providers_accepts_bounded_nonempty_cwd() {
    let mut frame = json!({"type":"refresh_providers","reqId":"r","clientRequestId":"c","instanceId":"codex","cwd":"/work"});
    let parsed: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
    for invalid in ["", "   ", &"x".repeat(4097)] {
        frame["cwd"] = json!(invalid);
        assert!(serde_json::from_value::<ClientFrame>(frame.clone()).is_err());
    }
    frame["cwd"] = json!("/work");
    frame["unexpected"] = json!(true);
    assert!(serde_json::from_value::<ClientFrame>(frame.clone()).is_err());
    assert!(
        !jsonschema::validator_for(&codegen::schema_value::<ClientFrame>())
            .unwrap()
            .is_valid(&frame)
    );
}

fn check<T: DeserializeOwned + Serialize + JsonSchema + Debug>(original: Value) {
    let mut newer = original.clone();
    newer["futureField"] = json!({"enabled":true});
    let parsed: T = serde_json::from_value(newer.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), original);
    let schema = codegen::schema_value::<T>();
    assert!(jsonschema::validator_for(&schema).unwrap().is_valid(&newer));
}
macro_rules! record {
    ($test:ident, $ty:ty, $fixture:literal) => {
        #[test]
        fn $test() {
            check::<$ty>(serde_json::from_str(include_str!($fixture)).unwrap());
        }
    };
}
record!(machine_ref, MachineRef, "fixtures/machine_ref/example.json");
record!(
    machine_status,
    MachineStatus,
    "fixtures/machine_status/example.json"
);
record!(host_sample, HostSample, "fixtures/host_sample/example.json");
record!(
    fleet_machine,
    FleetMachine,
    "fixtures/fleet_machine/example.json"
);
record!(
    fleet_snapshot,
    FleetSnapshot,
    "fixtures/fleet_snapshot/example.json"
);
record!(fleet_alert, FleetAlert, "fixtures/fleet_alert/example.json");
record!(
    fleet_summary,
    FleetSummary,
    "fixtures/fleet_summary/example.json"
);
record!(mesh_hello, MeshHello, "fixtures/mesh_hello/example.json");
#[test]
fn fleet_alert_action() {
    check::<FleetAlertAction>(json!({"kind":"retry","environmentId":"local"}));
}
#[test]
fn work_counters_roundtrip_and_nested_future_fields() {
    let original = json!({"status":{"machine":{"nodeId":"n","name":"Mac"},"state":"online"},"work":{"running":2,"attention":1,"agents":[{"instanceId":"codex","running":2,"attention":1}]}});
    let mut newer = original.clone();
    newer["work"]["future"] = json!(1);
    newer["work"]["agents"][0]["future"] = json!(2);
    let parsed: FleetMachine = serde_json::from_value(newer.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), original);
    assert!(
        jsonschema::validator_for(&codegen::schema_value::<FleetMachine>())
            .unwrap()
            .is_valid(&newer)
    );
}
#[test]
fn work_rejects_null_and_over_cap() {
    let base =
        json!({"status":{"machine":{"nodeId":"n","name":"Mac"},"state":"online"},"work":null});
    let mut valid = base.clone();
    valid["work"] = json!({"running":0,"attention":0,"agents":[]});
    assert!(serde_json::from_value::<FleetMachine>(valid).is_ok());
    assert!(serde_json::from_value::<FleetMachine>(base.clone()).is_err());
    assert!(
        !jsonschema::validator_for(&codegen::schema_value::<FleetMachine>())
            .unwrap()
            .is_valid(&base)
    );
    let mut over = base;
    over["work"] = json!({"running":0,"attention":0,"agents":vec![json!({"instanceId":"codex","running":0,"attention":0});33]});
    assert!(serde_json::from_value::<FleetMachine>(over.clone()).is_err());
    assert!(
        !jsonschema::validator_for(&codegen::schema_value::<FleetMachine>())
            .unwrap()
            .is_valid(&over)
    );
}

#[test]
fn machine_command_rejects_nested_unknown_fields() {
    let value = json!({"type":"open_machine","reqId":"r","clientRequestId":"c","machine":{"nodeId":"n","name":"Mac","future":1}});
    assert!(serde_json::from_value::<ClientFrame>(value.clone()).is_err());
    assert!(
        !jsonschema::validator_for(&codegen::schema_value::<ClientFrame>())
            .unwrap()
            .is_valid(&value)
    );
}

#[test]
fn work_roots_are_open_and_type_errors_are_fixed() {
    check::<FleetMachineWork>(
        json!({"running":2,"attention":1,"agents":[{"instanceId":"codex","running":2,"attention":1}]}),
    );
    check::<FleetAgentWork>(json!({"instanceId":"codex","running":2,"attention":1}));
    let err = serde_json::from_value::<FleetMachineWork>(
        json!({"running":{"secret":"marker"},"attention":0,"agents":[]}),
    )
    .unwrap_err()
    .to_string();
    assert_eq!(err, "invalid FleetMachineWork");
    let err = serde_json::from_value::<FleetAgentWork>(
        json!({"instanceId":{"secret":"marker"},"running":0,"attention":0}),
    )
    .unwrap_err()
    .to_string();
    assert_eq!(err, "invalid FleetAgentWork");
}

#[test]
fn nested_sample_is_open() {
    let mut value: Value =
        serde_json::from_str(include_str!("fixtures/fleet_machine/example.json")).unwrap();
    let original = value.clone();
    value["sample"]["future"] = json!({"a":1});
    value["status"]["machine"]["future"] = json!(true);
    assert!(
        jsonschema::validator_for(&codegen::schema_value::<FleetMachine>())
            .unwrap()
            .is_valid(&value)
    );
    let parsed: FleetMachine = serde_json::from_value(value).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), original);
}

#[test]
fn machine_command_rejects_duplicate_nested_keys() {
    let raw = r#"{"type":"open_machine","reqId":"r","clientRequestId":"c","machine":{"nodeId":"n","nodeId":"other","name":"Mac"}}"#;
    assert!(serde_json::from_str::<ClientFrame>(raw).is_err());
}

#[test]
fn start_thread_machine_input_is_closed() {
    let value = json!({"type":"start_thread","reqId":"r","clientRequestId":"c","kind":"user","machine":{"nodeId":"n","name":"Mac","future":true}});
    let serde_ok = serde_json::from_value::<ClientFrame>(value.clone()).is_ok();
    let schema_ok = jsonschema::validator_for(&codegen::schema_value::<ClientFrame>())
        .unwrap()
        .is_valid(&value);
    assert_eq!((serde_ok, schema_ok), (false, false));
}

#[test]
fn mcp_thread_start_machine_input_is_closed() {
    let value = json!({"task":"work","machine":{"nodeId":"n","name":"Mac","future":true}});
    let serde_ok = serde_json::from_value::<ThreadStartMcpInput>(value.clone()).is_ok();
    let schema_ok = jsonschema::validator_for(&codegen::schema_value::<ThreadStartMcpInput>())
        .unwrap()
        .is_valid(&value);
    assert_eq!((serde_ok, schema_ok), (false, false));
}

#[test]
fn machine_commands_keep_bounded_ids_and_closed_machine() {
    let frames = [
        json!({"type":"open_machine","reqId":"r","clientRequestId":"c","machine":{"nodeId":"n","name":"Mac"}}),
        json!({"type":"set_machine_interest","reqId":"r","clientRequestId":"c","machine":{"nodeId":"n","name":"Mac"},"level":"visible"}),
        json!({"type":"start_thread","reqId":"r","clientRequestId":"c","kind":"user","machine":{"nodeId":"n","name":"Mac"}}),
    ];
    let schema = codegen::schema_value::<ClientFrame>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for frame in frames {
        assert!(serde_json::from_value::<ClientFrame>(frame.clone()).is_ok());
        assert!(validator.is_valid(&frame));
        for field in ["reqId", "clientRequestId"] {
            let mut invalid = frame.clone();
            invalid[field] = json!("x".repeat(257));
            assert!(serde_json::from_value::<ClientFrame>(invalid.clone()).is_err());
            assert!(!validator.is_valid(&invalid));
        }
        let mut invalid = frame;
        invalid["machine"]["future"] = json!(true);
        assert!(serde_json::from_value::<ClientFrame>(invalid.clone()).is_err());
        assert!(!validator.is_valid(&invalid));
    }
}
