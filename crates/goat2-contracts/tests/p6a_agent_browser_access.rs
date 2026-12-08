//! Part 6A-4: the person-only agent browser access switch (v1 enableAgentBrowserAccess,
//! packages/v1/contracts/src/blockedBrowserHosts.ts:34, default true).

use goat2_contracts::{ClientFrame, HostSettings, HostSettingsFile};
use serde_json::json;

#[test]
fn enable_agent_browser_access_defaults_true_and_round_trips() {
    assert!(HostSettings::default().enable_agent_browser_access);

    let old: HostSettingsFile =
        serde_json::from_value(json!({"version": 1, "settings": {"goatBotAlerts": "off"}}))
            .unwrap();
    assert!(
        old.settings.enable_agent_browser_access,
        "older settings.json files keep agent browser access on"
    );

    let off: HostSettingsFile = serde_json::from_value(
        json!({"version": 1, "settings": {"enableAgentBrowserAccess": false}}),
    )
    .unwrap();
    assert!(!off.settings.enable_agent_browser_access);

    let wire = serde_json::to_value(HostSettings {
        enable_agent_browser_access: false,
        ..HostSettings::default()
    })
    .unwrap();
    assert_eq!(wire["enableAgentBrowserAccess"], json!(false));
}

#[test]
fn update_settings_carries_enable_agent_browser_access() {
    let frame: ClientFrame = serde_json::from_value(json!({
        "type": "update_settings",
        "reqId": "r1",
        "clientRequestId": "c1",
        "enableAgentBrowserAccess": false
    }))
    .unwrap();
    match frame {
        ClientFrame::UpdateSettings {
            enable_agent_browser_access,
            ..
        } => assert_eq!(enable_agent_browser_access, Some(false)),
        other => panic!("unexpected frame {other:?}"),
    }
    let null = serde_json::from_value::<ClientFrame>(json!({
        "type": "update_settings",
        "reqId": "r2",
        "clientRequestId": "c2",
        "enableAgentBrowserAccess": null
    }));
    assert!(
        null.is_err(),
        "null is invalid, like the other person switches"
    );
}
