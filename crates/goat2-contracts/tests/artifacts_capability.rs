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
        starred: false,
        version_count: None,
        pinned_count: 0,
        purpose: None,
        purpose_source: None,
        source_kind: None,
        source_id: None,
        archived_at_ms: None,
        last_opened_at_ms: None,
        created_at_ms: 1,
        updated_at_ms: 2,
    }
}

#[test]
fn record_star_and_version_counts_are_optional_on_the_wire() {
    // A host before them sends none of the three: the record reads unstarred, with no pins and an
    // unknown version count.
    let plain = serde_json::to_value(record()).unwrap();
    for key in ["starred", "versionCount", "pinnedCount"] {
        assert!(plain.get(key).is_none(), "{key} is omitted when unset");
    }
    let read: ArtifactRecord = serde_json::from_value(plain).unwrap();
    assert!(!read.starred);
    assert_eq!(read.version_count, None);
    assert_eq!(read.pinned_count, 0);
    let mut marked = record();
    marked.starred = true;
    marked.version_count = Some(5);
    marked.pinned_count = 2;
    let json = serde_json::to_value(&marked).unwrap();
    assert_eq!(json["starred"], true);
    assert_eq!(json["versionCount"], 5);
    assert_eq!(json["pinnedCount"], 2);
    assert_eq!(
        serde_json::from_value::<ArtifactRecord>(json).unwrap(),
        marked
    );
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
        serde_json::json!({"type":"artifact_delete","artifactId":"art_00000000000000000000000000000000","expectedVersion":2}),
        serde_json::json!({"type":"artifact_rename","artifactId":"art_00000000000000000000000000000000","title":"New name"}),
        serde_json::json!({"type":"artifact_update","artifactId":"art_00000000000000000000000000000000","expectedVersion":2,"text":"b"}),
        serde_json::json!({"type":"artifact_set_starred","artifactId":"art_00000000000000000000000000000000","starred":true}),
        serde_json::json!({"type":"artifact_save_to_workspace","artifactId":"art_00000000000000000000000000000000","threadId":"t","path":"docs/a.md"}),
        serde_json::json!({"type":"artifact_save_to_workspace","artifactId":"art_00000000000000000000000000000000","version":1,"threadId":"t","path":"docs/a.md","overwrite":true}),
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

#[test]
fn library_frames_are_closed_and_a_null_purpose_must_be_named() {
    let id = "art_00000000000000000000000000000000";
    let version = "artv_00000000000000000000000000000000";
    let base = |mut frame: serde_json::Value| {
        frame["reqId"] = serde_json::json!("r");
        frame["clientRequestId"] = serde_json::json!("k");
        frame
    };
    for frame in [
        serde_json::json!({"type":"artifact_query"}),
        serde_json::json!({"type":"artifact_query","view":"archived","query":"배포","in":"content","sort":"title","limit":60,"cursor":"q1.x","sourceKind":"bot"}),
        serde_json::json!({"type":"artifact_facets","view":"opened","in":"title","purpose":"guide"}),
        serde_json::json!({"type":"artifact_set_archived","artifactId":id,"archived":false}),
        serde_json::json!({"type":"artifact_set_purpose","artifactId":id,"purpose":"report"}),
        serde_json::json!({"type":"artifact_set_purpose","artifactId":id,"purpose":null}),
        serde_json::json!({"type":"artifact_mark_opened","artifactId":id}),
        serde_json::json!({"type":"artifact_previews","versionIds":[version]}),
    ] {
        let mut frame = base(frame);
        frame["machine"] = serde_json::json!({"nodeId":"node","name":"Node"});
        let parsed = serde_json::from_value::<ClientFrame>(frame.clone())
            .unwrap_or_else(|e| panic!("{frame}: {e}"));
        assert_eq!(serde_json::to_value(&parsed).unwrap(), frame);
        assert_eq!(parsed.client_request_id(), Some("k"));
        frame["extra"] = serde_json::json!(true);
        assert!(serde_json::from_value::<ClientFrame>(frame).is_err());
    }
    for bad in [
        serde_json::json!({"type":"artifact_set_purpose","artifactId":id}),
        serde_json::json!({"type":"artifact_set_archived","artifactId":id}),
        serde_json::json!({"type":"artifact_facets","sort":"title"}),
        serde_json::json!({"type":"artifact_query","query":null}),
    ] {
        let bad = base(bad);
        assert!(
            serde_json::from_value::<ClientFrame>(bad.clone()).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn the_artifact_storage_limit_is_1_to_1024_gib_and_costs_nothing_at_its_default() {
    use goat2_contracts::HostSettings;
    let default = HostSettings::default();
    assert_eq!(default.artifact_storage_limit_gib, 10);
    let json = serde_json::to_value(&default).unwrap();
    assert!(json.get("artifactStorageLimitGiB").is_none());
    let set = HostSettings {
        artifact_storage_limit_gib: 50,
        ..HostSettings::default()
    };
    let json = serde_json::to_value(&set).unwrap();
    assert_eq!(json["artifactStorageLimitGiB"], 50);
    let read: HostSettings = serde_json::from_value(json).unwrap();
    assert_eq!(read.artifact_storage_limit_gib, 50);
    let update = |gib: serde_json::Value| {
        serde_json::from_value::<ClientFrame>(serde_json::json!({
            "type": "update_settings", "reqId": "r", "clientRequestId": "c", "artifactStorageLimitGiB": gib,
        }))
    };
    let Ok(ClientFrame::UpdateSettings {
        artifact_storage_limit_gib,
        ..
    }) = update(1024.into())
    else {
        panic!("1024 GiB is allowed");
    };
    assert_eq!(artifact_storage_limit_gib, Some(1024));
    for bad in [
        serde_json::json!(0),
        1025.into(),
        1.5.into(),
        serde_json::Value::Null,
    ] {
        assert!(update(bad.clone()).is_err(), "{bad}");
    }
}
