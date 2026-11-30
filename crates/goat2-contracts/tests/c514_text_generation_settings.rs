use goat2_contracts::{ClientFrame, HostSettings, HostSettingsFile};
use serde_json::{Value, json};

fn v1_default_selection() -> Value {
    json!({"instanceId": "codex", "model": "gpt-6-luna", "options": [{"id": "reasoningEffort", "value": "low"}]})
}

#[test]
fn text_generation_settings_default_like_v1() {
    let old: HostSettingsFile =
        serde_json::from_value(json!({"version": 1, "settings": {"goatBotAlerts": "off"}}))
            .unwrap();
    let v = serde_json::to_value(&old).unwrap();
    assert_eq!(
        v["settings"]["textGenerationModelSelection"],
        v1_default_selection()
    );
    assert_eq!(v["settings"]["threadTitleInstructions"], json!(""));
    let d = serde_json::to_value(HostSettings::default()).unwrap();
    assert_eq!(d["textGenerationModelSelection"], v1_default_selection());
    let custom = json!({"version": 1, "settings": {"goatBotAlerts": "off", "newWorktreesStartFromOrigin": true,
        "textGenerationModelSelection": {"instanceId": "claude", "model": "m"}, "threadTitleInstructions": "Short titles"}});
    let parsed: HostSettingsFile = serde_json::from_value(custom.clone()).unwrap();
    let back = serde_json::to_value(parsed).unwrap();
    for key in [
        "goatBotAlerts",
        "newWorktreesStartFromOrigin",
        "textGenerationModelSelection",
        "threadTitleInstructions",
    ] {
        assert_eq!(back["settings"][key], custom["settings"][key], "{key}");
    }
}

#[test]
fn thread_title_instructions_are_trimmed_and_bounded() {
    let read = |s: Value| {
        serde_json::from_value::<HostSettingsFile>(
            json!({"version": 1, "settings": {"threadTitleInstructions": s}}),
        )
    };
    let trimmed = serde_json::to_value(read(json!("  keep it short \n")).unwrap()).unwrap();
    assert_eq!(
        trimmed["settings"]["threadTitleInstructions"],
        json!("keep it short")
    );
    assert!(read(json!("x".repeat(4096))).is_ok());
    assert!(read(json!("x".repeat(4097))).is_err());
    assert!(read(Value::Null).is_err());
}

#[test]
fn update_settings_carries_both_fields_absent_only() {
    let frame = json!({"type": "update_settings", "reqId": "r", "clientRequestId": "c",
        "textGenerationModelSelection": {"instanceId": "codex", "model": "gpt-6-luna"}, "threadTitleInstructions": "Be brief"});
    let parsed: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
    for field in ["textGenerationModelSelection", "threadTitleInstructions"] {
        let mut f = frame.clone();
        f[field] = Value::Null;
        assert!(
            serde_json::from_value::<ClientFrame>(f).is_err(),
            "{field} null accepted"
        );
    }
    let mut long = frame.clone();
    long["threadTitleInstructions"] = json!("x".repeat(4097));
    assert!(serde_json::from_value::<ClientFrame>(long).is_err());
}
