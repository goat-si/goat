use goat2_contracts::{
    ClientFrame, ComputerUsePlatform, DesktopAppEntry, DesktopAppWindow, DesktopAppsListing,
    DesktopAppsUnavailableReason, HostFrame, MAX_DESKTOP_APP_ALIASES, MAX_DESKTOP_APP_WINDOWS,
    MAX_DESKTOP_APPS, codegen,
};
use serde_json::{Value, json};

#[test]
fn list_desktop_apps_is_closed_and_rejects_unknown_fields_and_null_thread_id() {
    let schema = codegen::schema_value::<ClientFrame>();
    let validator = jsonschema::validator_for(&schema).unwrap();

    for frame in [
        json!({"type": "list_desktop_apps", "reqId": "r", "clientRequestId": "c"}),
        json!({"type": "list_desktop_apps", "reqId": "r", "clientRequestId": "c", "threadId": "thread-1"}),
    ] {
        assert!(validator.is_valid(&frame), "schema rejected {frame}");
        let parsed: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
    }

    // Unknown field must be rejected with fixed error without echoing input.
    let extra = json!({
        "type": "list_desktop_apps",
        "reqId": "r",
        "clientRequestId": "c",
        "secretExtraKey": "secretExtraValue"
    });
    assert!(!validator.is_valid(&extra));
    let err = serde_json::from_value::<ClientFrame>(extra)
        .unwrap_err()
        .to_string();
    assert_eq!(err, "invalid client frame");
    assert!(!err.contains("secretExtra"));

    // Explicit null threadId must be rejected (absent-only).
    let null_tid = json!({
        "type": "list_desktop_apps",
        "reqId": "r",
        "clientRequestId": "c",
        "threadId": null
    });
    assert!(!validator.is_valid(&null_tid));
    assert!(serde_json::from_value::<ClientFrame>(null_tid).is_err());
}

#[test]
fn desktop_apps_listing_enforces_bounds_and_deny_unknown_fields() {
    let schema = codegen::schema_value::<DesktopAppsListing>();
    let validator = jsonschema::validator_for(&schema).unwrap();

    let valid = json!({
        "platform": "macos",
        "computerUseEnabled": true,
        "windowTitlesAvailable": true,
        "unavailableReason": "permissions_needed",
        "threadId": "thread-1",
        "apps": [
            {
                "id": "com.apple.Notes",
                "name": "메모",
                "bundleId": "com.apple.Notes",
                "path": "/System/Applications/Notes.app",
                "aliases": ["메모", "Notes", "com.apple.Notes"],
                "running": true,
                "frontmost": true,
                "installed": true,
                "alwaysAllowed": true,
                "pid": 123,
                "lastUsedAt": "2026-12-01T14:00:00Z",
                "useCount": 19,
                "windows": [
                    { "windowId": 42, "title": "Main Window" }
                ]
            }
        ]
    });
    assert!(validator.is_valid(&valid));
    let parsed: DesktopAppsListing = serde_json::from_value(valid.clone()).unwrap();
    assert_eq!(
        parsed.unavailable_reason,
        Some(DesktopAppsUnavailableReason::PermissionsNeeded)
    );
    assert_eq!(serde_json::to_value(&parsed).unwrap(), valid);

    // Unknown field rejected on listing, entry, and window.
    let mut bad_listing = valid.clone();
    bad_listing["extra"] = json!(true);
    assert!(serde_json::from_value::<DesktopAppsListing>(bad_listing).is_err());

    let mut bad_entry = valid.clone();
    bad_entry["apps"][0]["extra"] = json!(1);
    assert!(serde_json::from_value::<DesktopAppsListing>(bad_entry).is_err());

    let mut bad_window = valid.clone();
    bad_window["apps"][0]["windows"][0]["extra"] = json!("x");
    assert!(serde_json::from_value::<DesktopAppsListing>(bad_window).is_err());

    // Unsafe u64 windowId and useCount rejected.
    let mut unsafe_wid = valid.clone();
    unsafe_wid["apps"][0]["windows"][0]["windowId"] = json!(9_007_199_254_740_992u64);
    assert!(!validator.is_valid(&unsafe_wid));
    assert!(serde_json::from_value::<DesktopAppsListing>(unsafe_wid).is_err());

    let mut unsafe_count = valid.clone();
    unsafe_count["apps"][0]["useCount"] = json!(9_007_199_254_740_992u64);
    assert!(!validator.is_valid(&unsafe_count));
    assert!(serde_json::from_value::<DesktopAppsListing>(unsafe_count).is_err());

    // Invalid lastUsedAt timestamp rejected.
    let mut bad_ts = valid.clone();
    bad_ts["apps"][0]["lastUsedAt"] = json!("not-a-timestamp");
    assert!(serde_json::from_value::<DesktopAppsListing>(bad_ts).is_err());

    // Untrimmed or control-char names rejected.
    let mut padded_name = valid.clone();
    padded_name["apps"][0]["name"] = json!(" Safari ");
    assert!(serde_json::from_value::<DesktopAppsListing>(padded_name).is_err());

    let mut newline_title = valid.clone();
    newline_title["apps"][0]["windows"][0]["title"] = json!("Line1\nLine2");
    assert!(serde_json::from_value::<DesktopAppsListing>(newline_title).is_err());

    // Explicit null on optional fields rejected.
    for field in ["bundleId", "path", "pid", "lastUsedAt", "useCount"] {
        let mut null_opt = valid.clone();
        null_opt["apps"][0][field] = Value::Null;
        assert!(
            serde_json::from_value::<DesktopAppsListing>(null_opt).is_err(),
            "{field} must reject null"
        );
    }
    let mut null_reason = valid.clone();
    null_reason["unavailableReason"] = Value::Null;
    assert!(serde_json::from_value::<DesktopAppsListing>(null_reason).is_err());

    // Writer checks caps on apps, aliases, and windows.
    let mut listing = DesktopAppsListing {
        platform: ComputerUsePlatform::Macos,
        computer_use_enabled: true,
        window_titles_available: false,
        unavailable_reason: None,
        thread_id: None,
        apps: (0..=MAX_DESKTOP_APPS)
            .map(|i| DesktopAppEntry {
                id: format!("com.example.app{i}"),
                name: format!("App {i}"),
                bundle_id: None,
                path: None,
                icon_url: None,
                aliases: Vec::new(),
                running: false,
                frontmost: false,
                installed: true,
                always_allowed: false,
                pid: None,
                last_used_at: None,
                use_count: None,
                windows: Vec::new(),
            })
            .collect(),
    };
    assert!(serde_json::to_value(&listing).is_err());
    listing.apps.truncate(1);
    listing.apps[0].aliases = (0..=MAX_DESKTOP_APP_ALIASES)
        .map(|i| format!("Alias {i}"))
        .collect();
    assert!(serde_json::to_value(&listing).is_err());
    listing.apps[0].aliases.clear();
    listing.apps[0].windows = (0..=MAX_DESKTOP_APP_WINDOWS)
        .map(|i| DesktopAppWindow {
            window_id: i as u64 + 1,
            title: format!("Window {i}"),
        })
        .collect();
    assert!(serde_json::to_value(&listing).is_err());
}

#[test]
fn command_result_desktop_apps_and_host_status_flag_round_trip() {
    let frame = json!({
        "type": "command_result",
        "reqId": "r",
        "ok": true,
        "value": {
            "desktopApps": {
                "platform": "macos",
                "computerUseEnabled": false,
                "windowTitlesAvailable": false,
                "unavailableReason": "computer_use_disabled",
                "apps": []
            }
        }
    });
    let parsed: HostFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), frame);

    let mut null_result = frame;
    null_result["value"]["desktopApps"] = Value::Null;
    assert!(serde_json::from_value::<HostFrame>(null_result).is_err());
}

#[test]
fn native_app_icon_url_frame_and_icon_url_field_validate_strictly() {
    for app in [
        json!({ "_tag": "app-path", "path": "/Applications/Safari.app" }),
        json!({ "_tag": "bundle-id", "bundleId": "com.apple.Safari" }),
        json!({ "_tag": "app-id", "appId": "com.apple.Safari" }),
        json!({ "_tag": "display-name", "displayName": "Safari" }),
    ] {
        let frame = json!({
            "type": "native_app_icon_url",
            "reqId": "r1",
            "clientRequestId": "c1",
            "app": app,
        });
        let parsed: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
    }

    // Invalid bundle/app ids, display names with slashes, unknown fields are rejected
    for bad_app in [
        json!({ "_tag": "bundle-id", "bundleId": "com.apple/Safari" }),
        json!({ "_tag": "app-id", "appId": "../etc/passwd" }),
        json!({ "_tag": "display-name", "displayName": "bad/name" }),
        json!({ "_tag": "app-path", "path": "" }),
        json!({ "_tag": "bundle-id", "bundleId": "com.apple.Safari", "extra": true }),
    ] {
        let frame = json!({
            "type": "native_app_icon_url",
            "reqId": "r1",
            "clientRequestId": "c1",
            "app": bad_app,
        });
        assert!(serde_json::from_value::<ClientFrame>(frame).is_err());
    }

    // DesktopAppEntry iconUrl accepts relative /api/assets/... and data:image/png;base64,...
    let valid_entry = json!({
        "id": "com.apple.Safari",
        "name": "Safari",
        "path": "/Applications/Safari.app",
        "iconUrl": "/api/assets/abcdef0123456789/native-app-icon.png",
        "running": true,
        "frontmost": false,
        "installed": true,
        "alwaysAllowed": false
    });
    let parsed_entry: DesktopAppEntry = serde_json::from_value(valid_entry.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed_entry).unwrap(), valid_entry);

    // Rejects javascript:, http:, null, or traversal in iconUrl
    for bad_url in [
        json!("javascript:alert(1)"),
        json!("https://evil.example/icon.png"),
        json!("/api/assets/../secret.png"),
        json!("data:image/svg+xml;base64,PHN2Zz4="),
        Value::Null,
    ] {
        let mut bad_entry = valid_entry.clone();
        bad_entry["iconUrl"] = bad_url;
        assert!(serde_json::from_value::<DesktopAppEntry>(bad_entry).is_err());
    }
}
