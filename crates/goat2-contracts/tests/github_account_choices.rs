use goat2_contracts::{ClientFrame, HostSettingsFile};
use serde_json::json;

#[test]
fn account_choices_round_trip_in_file_and_patch() {
    let file: HostSettingsFile = serde_json::from_value(
        json!({"version":1,"settings":{"githubAccountChoices":{"github.com":"bob"}}}),
    )
    .unwrap();
    assert_eq!(
        file.settings
            .github_account_choices
            .get("github.com")
            .unwrap(),
        "bob"
    );
    let roundtrip: HostSettingsFile =
        serde_json::from_value(serde_json::to_value(file).unwrap()).unwrap();
    assert_eq!(
        roundtrip.settings.github_account_choices["github.com"],
        "bob"
    );
    let patch = json!({"type":"update_settings","reqId":"1","clientRequestId":"1","githubAccountChoices":{"github.com":"bob"}});
    let frame: ClientFrame = serde_json::from_value(patch).unwrap();
    assert_eq!(
        serde_json::to_value(frame).unwrap()["githubAccountChoices"]["github.com"],
        "bob"
    );
}

#[test]
fn single_account_choice_patch_round_trips() {
    let patch = json!({"type":"update_settings","reqId":"1","clientRequestId":"1","githubAccountChoicePatch":{"github.com":"bob"}});
    let frame: ClientFrame = serde_json::from_value(patch).unwrap();
    assert_eq!(
        serde_json::to_value(frame).unwrap()["githubAccountChoicePatch"],
        json!({"github.com":"bob"})
    );
}
