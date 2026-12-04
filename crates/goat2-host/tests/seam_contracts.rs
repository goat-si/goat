// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use goat2_contracts::{ClientFrame, memory::MemoryStatusSnapshot};
use goat2_host::ws::phone::phone_frame_allowed;
use serde_json::{Value, json};

#[test]
fn pen_service_names_are_accepted_by_go_and_rust() {
    let go = include_str!("../../../pen/internal/pathrace/pathrace.go");
    for service in [
        goat2_host::pen_service::SERVICE,
        goat2_host::pen_service::RAFT_SERVICE,
    ] {
        assert!(goat2_mesh::pen::valid_service_name(service));
        assert!(
            go.contains(&format!("\"{service}\": true")),
            "Go control classification missing {service}"
        );
    }
    assert_eq!(
        goat2_host::pen_service::SERVICE,
        goat2_mesh::pen::GOAT2_SERVICE
    );
    assert!(!goat2_mesh::pen::valid_service_name("goat2.raft"));
    assert_ne!(goat2_host::pen_service::RAFT_SERVICE, "goat2.raft");
}

#[test]
fn memory_omitted_boolean_defaults_round_trip_without_losing_true() {
    let mut value = json!({
        "enabled":true,"syncEnabled":true,"deviceId":"device","fileCount":0,"conflictCount":0,
        "tombstoneCount":0,"indexState":"ready","updatedAt":"2026-12-01T12:10:00Z",
        "budget":{"filesBytes":0,"filesHardBytes":0,"filesTargetBytes":0,"historyBytes":0,"inboxBytes":0,"inboxOps":0,"indexBytes":0,"overHardCap":false,"overTarget":false,"syncJournalBytes":0,"syncJournalHardBytes":0,"syncJournalTargetBytes":0},
        "sync":{"enabled":true,"inboxOps":0,"journalBytes":0,"journalOps":0,"localSeq":0,"protocolVersion":1,"snapshotNeeded":false}
    });
    let omitted: MemoryStatusSnapshot = serde_json::from_value(value.clone()).unwrap();
    assert!(!omitted.dream_enabled && !omitted.dream_require_l1_approval && !omitted.has_git_dir);
    let encoded_omitted = serde_json::to_value(&omitted).unwrap();
    for field in ["dreamEnabled", "dreamRequireL1Approval", "hasGitDir"] {
        assert_eq!(
            encoded_omitted[field], false,
            "default must be serialized: {field}"
        );
        value[field] = json!(true);
        let parsed: MemoryStatusSnapshot = serde_json::from_value(value.clone()).unwrap();
        let encoded = serde_json::to_value(parsed).unwrap();
        assert_eq!(encoded[field], true, "true must not be omitted: {field}");
        value[field] = json!(false);
        let encoded = serde_json::to_value(
            serde_json::from_value::<MemoryStatusSnapshot>(value.clone()).unwrap(),
        )
        .unwrap();
        assert_eq!(encoded[field], false, "false must be serialized: {field}");
        value.as_object_mut().unwrap().remove(field);
        value[field] = json!("false");
        assert!(serde_json::from_value::<MemoryStatusSnapshot>(value.clone()).is_err());
        value.as_object_mut().unwrap().remove(field);
    }
}

#[test]
fn phone_policy_allows_memory_and_denies_admin() {
    for (v, allowed) in [
        (json!({"type":"subscribe_memory","subId":"s"}), true),
        (
            json!({"type":"locate_thread","reqId":"r","clientRequestId":"c","threadId":"t"}),
            false,
        ),
        (
            json!({"type":"subscribe_storage_cleanup","subId":"s"}),
            false,
        ),
    ] {
        let frame: ClientFrame = serde_json::from_value(v).unwrap();
        assert_eq!(phone_frame_allowed(&frame), allowed);
    }
    assert!(serde_json::from_value::<ClientFrame>(Value::Null).is_err());
}

#[test]
fn discovery_constants_match_go_implementation() {
    let go = include_str!("../../../pen/internal/mdns/wire.go");
    fn value<'a>(source: &'a str, name: &str) -> &'a str {
        let line = source
            .lines()
            .find(|line| line.trim_start().starts_with(&format!("{name} ")))
            .expect("missing Go constant");
        line.split_once('=')
            .expect("malformed Go constant")
            .1
            .trim()
            .trim_matches('"')
    }
    assert_eq!(value(go, "ServiceType"), goat2_mesh::pen::MDNS_SERVICE_TYPE);
    assert_eq!(
        value(go, "MulticastIPv4"),
        goat2_mesh::pen::MDNS_MULTICAST_V4.to_string()
    );
    assert_eq!(
        value(go, "Port").parse::<u16>().unwrap(),
        goat2_mesh::pen::MDNS_PORT
    );
    assert_eq!(
        value(go, "DefaultTTL").parse::<u32>().unwrap(),
        goat2_mesh::pen::DEFAULT_TTL_SECS
    );
    assert_ne!(value(go, "ServiceType"), "_other._tcp.local.");
    assert!(value(go, "Port").parse::<u8>().is_err());
}

#[test]
fn configured_entitlement_room_is_compared_to_signed_room() {
    // Exercise the real Go issuer and relay together. Checking the test's markers as well
    // as its exit status prevents a renamed or missing Go test from silently passing.
    let output = std::process::Command::new("go")
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../pen"))
        .args([
            "test",
            "-count=1",
            "-v",
            "./internal/cli",
            "-run",
            "^TestRelayServeIssuerRoomIsolation$",
        ])
        .output()
        .expect("Go is required for the issuer-to-relay seam test");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success()
            && stdout.contains("=== RUN   TestRelayServeIssuerRoomIsolation\n")
            && stdout.contains("--- PASS: TestRelayServeIssuerRoomIsolation "),
        "issuer-to-relay Go test failed or did not run ({}):\n{stdout}\n{stderr}",
        output.status
    );
}
