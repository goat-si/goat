use goat2_contracts::{BotProfile, ClientFrame, HostSettings, HostSettingsFile};
use serde_json::{Value, json};

#[test]
fn execution_machine_is_strict_on_write_and_recovers_from_invalid_files() {
    assert_eq!(HostSettings::default().default_execution_machine, "last");
    let mut frame = json!({"type":"update_settings","reqId":"r","clientRequestId":"c"});
    let mut file: Value =
        serde_json::from_str(include_str!("fixtures/host_settings_file/example.json")).unwrap();
    for id in ["last", "hub", "Mac_1.2-a"] {
        frame["defaultExecutionMachine"] = json!(id);
        let decoded: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(decoded).unwrap()["defaultExecutionMachine"],
            id
        );
        file["settings"]["defaultExecutionMachine"] = json!(id);
        assert_eq!(
            serde_json::from_value::<HostSettingsFile>(file.clone())
                .unwrap()
                .settings
                .default_execution_machine,
            id
        );
    }
    for bad in [
        Value::Null,
        json!(""),
        json!("!x"),
        json!("a".repeat(257)),
        json!(42),
    ] {
        frame["defaultExecutionMachine"] = bad.clone();
        assert!(serde_json::from_value::<ClientFrame>(frame.clone()).is_err());
        file["settings"]["defaultExecutionMachine"] = bad;
        assert_eq!(
            serde_json::from_value::<HostSettingsFile>(file.clone())
                .unwrap()
                .settings
                .default_execution_machine,
            "last"
        );
    }
}

#[test]
fn work_machine_is_optional_in_profiles_and_nullable_only_in_patches() {
    // The exact compact serialization of an existing profile before the field was added.
    let bytes = concat!(
        r#"{"botId":"example","name":"example","purpose":"example","#,
        r#""face":{"shape":"example","color":"example","goat":true},"role":"main","#,
        r#""sessionThreadId":"example","defaultModelSelection":{"instanceId":"codex","model":"example"}}"#,
    );
    let profile: BotProfile = serde_json::from_str(bytes).unwrap();
    assert_eq!(profile.default_work_machine_id, None);
    assert_eq!(serde_json::to_string(&profile).unwrap(), bytes);
    let mut old: Value = serde_json::from_str(bytes).unwrap();
    old["defaultWorkMachineId"] = json!("desk-2");
    let profile: BotProfile = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(profile.default_work_machine_id.as_deref(), Some("desk-2"));
    assert_eq!(serde_json::to_value(profile).unwrap(), old);
    let mut patch = json!({"type":"update_bot","reqId":"r","clientRequestId":"c","botId":"b"});
    for expected in [None, Some(None), Some(Some("desk-2".to_owned()))] {
        if let Some(id) = &expected {
            patch["defaultWorkMachineId"] = json!(id);
        }
        let frame: ClientFrame = serde_json::from_value(patch.clone()).unwrap();
        let ClientFrame::UpdateBot {
            ref default_work_machine_id,
            ..
        } = frame
        else {
            unreachable!()
        };
        assert_eq!(default_work_machine_id, &expected);
        assert_eq!(
            serde_json::to_value(frame)
                .unwrap()
                .get("defaultWorkMachineId"),
            patch.get("defaultWorkMachineId")
        );
    }
    for bad in [
        json!(""),
        json!("two words"),
        json!("-desk"),
        json!(false),
        json!("x".repeat(257)),
    ] {
        old["defaultWorkMachineId"] = bad.clone();
        assert_eq!(
            serde_json::from_value::<BotProfile>(old.clone())
                .unwrap()
                .default_work_machine_id,
            None
        );
        patch["defaultWorkMachineId"] = bad;
        assert!(serde_json::from_value::<ClientFrame>(patch.clone()).is_err());
    }
}
