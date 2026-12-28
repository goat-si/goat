//! Phone router tests.
use super::*;
use serde_json::json;

fn frame(value: serde_json::Value) -> ClientFrame {
    serde_json::from_value(value).expect("decode frame")
}

#[test]
fn switch_values_parse_with_full_default_and_fail_closed() {
    // Owner mandate 2026-12-16: a paired phone is the owner's own device and sees and controls
    // everything by default; the switch only narrows it.
    assert_eq!(MobileLiveView::parse(None), MobileLiveView::Full);
    assert_eq!(MobileLiveView::parse(Some("")), MobileLiveView::Full);
    assert_eq!(MobileLiveView::parse(Some("  ")), MobileLiveView::Full);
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
fn default_mode_lets_paired_phones_watch_and_control_browser_and_desktop() {
    let services = PhoneServices::default();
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
    let take_desktop = frame(json!({
        "type": "live_view_take_control",
        "reqId": "r-d",
        "clientRequestId": "c-d",
        "threadId": "t-1",
        "surface": "desktop"
    }));
    let release_desktop = frame(json!({
        "type": "live_view_release_control",
        "reqId": "r-rd",
        "clientRequestId": "c-rd",
        "threadId": "t-1",
        "surface": "desktop"
    }));
    let input_desktop = frame(json!({
        "type": "live_view_input",
        "reqId": "r-id",
        "threadId": "t-1",
        "surface": "desktop",
        "event": {"type": "text", "text": "hunter2"}
    }));
    let input_browser = frame(json!({
        "type": "live_view_input",
        "reqId": "r-ib",
        "threadId": "t-1",
        "surface": "browser",
        "tabId": "tab-1",
        "event": {"type": "text", "text": "hunter2"}
    }));
    let nav = frame(json!({
        "type": "live_view_navigate",
        "reqId": "r-nav",
        "clientRequestId": "c-nav",
        "threadId": "t-1",
        "url": "https://example.com"
    }));
    let live_view_frames = [
        &browser,
        &desktop,
        &unspecified,
        &take,
        &take_desktop,
        &release_desktop,
        &input_desktop,
        &input_browser,
        &nav,
    ];

    // The default (switch unset) is Full: every live-view frame is admitted for a paired phone,
    // desktop (computer use) frames, takeover, input and browser navigation included.
    let default_mode = MobileLiveView::parse(None);
    assert_eq!(default_mode, MobileLiveView::Full);
    for f in live_view_frames {
        assert!(default_mode.admits(f), "default must admit {f:?}");
    }
    let caps = phone_mesh_hello_for_mode(&services, default_mode).capabilities;
    for cap in [
        "preview_frames",
        "browser_preview_frames",
        "live_view_control",
        "desktop_live_view_control",
    ] {
        assert!(
            caps.contains(&cap.to_owned()),
            "default must advertise {cap}"
        );
    }

    // GOAT2_MOBILE_LIVE_VIEW=browser: browser view, control and navigation; no desktop.
    let browser_only = MobileLiveView::parse(Some("browser"));
    for f in [&browser, &take, &input_browser, &nav] {
        assert!(browser_only.admits(f), "browser mode must admit {f:?}");
    }
    for f in [
        &desktop,
        &unspecified,
        &take_desktop,
        &release_desktop,
        &input_desktop,
    ] {
        assert!(!browser_only.admits(f), "browser mode must refuse {f:?}");
    }
    let caps = phone_mesh_hello_for_mode(&services, browser_only).capabilities;
    assert!(caps.contains(&"browser_preview_frames".to_owned()));
    assert!(caps.contains(&"live_view_control".to_owned()));
    assert!(!caps.contains(&"preview_frames".to_owned()));
    assert!(!caps.contains(&"desktop_live_view_control".to_owned()));

    // GOAT2_MOBILE_LIVE_VIEW=0 still turns phone live view off entirely.
    let off = MobileLiveView::parse(Some("0"));
    assert_eq!(off, MobileLiveView::Off);
    for f in live_view_frames {
        assert!(!off.admits(f), "off must refuse {f:?}");
    }
    assert!(
        phone_mesh_hello_for_mode(&services, off)
            .capabilities
            .iter()
            .all(|cap| !cap.contains("preview") && !cap.contains("live_view"))
    );

    // Frames that are not live view are untouched by the switch.
    let presence = frame(json!({
        "type": "set_client_presence",
        "seq": 1,
        "deviceKind": "mobile",
        "focused": true,
        "visible": true,
        "voiceActive": false,
        "bannersDeliverable": true
    }));
    assert!(off.admits(&presence));

    // Takeover, input and navigation still need orchestration:operate on top of admission.
    for f in [&take_desktop, &input_desktop, &nav] {
        assert!(
            !phone_frame_allowed_for_scopes(f, &["orchestration:read"]),
            "{f:?}"
        );
        assert!(
            phone_frame_allowed_for_scopes(f, &["orchestration:operate"]),
            "{f:?}"
        );
    }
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
fn phone_keeps_remote_bot_creation_and_machine_edits_on_the_desktop() {
    let machine = json!({"nodeId":"node-1","name":"Mac Studio"});
    let mut create: serde_json::Value = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/client_frame/create_bot.json"
    ))
    .unwrap();
    create["machine"] = machine.clone();
    let mut update = json!({"type":"update_bot","reqId":"r","clientRequestId":"c","botId":"goat","defaultWorkMachineId":"node-1"});
    assert_ne!(
        phone_frame_policy(&frame(update.clone())),
        PhoneFramePolicy::LocalUiOnly
    );
    update["machine"] = machine;
    for remote in [create, update] {
        assert_eq!(
            phone_frame_policy(&frame(remote)),
            PhoneFramePolicy::LocalUiOnly
        );
    }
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
        json!({"type":"update_settings","reqId":"r","clientRequestId":"c","defaultExecutionMachine":"hub"}),
        json!({"type":"update_settings","reqId":"r","clientRequestId":"c","vaultFenceEnabled":true}),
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
        json!({"type":"update_settings","reqId":"r","clientRequestId":"c","defaultExecutionMachine":"hub",
            "machine":{"nodeId":"node-1","name":"Mac Studio"}}),
        json!({"type":"update_settings","reqId":"r","clientRequestId":"c","vaultFenceEnabled":true,
            "machine":{"nodeId":"node-1","name":"Mac Studio"}}),
        json!({"type":"update_settings","reqId":"r","clientRequestId":"c","vaultFenceEnabled":true,
            "cuaStrictInputGuards":false}),
        json!({"type":"update_settings","reqId":"r","clientRequestId":"c","enforceWorkspaceTransferInFullAccess":true}),
        json!({"type":"update_settings","reqId":"r","clientRequestId":"c","enforceWorkspaceTransferInFullAccess":false,
            "promptSuggestions":true}),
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
    assert!(
        caps.iter().any(|c| c == PHONE_CAP_MODEL_FAVORITES),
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
