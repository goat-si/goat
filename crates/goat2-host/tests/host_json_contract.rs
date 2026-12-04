// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use goat2_contracts::HostJsonFile;
use goat2_host::config::HostOwner;
use goat2_host::server::{GroupRecord, HostJson};
use serde_json::{Value, json};

#[test]
fn host_written_record_roundtrips_through_contract_without_losing_fields() {
    let host = HostJson {
        pid: 123,
        pgid: 120,
        port: 3873,
        generation: 42,
        token: Some("secret-token-sentinel".into()),
        screen_relay_credential: Some("relay-credential-sentinel".into()),
        instance: "instance-1".into(),
        owner: HostOwner::App,
        version: "2.0".into(),
        identity: Some("host-identity".into()),
        engine_groups: vec![GroupRecord {
            pgid: 456,
            identity: "engine-identity".into(),
        }],
        owner_id: Some("owner-1".into()),
        started_at_ms: 1_800_000_000_000,
        data_dir: "/absolute/goat2".into(),
    };
    let mut written = serde_json::to_value(host).unwrap();
    written["futureField"] = json!({"retained": true});
    written["engineGroups"][0]["futureGroupField"] = json!({"retained": true});
    let contract: HostJsonFile = serde_json::from_value(written.clone()).unwrap();
    assert!(!format!("{contract:?}").contains("secret-token-sentinel"));
    assert!(!format!("{contract:?}").contains("relay-credential-sentinel"));
    assert_eq!(
        contract.screen_relay_credential.as_deref(),
        Some("relay-credential-sentinel")
    );
    assert_eq!(serde_json::to_value(contract).unwrap(), written);
    let schema: Value = serde_json::from_str(include_str!(
        "../../../packages/contracts-rs/schema/HostJsonFile.schema.json"
    ))
    .unwrap();
    assert!(
        jsonschema::validator_for(&schema)
            .unwrap()
            .is_valid(&written)
    );
}
