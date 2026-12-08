//! GOAT Artifacts P1-B socket contract: capability `artifacts/1` as `host_status.artifacts`, the
//! `subscribe_artifacts` client frame and the `artifact_updated` host frame are additive. A host
//! without the store writes today's bytes, an older reader keeps working, and a client that never
//! subscribes never meets the new frame (host side: `goat2-host` `tests/artifacts_ws.rs`).
use goat2_contracts::*;

#[test]
fn the_capability_is_named_and_host_status_omits_it_when_off() {
    assert_eq!(ARTIFACTS_CAPABILITY, "artifacts/1");
    let text = include_str!("fixtures/host_frame/host_status.json");
    let frame: HostFrame = serde_json::from_str(text).unwrap();
    let HostFrame::HostStatus { artifacts, .. } = &frame else {
        panic!("host_status")
    };
    assert!(!artifacts, "a host before the field reads as off");
    assert!(
        !serde_json::to_string(&frame)
            .unwrap()
            .contains("\"artifacts\"")
    );

    let mut on: serde_json::Value = serde_json::from_str(text).unwrap();
    on["artifacts"] = serde_json::json!(true);
    let frame: HostFrame = serde_json::from_value(on).unwrap();
    let HostFrame::HostStatus { artifacts, .. } = &frame else {
        panic!("host_status")
    };
    assert!(artifacts);
    assert_eq!(serde_json::to_value(&frame).unwrap()["artifacts"], true);
}

fn record() -> ArtifactRecord {
    ArtifactRecord {
        artifact_id: ArtifactId::new(format!("art_{}", "a".repeat(32))),
        title: "Status".into(),
        kind: ArtifactKind::Html,
        status: ArtifactStatus::Active,
        project_id: None,
        thread_id: Some(ThreadId::new("thr_1")),
        latest_version: 3,
        latest_version_id: ArtifactVersionId::new(format!("artv_{}", "b".repeat(32))),
        capabilities: ArtifactCapabilities::default(),
        origin: ArtifactOrigin::Local,
        created_at_ms: 1,
        updated_at_ms: 2,
    }
}

#[test]
fn artifact_updated_round_trips_and_omits_deleted_when_false() {
    let frame = HostFrame::ArtifactUpdated {
        sub_id: "a".into(),
        artifact: record(),
        deleted: false,
    };
    let json = serde_json::to_value(&frame).unwrap();
    assert_eq!(json["type"], "artifact_updated");
    assert_eq!(json["subId"], "a");
    assert_eq!(json["artifact"]["latestVersion"], 3);
    assert!(json.get("deleted").is_none());
    assert_eq!(serde_json::from_value::<HostFrame>(json).unwrap(), frame);

    let gone = HostFrame::ArtifactUpdated {
        sub_id: "a".into(),
        artifact: record(),
        deleted: true,
    };
    let json = serde_json::to_value(&gone).unwrap();
    assert_eq!(json["deleted"], true);
    assert_eq!(serde_json::from_value::<HostFrame>(json).unwrap(), gone);
    // The frame carries metadata only, never artifact text.
    assert!(
        serde_json::to_string(&gone)
            .unwrap()
            .find("\"text\"")
            .is_none()
    );
}

#[test]
fn subscribe_artifacts_is_a_closed_client_frame() {
    let frame: ClientFrame =
        serde_json::from_value(serde_json::json!({"type": "subscribe_artifacts", "subId": "a"}))
            .unwrap();
    assert!(matches!(frame, ClientFrame::SubscribeArtifacts { ref sub_id, .. } if sub_id == "a"));
    for bad in [
        serde_json::json!({"type": "subscribe_artifacts"}),
        serde_json::json!({"type": "subscribe_artifacts", "subId": ""}),
        serde_json::json!({"type": "subscribe_artifacts", "subId": "a", "threadId": "t"}),
    ] {
        assert!(
            serde_json::from_value::<ClientFrame>(bad.clone()).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn ui_artifact_commands_are_closed_and_machine_is_optional() {
    let commands = [
        serde_json::json!({"type":"artifact_list"}),
        serde_json::json!({"type":"artifact_get","artifactId":"art_00000000000000000000000000000000"}),
        serde_json::json!({"type":"artifact_read_text","artifactId":"art_00000000000000000000000000000000"}),
        serde_json::json!({"type":"artifact_create","title":"a","kind":"html","text":"a"}),
        serde_json::json!({"type":"artifact_promote","threadId":"t","path":"a"}),
        serde_json::json!({"type":"artifact_restore","artifactId":"art_00000000000000000000000000000000","version":1,"expectedVersion":2}),
    ];
    for mut command in commands {
        command["reqId"] = serde_json::json!("r");
        command["clientRequestId"] = serde_json::json!("k");
        command["machine"] = serde_json::json!({"nodeId":"node","name":"Node"});
        assert!(
            serde_json::from_value::<ClientFrame>(command.clone()).is_ok(),
            "{command}"
        );
        command["extra"] = serde_json::json!(true);
        assert!(
            serde_json::from_value::<ClientFrame>(command.clone()).is_err(),
            "{command}"
        );
    }
    assert!(serde_json::from_value::<ClientFrame>(serde_json::json!({"type":"subscribe_artifacts","subId":"a","machine":{"nodeId":"node","name":"Node"}})).is_ok());
}
