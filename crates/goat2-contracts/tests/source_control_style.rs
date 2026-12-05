use goat2_contracts::{HostSettings, HostSettingsFile};
use serde_json::json;

#[test]
fn old_settings_get_source_control_defaults_and_new_values_round_trip() {
    let file: HostSettingsFile =
        serde_json::from_value(json!({"version": 1, "settings": {}})).unwrap();
    let settings = serde_json::to_value(file.settings).unwrap();
    assert_eq!(settings["sourceControlWritingStyle"], "repo_conventions");
    assert_eq!(settings["sourceControlCustomInstructions"], "");
    assert_eq!(settings["followChangeRequestTemplates"], true);

    let input = json!({"sourceControlWritingStyle": "custom", "sourceControlCustomInstructions": "Use bullets", "followChangeRequestTemplates": false});
    let decoded: HostSettings = serde_json::from_value(input.clone()).unwrap();
    let encoded = serde_json::to_value(decoded).unwrap();
    for key in [
        "sourceControlWritingStyle",
        "sourceControlCustomInstructions",
        "followChangeRequestTemplates",
    ] {
        assert_eq!(encoded[key], input[key]);
    }
    let padded: HostSettings =
        serde_json::from_value(json!({"sourceControlCustomInstructions": "  Use bullets  "}))
            .unwrap();
    assert_eq!(padded.source_control_custom_instructions, "Use bullets");
    assert!(
        serde_json::from_value::<HostSettings>(json!({"sourceControlWritingStyle": "unknown"}))
            .is_err()
    );
    assert!(
        serde_json::from_value::<HostSettings>(json!({"followChangeRequestTemplates": null}))
            .is_err()
    );
}

#[test]
fn update_frame_rejects_null_and_trims_instructions() {
    let frame: goat2_contracts::ClientFrame = serde_json::from_value(json!({
        "type": "update_settings", "reqId": "r", "clientRequestId": "c",
        "sourceControlWritingStyle": "conventional_commits",
        "sourceControlCustomInstructions": "  short  ",
        "followChangeRequestTemplates": false
    }))
    .unwrap();
    let output = serde_json::to_value(frame).unwrap();
    assert_eq!(output["sourceControlCustomInstructions"], "short");
    assert_eq!(output["followChangeRequestTemplates"], false);
    assert!(
        serde_json::from_value::<goat2_contracts::ClientFrame>(json!({
            "type": "update_settings", "reqId": "r", "clientRequestId": "c",
            "sourceControlWritingStyle": null
        }))
        .is_err()
    );
}
