// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use goat2_contracts::{ClientFrame, memory::MemoryStatusSnapshot};
use goat2_host::ws::phone::phone_frame_allowed;
use serde_json::{Value, json};

/// The names this host serves over Pen are the ones a Pen node accepts and dials as control sessions
/// (`goat2_pen_node`'s `control_stream` reads the same list): one missing there would be metered, and refused past the cap.
#[test]
fn pen_service_names_are_control_services_of_the_pen_node() {
    use goat2_pen_proto::tokens::service::{CONTROL_SERVICES, valid_service_name};
    let served = [
        goat2_host::pen_service::SERVICE,
        goat2_host::pen_service::RAFT_SERVICE,
    ];
    for service in served {
        assert!(goat2_mesh::pen::valid_service_name(service));
        assert!(valid_service_name(service));
        assert!(
            CONTROL_SERVICES.contains(&service),
            "the Pen node's control classification lacks {service}"
        );
    }
    assert_eq!(
        CONTROL_SERVICES.len(),
        served.len(),
        "a control service no host serves"
    );
    assert_eq!(
        goat2_host::pen_service::SERVICE,
        goat2_mesh::pen::GOAT2_SERVICE
    );
    for name in ["goat2.raft", "pen"] {
        assert!(!goat2_mesh::pen::valid_service_name(name) && !valid_service_name(name));
        assert!(!CONTROL_SERVICES.contains(&name));
    }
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
