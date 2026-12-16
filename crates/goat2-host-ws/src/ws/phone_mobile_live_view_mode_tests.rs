//! Phone router tests.
use super::*;
use serde_json::json;

fn frame(value: serde_json::Value) -> ClientFrame {
    serde_json::from_value(value).expect("decode frame")
}

#[test]
fn switch_values_parse_with_browser_view_default_and_fail_closed() {
    assert_eq!(MobileLiveView::parse(None), MobileLiveView::BrowserView);
    assert_eq!(MobileLiveView::parse(Some("")), MobileLiveView::BrowserView);
    assert_eq!(
        MobileLiveView::parse(Some("browser")),
        MobileLiveView::BrowserView
    );
    for on in ["1", "true", "YES", " on ", "full"] {
        assert_eq!(
            MobileLiveView::parse(Some(on)),
            MobileLiveView::Full,
            "{on}"
        );
    }
    for off in ["0", "false", "no", "off", "maybe"] {
        assert_eq!(
            MobileLiveView::parse(Some(off)),
            MobileLiveView::Off,
            "{off}"
        );
    }
}

#[test]
fn default_mode_lets_phones_watch_and_drive_browser_tabs_only() {
    let services = PhoneServices::default();
    let caps = phone_mesh_hello_for_mode(&services, MobileLiveView::BrowserView).capabilities;
    // Owner 2026-12-16: the owner's phone watches and drives browser tabs by default.
    for present in ["browser_preview_frames", "live_view_control"] {
        assert!(caps.contains(&present.to_owned()), "{present}");
    }
    for absent in ["preview_frames", "desktop_live_view_control"] {
        assert!(!caps.contains(&absent.to_owned()), "{absent}");
    }
    let browser = frame(
        json!({"type": "subscribe_preview_frames", "subId": "s1", "threadId": "t-1", "surface": "browser", "tabId": "tab-1"}),
    );
    let desktop = frame(
        json!({"type": "subscribe_preview_frames", "subId": "s2", "threadId": "t-1", "surface": "desktop"}),
    );
    let unspecified =
        frame(json!({"type": "subscribe_preview_frames", "subId": "s3", "threadId": "t-1"}));
    let take = frame(
        json!({"type": "live_view_take_control", "reqId": "r1", "clientRequestId": "c1", "threadId": "t-1", "surface": "browser", "tabId": "tab-1"}),
    );
    let mode = MobileLiveView::BrowserView;
    assert!(mode.admits(&browser));
    assert!(!mode.admits(&desktop));
    assert!(
        !mode.admits(&unspecified),
        "an unspecified surface means desktop"
    );
    assert!(mode.admits(&take));
    assert!(MobileLiveView::Full.admits(&desktop) && MobileLiveView::Full.admits(&take));
    assert!(!MobileLiveView::Off.admits(&take));
    assert!(!MobileLiveView::Off.admits(&browser));
    assert!(
        phone_mesh_hello_for_mode(&services, MobileLiveView::Off)
            .capabilities
            .iter()
            .all(|cap| !cap.contains("preview") && !cap.contains("live_view"))
    );

    // Paired phones (account_verified=false) are ALWAYS refused live_view_navigate (Rule 6),
    // even under MobileLiveView::Full.
    let nav = frame(json!({
        "type": "live_view_navigate",
        "reqId": "r-nav",
        "clientRequestId": "c-nav",
        "threadId": "t-1",
        "url": "https://example.com"
    }));
    let take_desktop = frame(json!({
        "type": "live_view_take_control",
        "reqId": "r-d",
        "clientRequestId": "c-d",
        "threadId": "t-1",
        "surface": "desktop"
    }));
    assert!(!MobileLiveView::Full.admits(&nav));
    assert!(!MobileLiveView::Full.admits_for_client(&nav, false));
    assert!(MobileLiveView::BrowserView.admits_for_client(&take, false));
    assert!(!MobileLiveView::BrowserView.admits(&take_desktop));
    assert!(!MobileLiveView::BrowserView.admits_for_client(&take_desktop, false));
    assert!(!MobileLiveView::BrowserView.admits_for_client(&nav, false));

    // Account-verified hosted web under BrowserView is admitted for browser control & navigate,
    // NOT desktop CUA, and Off still blocks everything.
    assert!(MobileLiveView::BrowserView.admits_for_client(&nav, true));
    assert!(MobileLiveView::BrowserView.admits_for_client(&take, true));
    assert!(!MobileLiveView::BrowserView.admits_for_client(&take_desktop, true));
    assert!(!MobileLiveView::Off.admits_for_client(&nav, true));
    assert!(!MobileLiveView::Off.admits_for_client(&take, true));
}

#[test]
fn account_join_answer_is_strictly_local_ui_only() {
    let approve = frame(json!({
        "type": "account_join_answer",
        "reqId": "r-acct-1",
        "clientRequestId": "c-acct-1",
        "id": "8D65 E213",
        "accept": true
    }));
    let deny = frame(json!({
        "type": "account_join_answer",
        "reqId": "r-acct-2",
        "clientRequestId": "c-acct-2",
        "id": "8D65 E213",
        "accept": false
    }));
    assert_eq!(phone_frame_policy(&approve), PhoneFramePolicy::LocalUiOnly);
    assert_eq!(phone_frame_policy(&deny), PhoneFramePolicy::LocalUiOnly);
    assert!(!phone_frame_allowed(&approve));
    assert!(!phone_frame_allowed(&deny));
}

#[test]
fn phone_update_settings_allows_only_notification_fields_under_settings_write() {
    let notif_only = frame(json!({
        "type": "update_settings",
        "reqId": "r-n1",
        "clientRequestId": "c-n1",
        "notifications": {
            "turnCompleteMode": "long_only",
            "phoneOnlyWhenAway": true,
            "awayAfterSecs": 45,
            "heldEscalationSecs": 30,
            "muteExemptNeedsYou": true
        }
    }));
    assert_eq!(
        phone_frame_policy(&notif_only),
        PhoneFramePolicy::Scope("settings:write")
    );

    let bot_alerts_only = frame(json!({
        "type": "update_settings",
        "reqId": "r-n2",
        "clientRequestId": "c-n2",
        "goatBotAlerts": "needs_you"
    }));
    assert_eq!(
        phone_frame_policy(&bot_alerts_only),
        PhoneFramePolicy::Scope("settings:write")
    );

    // The phone's composer switch: prompt suggestions on this machine, alone or with notifications.
    for suggestions in [
        json!({"type": "update_settings", "reqId": "r-p1", "clientRequestId": "c-p1", "promptSuggestions": false}),
        json!({
            "type": "update_settings",
            "reqId": "r-p2",
            "clientRequestId": "c-p2",
            "promptSuggestions": true,
            "notifications": {"turnCompleteMode": "off"}
        }),
    ] {
        assert_eq!(
            phone_frame_policy(&frame(suggestions.clone())),
            PhoneFramePolicy::Scope("settings:write"),
            "must allow {suggestions}"
        );
    }

    // Empty frame, remote machine target, and mixed frames stay LocalUiOnly.
    for blocked in [
        json!({"type": "update_settings", "reqId": "r-e", "clientRequestId": "c-e"}),
        json!({
            "type": "update_settings",
            "reqId": "r-pm",
            "clientRequestId": "c-pm",
            "promptSuggestions": false,
            "machine": {"nodeId": "node-1", "name": "Mac Studio"}
        }),
        json!({
            "type": "update_settings",
            "reqId": "r-pf",
            "clientRequestId": "c-pf",
            "promptSuggestions": true,
            "finalConfirm": true
        }),
        json!({
            "type": "update_settings",
            "reqId": "r-m",
            "clientRequestId": "c-m",
            "notifications": {"turnCompleteMode": "off"},
            "machine": {"nodeId": "node-1", "name": "Mac Studio"}
        }),
        json!({
            "type": "update_settings",
            "reqId": "r-cua",
            "clientRequestId": "c-cua",
            "notifications": {"turnCompleteMode": "off"},
            "computerUseEnabled": false
        }),
        json!({
            "type": "update_settings",
            "reqId": "r-rla",
            "clientRequestId": "c-rla",
            "notifications": {"turnCompleteMode": "off"},
            "remoteLiveAccess": {"desktop": "off"}
        }),
        json!({
            "type": "update_settings",
            "reqId": "r-po",
            "clientRequestId": "c-po",
            "notifications": {"turnCompleteMode": "off"},
            "providerOrder": ["codex"]
        }),
        json!({
            "type": "update_settings",
            "reqId": "r-amp",
            "clientRequestId": "c-amp",
            "notifications": {"turnCompleteMode": "off"},
            "allowedModelProviders": ["codex"]
        }),
        json!({
            "type": "update_settings",
            "reqId": "r-amp-only",
            "clientRequestId": "c-amp-only",
            "allowedModelProviders": ["codex"]
        }),
    ] {
        assert_eq!(
            phone_frame_policy(&frame(blocked.clone())),
            PhoneFramePolicy::LocalUiOnly,
            "must deny {blocked}"
        );
    }

    let presence = frame(json!({
        "type": "set_client_presence",
        "seq": 1,
        "deviceKind": "mobile",
        "focused": true,
        "visible": true,
        "voiceActive": false,
        "bannersDeliverable": true
    }));
    assert_eq!(
        phone_frame_policy(&presence),
        PhoneFramePolicy::SessionControl
    );
}

/// #5921: the person can change memory and Dreaming choices from the phone, on this machine only, and
/// revoke Dreaming provider consent there. The Dreaming model, sync and the semantic index stay local.
#[test]
fn phone_update_settings_allows_memory_and_dreaming_choices_under_settings_write() {
    for allowed in [
        json!({"type": "update_settings", "reqId": "r-me", "clientRequestId": "c-me", "memoryEnabled": false}),
        json!({"type": "update_settings", "reqId": "r-mr", "clientRequestId": "c-mr", "memoryEpisodicRetention": "30d"}),
        json!({"type": "update_settings", "reqId": "r-md", "clientRequestId": "c-md", "memoryDreamEnabled": false}),
        json!({"type": "update_settings", "reqId": "r-ml", "clientRequestId": "c-ml", "memoryDreamRequireL1Approval": true}),
        json!({"type": "update_settings", "reqId": "r-mp", "clientRequestId": "c-mp", "memoryDreamAuthorizedProviders": []}),
        json!({"type": "update_settings", "reqId": "r-mp2", "clientRequestId": "c-mp2", "memoryDreamAuthorizedProviders": ["codex"]}),
        json!({
            "type": "update_settings",
            "reqId": "r-mix",
            "clientRequestId": "c-mix",
            "memoryDreamEnabled": true,
            "notifications": {"turnCompleteMode": "off"}
        }),
    ] {
        let decoded = frame(allowed.clone());
        assert_eq!(
            phone_frame_policy(&decoded),
            PhoneFramePolicy::Scope("settings:write"),
            "must allow {allowed}"
        );
        assert!(
            !phone_frame_allowed_for_scopes(
                &decoded,
                &["orchestration:read", "orchestration:operate"]
            ),
            "needs settings:write: {allowed}"
        );
        assert!(
            phone_frame_allowed_for_scopes(&decoded, &["settings:write"]),
            "{allowed}"
        );
        assert!(
            !temporary_web_frame_allowed(&decoded),
            "temporary web stays read-only: {allowed}"
        );
    }

    for blocked in [
        json!({
            "type": "update_settings",
            "reqId": "r-mm",
            "clientRequestId": "c-mm",
            "memoryDreamEnabled": false,
            "machine": {"nodeId": "node-1", "name": "Mac Studio"}
        }),
        json!({"type": "update_settings", "reqId": "r-ms", "clientRequestId": "c-ms", "memorySyncEnabled": false}),
        json!({"type": "update_settings", "reqId": "r-mse", "clientRequestId": "c-mse", "memorySemanticEnabled": true}),
        json!({"type": "update_settings", "reqId": "r-mdm", "clientRequestId": "c-mdm", "memoryDreamModel": {"mode": "auto"}}),
        json!({
            "type": "update_settings",
            "reqId": "r-mx",
            "clientRequestId": "c-mx",
            "memoryEnabled": true,
            "memorySyncEnabled": true
        }),
        json!({
            "type": "update_settings",
            "reqId": "r-mcu",
            "clientRequestId": "c-mcu",
            "memoryDreamAuthorizedProviders": ["codex"],
            "computerUseEnabled": true
        }),
    ] {
        assert_eq!(
            phone_frame_policy(&frame(blocked.clone())),
            PhoneFramePolicy::LocalUiOnly,
            "must deny {blocked}"
        );
    }
}

#[test]
fn phone_hello_lists_memory_settings_for_paired_phones_only() {
    let services = PhoneServices::default();
    let caps = phone_hello_for(&services, false, false).capabilities;
    assert!(
        caps.iter().any(|c| c == PHONE_CAP_MEMORY_SETTINGS),
        "{caps:?}"
    );
    // Temporary web sessions are read-only and advertise nothing.
    assert!(
        !phone_mesh_hello()
            .capabilities
            .iter()
            .any(|c| c == PHONE_CAP_MEMORY_SETTINGS)
    );
}
