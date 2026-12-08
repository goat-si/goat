//! Settings > Appearance on the wire: the closed local UI frames `read_appearance` and
//! `update_appearance` (patch fields flat on the frame), their answer `value.appearance` and
//! `host_status.appearanceSync`.

use goat2_contracts::{ClientFrame, CommandValue, HostFrame};
use serde_json::{Value, json};

fn dusk() -> Value {
    json!({
        "id": "custom-dusk",
        "label": "Dusk",
        "appearance": "dark",
        "colors": {"canvas": "#101014", "text": "#f5f5f5", "accent": "#7aa2f7"},
        "variants": {"light": {"canvas": "#ffffff", "text": "#111111"}},
        "updatedAt": "2026-12-08T00:00:00.000Z"
    })
}

#[test]
fn appearance_frames_decode_and_round_trip() {
    for frame in [
        json!({"type": "read_appearance", "reqId": "r1", "clientRequestId": "c1"}),
        json!({"type": "update_appearance", "reqId": "r2", "clientRequestId": "c2"}),
        json!({"type": "update_appearance", "reqId": "r3", "clientRequestId": "c3", "themeMode": "dark"}),
        json!({"type": "update_appearance", "reqId": "r4", "clientRequestId": "c4", "themeId": null}),
        json!({"type": "update_appearance", "reqId": "r5", "clientRequestId": "c5", "themeId": ""}),
        json!({"type": "update_appearance", "reqId": "r6", "clientRequestId": "c6",
            "themeMode": "system", "themeId": "custom-dusk", "customThemes": [dusk()]}),
        json!({"type": "update_appearance", "reqId": "r7", "clientRequestId": "c7", "customThemes": []}),
    ] {
        let parsed: ClientFrame =
            serde_json::from_value(frame.clone()).unwrap_or_else(|e| panic!("{frame}: {e}"));
        assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
    }
}

#[test]
fn appearance_frames_are_closed() {
    for frame in [
        // Unknown fields, including the agent-owned ones only appearance.theme_set and
        // machine.color_set may change.
        json!({"type": "read_appearance", "reqId": "r", "clientRequestId": "c", "note": 1}),
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c", "note": 1}),
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c",
            "environmentTheme": dusk()}),
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c",
            "machineColor": {"color": "#0169cc"}}),
        // Patch fields keep their types; only themeId may be null (it clears the palette).
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c", "themeMode": null}),
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c", "themeMode": 1}),
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c", "themeId": 7}),
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c", "customThemes": null}),
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c", "customThemes": [1]}),
        // Both ids are required.
        json!({"type": "read_appearance", "reqId": "r"}),
        json!({"type": "update_appearance", "clientRequestId": "c"}),
    ] {
        assert!(
            serde_json::from_value::<ClientFrame>(frame.clone()).is_err(),
            "accepted {frame}"
        );
    }
}

#[test]
fn command_value_carries_the_saved_appearance() {
    let value = json!({"appearance": {
        "themeMode": "dark",
        "themeId": "custom-dusk",
        "customThemes": [dusk()],
        "machineColor": {"color": "#0169cc", "label": "cobalt", "updatedAt": "2026-12-02T00:00:00Z"}
    }});
    let parsed: CommandValue = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), value);
    assert!(serde_json::from_value::<CommandValue>(json!({"appearance": null})).is_err());
}

#[test]
fn host_status_advertises_appearance_sync() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/host_frame/host_status.json"
    );
    let mut status: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(status.get("appearanceSync").is_none());
    let without: HostFrame = serde_json::from_value(status.clone()).unwrap();
    assert!(
        serde_json::to_value(without)
            .unwrap()
            .get("appearanceSync")
            .is_none()
    );
    status["appearanceSync"] = json!(true);
    let with: HostFrame = serde_json::from_value(status).unwrap();
    assert_eq!(serde_json::to_value(with).unwrap()["appearanceSync"], true);
}
