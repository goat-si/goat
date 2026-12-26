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

#[test]
fn a_screen_tab_request_always_carries_a_closed_browser_policy() {
    let id = "0123456789abcdef0123456789abcdef.host0123456789abcdef-1:1";
    let frame = |policy: serde_json::Value| {
        json!({"type":"screen_tab_request","id":id,"threadKey":"env:t","budgetMs":5000,"deadlineAtMs":1800000000000u64,
               "request":{"op":"open","url":"https://example.com/"},"browserPolicy":policy})
    };
    let ok =
        frame(json!({"generation":3,"agentAccess":false,"blockedBrowserHosts":["example.com"]}));
    let parsed: goat2_contracts::subscribe::HostFrame = serde_json::from_value(ok.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), ok);
    let mut missing = ok.clone();
    missing.as_object_mut().unwrap().remove("browserPolicy");
    assert!(serde_json::from_value::<goat2_contracts::subscribe::HostFrame>(missing).is_err());
    let extra =
        frame(json!({"generation":3,"agentAccess":true,"blockedBrowserHosts":[],"extra":1}));
    assert!(serde_json::from_value::<goat2_contracts::subscribe::HostFrame>(extra).is_err());

    let push = json!({"type":"screen_browser_policy","policy":{"generation":4,"agentAccess":true,"blockedBrowserHosts":[]}});
    let parsed: goat2_contracts::subscribe::HostFrame =
        serde_json::from_value(push.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), push);
}

#[test]
fn blocked_browser_hosts_round_trip_and_bad_lists_are_refused() {
    let file: HostSettingsFile = serde_json::from_value(
        json!({"version": 1, "settings": {"blockedBrowserHosts": ["Example.COM", "example.com:443", "b.org"]}}),
    )
    .unwrap();
    assert_eq!(
        file.settings.blocked_browser_hosts,
        vec!["example.com", "b.org"]
    );
    assert!(HostSettings::default().blocked_browser_hosts.is_empty());
    let frame: ClientFrame = serde_json::from_value(json!({
        "type": "update_settings", "reqId": "r1", "clientRequestId": "c1",
        "blockedBrowserHosts": ["news.example.com"]
    }))
    .unwrap();
    match frame {
        ClientFrame::UpdateSettings {
            blocked_browser_hosts,
            ..
        } => {
            assert_eq!(
                blocked_browser_hosts,
                Some(vec!["news.example.com".to_owned()])
            )
        }
        other => panic!("unexpected frame {other:?}"),
    }
    for bad in [json!(null), json!(["https://example.com/"]), json!(["a b"])] {
        let refused = serde_json::from_value::<ClientFrame>(json!({
            "type": "update_settings", "reqId": "r2", "clientRequestId": "c2", "blockedBrowserHosts": bad
        }));
        assert!(refused.is_err(), "{bad}");
    }
}

#[test]
fn browser_capture_redaction_defaults_to_skip_localhost_and_refuses_unknown_updates() {
    use goat2_contracts::browser_capture_redaction::BrowserCaptureRedaction as Mode;
    assert_eq!(
        HostSettings::default().browser_capture_redaction,
        Mode::SkipLocalhost
    );
    let read = |settings: serde_json::Value| {
        serde_json::from_value::<HostSettingsFile>(json!({"version": 1, "settings": settings}))
            .unwrap()
            .settings
    };
    assert_eq!(
        read(json!({"goatBotAlerts": "off"})).browser_capture_redaction,
        Mode::SkipLocalhost,
        "a settings file from before the setting"
    );
    for (wire, mode) in [
        ("all", Mode::All),
        ("skip-localhost", Mode::SkipLocalhost),
        ("off", Mode::Off),
    ] {
        let settings = read(json!({"browserCaptureRedaction": wire}));
        assert_eq!(settings.browser_capture_redaction, mode);
        assert_eq!(
            serde_json::to_value(settings).unwrap()["browserCaptureRedaction"],
            json!(wire)
        );
    }
    let unknown = read(json!({"browserCaptureRedaction": "some-later-mode"}));
    assert_eq!(
        unknown.browser_capture_redaction,
        Mode::All,
        "screens everything"
    );

    let update = |value: serde_json::Value| {
        serde_json::from_value::<ClientFrame>(json!({
            "type": "update_settings", "reqId": "r1", "clientRequestId": "c1",
            "browserCaptureRedaction": value
        }))
    };
    match update(json!("off")).unwrap() {
        ClientFrame::UpdateSettings {
            browser_capture_redaction,
            ..
        } => assert_eq!(browser_capture_redaction, Some(Mode::Off)),
        other => panic!("unexpected frame {other:?}"),
    }
    for bad in [json!(null), json!("none"), json!(false)] {
        assert!(update(bad.clone()).is_err(), "{bad}");
    }
}
