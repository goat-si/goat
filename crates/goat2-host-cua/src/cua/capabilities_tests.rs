use std::collections::{HashMap, HashSet};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use cua_driver_contract::notifications::{
    DismissNotificationInput, ListNotificationsInput, ListNotificationsOutput,
    NotificationActionInput, NotificationActionSpec, NotificationIdentity, NotificationRecord,
    WaitNotificationInput, WaitNotificationOutput,
};
use cua_driver_contract::rich_paste::{
    ClipboardWriteRichInput, MAX_RICH_PASTE_BYTES, RICH_PASTE_TOO_LARGE_CODE, RichPasteFormat,
    RichPasteRequest,
};
use cua_driver_contract::{COMPUTER_DENYLIST_REFUSED_CODE, ScrollBy, ToolInput};
use rmcp::ServiceExt;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

use super::capabilities::{
    DriverCapabilities, MAX_CALIBRATED_SCROLL_AMOUNT, MAX_HOST_WAIT_NOTIFICATION_MS,
    MAX_NOTIFICATION_BODY_PREVIEW_BYTES, ScrollCalibration, V0792_CAPABILITIES_MIN_DRIVER_VERSION,
    V0792ManifestOptIn, WAIT_FOR_WINDOW_SETTLE_TOOL, capability_manifest_with_v0792_opt_in,
    clamp_wait_notification_input, filter_and_redact_notifications,
    filter_wait_notification_output, should_prefer_native_auto_settle,
    validate_and_build_rich_paste, validate_dismiss_notification_input,
    validate_notification_action_input, validate_notification_filter_app,
};
use super::desktop::settle::WindowSettleOptions;
use super::driver::{CuaDriver, CuaError, McpSessionFlags, ToolParamSupport};
use super::manifest::{AdmittedApp, capability_manifest, manifest_allows_tool};

fn sample_identity(app_id: Option<&str>, app_name: Option<&str>) -> NotificationIdentity {
    NotificationIdentity {
        notification_id: "notif-1".into(),
        app_id: app_id.map(str::to_owned),
        app_name: app_name.map(str::to_owned),
        title: "Build finished".into(),
        body_digest: "sha256:deadbeef".into(),
        posted_at_ms: Some(1_700_000_000_000),
    }
}

fn full_v0792_advertised_map() -> HashMap<String, HashSet<String>> {
    let mut map = HashMap::new();
    map.insert(
        ClipboardWriteRichInput::TOOL_NAME.into(),
        ["html", "markdown", "plain_fallback", "session"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
    );
    map.insert(
        ListNotificationsInput::TOOL_NAME.into(),
        ["app_id", "title_contains", "limit", "session"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
    );
    map.insert(
        WaitNotificationInput::TOOL_NAME.into(),
        [
            "app_id",
            "title_contains",
            "timeout_ms",
            "poll_interval_ms",
            "session",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
    );
    map.insert(
        NotificationActionInput::TOOL_NAME.into(),
        ["identity", "action_id", "session"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
    );
    map.insert(
        DismissNotificationInput::TOOL_NAME.into(),
        ["identity", "session"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
    );
    map.insert(
        WAIT_FOR_WINDOW_SETTLE_TOOL.into(),
        ["pid", "window_id", "quiet_ms", "timeout_ms"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
    );
    map.insert(
        "scroll".into(),
        ["x", "y", "direction", "by", "amount", "scroll_calibration"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
    );
    map
}

#[test]
fn capability_negotiation_fails_closed_on_older_or_malformed_versions() {
    let tools = full_v0792_advertised_map();
    for version in [
        "",
        "not-a-semver",
        "0.73.1-goat.15",
        "0.79.1-goat.9",
        "0.79.2-goat.0",
    ] {
        assert_eq!(
            DriverCapabilities::negotiate(version, &tools),
            DriverCapabilities::default(),
            "version {version:?} must fail closed"
        );
    }

    let caps = DriverCapabilities::negotiate(V0792_CAPABILITIES_MIN_DRIVER_VERSION, &tools);
    assert!(caps.rich_paste);
    assert!(caps.notifications_read);
    assert!(caps.notifications_wait);
    assert!(caps.notifications_action);
    assert!(caps.notifications_dismiss);
    assert!(caps.auto_settle);
    assert!(caps.native_wait_for_window_settle);
    assert!(caps.scroll_calibration);
    assert_eq!(caps.scroll_calibration_param, Some("scroll_calibration"));

    // Missing scroll_calibration / calibrated property keeps scroll_calibration false even on 0.79.2.
    let mut no_cal = tools.clone();
    no_cal.insert(
        "scroll".into(),
        ["x", "y", "direction", "by", "amount"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
    );
    let caps_no_cal = DriverCapabilities::negotiate("0.79.2-goat.1", &no_cal);
    assert!(!caps_no_cal.scroll_calibration);
    assert_eq!(caps_no_cal.scroll_calibration_param, None);
}

#[test]
fn rich_paste_validation_enforces_limits_restore_clipboard_and_zero_payload_echo() {
    let ok_html = RichPasteRequest {
        format: RichPasteFormat::Html,
        content: "<b>Hello</b>".into(),
        plain_fallback: Some("Hello".into()),
        restore_clipboard: false,
    };
    let built = validate_and_build_rich_paste(&ok_html, Some("sess-1")).unwrap();
    assert_eq!(built.html.as_deref(), Some("<b>Hello</b>"));
    assert_eq!(built.markdown, None);
    assert_eq!(built.plain_fallback.as_deref(), Some("Hello"));
    assert_eq!(built.session.as_deref(), Some("sess-1"));

    let ok_md = RichPasteRequest {
        format: RichPasteFormat::Markdown,
        content: "# Title".into(),
        plain_fallback: None,
        restore_clipboard: false,
    };
    let built_md = validate_and_build_rich_paste(&ok_md, None).unwrap();
    assert_eq!(built_md.html, None);
    assert_eq!(built_md.markdown.as_deref(), Some("# Title"));

    // restore_clipboard: true must fail closed rather than silently dropping the privacy contract.
    let restore_req = RichPasteRequest {
        format: RichPasteFormat::Markdown,
        content: "secret-note".into(),
        plain_fallback: None,
        restore_clipboard: true,
    };
    let err = validate_and_build_rich_paste(&restore_req, None).unwrap_err();
    assert!(matches!(err, CuaError::Invalid { .. }));
    assert!(!err.to_string().contains("secret-note"));

    // Empty content fails closed.
    let empty_req = RichPasteRequest {
        format: RichPasteFormat::Html,
        content: String::new(),
        plain_fallback: None,
        restore_clipboard: false,
    };
    assert!(matches!(
        validate_and_build_rich_paste(&empty_req, None),
        Err(CuaError::Invalid { .. })
    ));

    // >1 MiB payload returns RICH_PASTE_TOO_LARGE_CODE without echoing any secret bytes.
    let secret_marker = "TOP_SECRET_CREDENTIAL_MARKER_999";
    let mut huge = secret_marker.to_owned();
    huge.push_str(&"x".repeat(MAX_RICH_PASTE_BYTES));
    let oversized = RichPasteRequest {
        format: RichPasteFormat::Html,
        content: huge,
        plain_fallback: None,
        restore_clipboard: false,
    };
    let err = validate_and_build_rich_paste(&oversized, None).unwrap_err();
    match &err {
        CuaError::Tool {
            code,
            message,
            structured,
            ..
        } => {
            assert_eq!(code.as_deref(), Some(RICH_PASTE_TOO_LARGE_CODE));
            assert!(!message.contains(secret_marker));
            let s = structured.as_ref().unwrap().to_string();
            assert!(!s.contains(secret_marker));
        }
        other => panic!("expected CuaError::Tool, got {other:?}"),
    }
}

#[test]
fn notifications_denylist_toctou_and_redaction_fail_closed() {
    // Excluded app_id filter refused before dispatch.
    let err = validate_notification_filter_app(
        ListNotificationsInput::TOOL_NAME,
        Some("com.1password.1password"),
    )
    .unwrap_err();
    assert!(matches!(
        err,
        CuaError::Tool { code: Some(ref c), .. } if c == COMPUTER_DENYLIST_REFUSED_CODE
    ));

    // Excluded app_name with app_id: None must STILL be refused.
    let excluded_by_name = NotificationActionInput {
        identity: sample_identity(None, Some("1Password")),
        action_id: "approve".into(),
        session: None,
    };
    assert!(matches!(
        validate_notification_action_input(&excluded_by_name),
        Err(CuaError::Tool { code: Some(ref c), .. }) if c == COMPUTER_DENYLIST_REFUSED_CODE
    ));

    // Missing both app_id and app_name (unattributed) must fail closed on mutating ops.
    let unattributed = DismissNotificationInput {
        identity: sample_identity(None, None),
        session: None,
    };
    assert!(matches!(
        validate_dismiss_notification_input(&unattributed),
        Err(CuaError::Tool { code: Some(ref c), .. }) if c == COMPUTER_DENYLIST_REFUSED_CODE
    ));

    // Missing TOCTOU digest or action_id fails closed with Invalid.
    let mut bad_digest = sample_identity(Some("com.example.mail"), Some("Mail"));
    bad_digest.body_digest = "   ".into();
    assert!(matches!(
        validate_dismiss_notification_input(&DismissNotificationInput {
            identity: bad_digest,
            session: None,
        }),
        Err(CuaError::Invalid { .. })
    ));

    let empty_action = NotificationActionInput {
        identity: sample_identity(Some("com.example.mail"), Some("Mail")),
        action_id: "  ".into(),
        session: None,
    };
    assert!(matches!(
        validate_notification_action_input(&empty_action),
        Err(CuaError::Invalid { .. })
    ));

    // Read filtering strips excluded + unattributed notifications and bounds body_preview.
    let long_body = "한".repeat(MAX_NOTIFICATION_BODY_PREVIEW_BYTES);
    let raw = ListNotificationsOutput {
        supported: true,
        notifications: vec![
            NotificationRecord {
                identity: sample_identity(Some("com.1password.1password"), Some("1Password")),
                body_preview: Some("OTP: 123456".into()),
                actions: vec![],
            },
            NotificationRecord {
                identity: sample_identity(None, Some("Bitwarden")),
                body_preview: Some("Vault unlocked".into()),
                actions: vec![],
            },
            NotificationRecord {
                identity: sample_identity(None, None),
                body_preview: Some("Unknown sender".into()),
                actions: vec![],
            },
            NotificationRecord {
                identity: sample_identity(Some("com.example.mail"), Some("Mail")),
                body_preview: Some(long_body),
                actions: vec![NotificationActionSpec {
                    action_id: "mark_read".into(),
                    label: "Mark Read".into(),
                }],
            },
        ],
    };
    let filtered = filter_and_redact_notifications(raw);
    assert_eq!(filtered.notifications.len(), 1);
    assert_eq!(
        filtered.notifications[0].identity.app_id.as_deref(),
        Some("com.example.mail")
    );
    let preview = filtered.notifications[0].body_preview.as_deref().unwrap();
    assert!(preview.len() <= MAX_NOTIFICATION_BODY_PREVIEW_BYTES + '…'.len_utf8());
    assert!(preview.ends_with('…'));

    // WaitNotificationOutput clears BOTH matched and notification when excluded.
    let wait_excluded = WaitNotificationOutput {
        matched: true,
        attempts: 2,
        notification: Some(NotificationRecord {
            identity: sample_identity(Some("com.apple.keychainaccess"), Some("Keychain Access")),
            body_preview: Some("Secret".into()),
            actions: vec![],
        }),
    };
    let sanitized_wait = filter_wait_notification_output(wait_excluded);
    assert!(!sanitized_wait.matched);
    assert!(sanitized_wait.notification.is_none());

    // Timeout clamping enforces MAX_HOST_WAIT_NOTIFICATION_MS.
    let clamped = clamp_wait_notification_input(
        &WaitNotificationInput {
            timeout_ms: Some(999_999),
            ..Default::default()
        },
        60_000,
    );
    assert_eq!(clamped.timeout_ms, Some(MAX_HOST_WAIT_NOTIFICATION_MS));
}

#[test]
fn auto_settle_and_scroll_calibration_gate_on_negotiated_capabilities() {
    let default_caps = DriverCapabilities::default();
    let opts = Some(WindowSettleOptions {
        quiet_ms: 150,
        timeout_ms: 1000,
        noisy_ceiling_ms: 600,
    });
    assert!(!should_prefer_native_auto_settle(&default_caps, opts));

    let negotiated = DriverCapabilities::negotiate("0.79.2-goat.1", &full_v0792_advertised_map());
    assert!(should_prefer_native_auto_settle(&negotiated, opts));
    assert!(!negotiated.native_settle_noisy_ceiling);
    let mut tools = full_v0792_advertised_map();
    tools
        .get_mut(WAIT_FOR_WINDOW_SETTLE_TOOL)
        .unwrap()
        .insert("noisy_ceiling_ms".into());
    assert!(DriverCapabilities::negotiate("0.79.2-goat.1", &tools).native_settle_noisy_ceiling);
    assert!(!should_prefer_native_auto_settle(&negotiated, None));

    // Unsupported driver strips calibration flags rather than injecting unknown fields.
    let uncal = ScrollCalibration::resolve(&default_caps, ScrollBy::Line, 999);
    assert!(!uncal.calibrated);
    assert_eq!(uncal.amount, MAX_CALIBRATED_SCROLL_AMOUNT);
    let mut args = Map::new();
    args.insert("scroll_calibration".into(), json!(true));
    uncal.apply_to_args(&default_caps, &mut args);
    assert_eq!(args.get("by"), Some(&json!("line")));
    assert_eq!(
        args.get("amount"),
        Some(&json!(MAX_CALIBRATED_SCROLL_AMOUNT))
    );
    assert!(!args.contains_key("scroll_calibration"));
    assert!(!args.contains_key("calibrated"));

    // Supported driver applies exact advertised calibration param.
    let cal = ScrollCalibration::resolve(&negotiated, ScrollBy::Page, 0);
    assert!(cal.calibrated);
    assert_eq!(cal.amount, 1);
    cal.apply_to_args(&negotiated, &mut args);
    assert_eq!(args.get("by"), Some(&json!("page")));
    assert_eq!(args.get("amount"), Some(&json!(1)));
    assert_eq!(args.get("scroll_calibration"), Some(&json!(true)));
}

#[test]
fn read_only_flags_and_opt_in_manifest_preserve_least_privilege() {
    let ro = McpSessionFlags {
        compact: false,
        read_only: true,
    };
    assert!(ro.allows_tool(ListNotificationsInput::TOOL_NAME, &json!({})));
    assert!(ro.allows_tool(WaitNotificationInput::TOOL_NAME, &json!({})));
    assert!(!ro.allows_tool(NotificationActionInput::TOOL_NAME, &json!({})));
    assert!(!ro.allows_tool(DismissNotificationInput::TOOL_NAME, &json!({})));
    assert!(!ro.allows_tool(ClipboardWriteRichInput::TOOL_NAME, &json!({})));

    let apps = [AdmittedApp::BundleId("com.example.mail".into())];
    let default_manifest = capability_manifest(&apps, None);
    assert!(!manifest_allows_tool(
        &default_manifest,
        ClipboardWriteRichInput::TOOL_NAME
    ));
    assert!(!manifest_allows_tool(
        &default_manifest,
        ListNotificationsInput::TOOL_NAME
    ));

    let opt_in_manifest = capability_manifest_with_v0792_opt_in(
        &apps,
        V0792ManifestOptIn {
            rich_paste: true,
            notifications_read: true,
            notifications_action: true,
            notifications_dismiss: true,
            native_auto_settle: true,
        },
    );
    for tool in [
        ClipboardWriteRichInput::TOOL_NAME,
        ListNotificationsInput::TOOL_NAME,
        WaitNotificationInput::TOOL_NAME,
        NotificationActionInput::TOOL_NAME,
        DismissNotificationInput::TOOL_NAME,
        WAIT_FOR_WINDOW_SETTLE_TOOL,
    ] {
        assert!(
            manifest_allows_tool(&opt_in_manifest, tool),
            "opt-in manifest must include {tool}"
        );
    }
}

async fn make_v0792_test_driver(
    version: &str,
    manifest_text: String,
    advertise_v0792_tools: bool,
) -> (CuaDriver, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let ver = version.to_owned();
    let call_count = Arc::new(AtomicUsize::new(0));
    let call_count_srv = Arc::clone(&call_count);

    let task = tokio::spawn(async move {
        let (read_half, mut write_half) = tokio::io::split(server_io);
        let mut lines = tokio::io::BufReader::new(read_half).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
            if method.starts_with("notifications/") {
                continue;
            }
            let req_id = msg.get("id").cloned().unwrap_or(Value::Null);
            let result = match method {
                "initialize" => json!({
                    "protocolVersion": "2025-03-26",
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "cua-driver", "version": ver}
                }),
                "tools/list" => {
                    let mut tools = vec![json!({
                        "name": "list_apps",
                        "description": "list",
                        "inputSchema": {
                            "type": "object",
                            "properties": { "session": { "type": "string" } }
                        }
                    })];
                    if advertise_v0792_tools {
                        tools.push(json!({
                            "name": ClipboardWriteRichInput::TOOL_NAME,
                            "description": "rich paste",
                            "inputSchema": ClipboardWriteRichInput::input_schema()
                        }));
                        for contract in cua_driver_contract::notifications::contracts() {
                            tools.push(json!({
                                "name": contract.name,
                                "description": contract.description,
                                "inputSchema": contract.input_schema
                            }));
                        }
                        tools.push(json!({
                            "name": WAIT_FOR_WINDOW_SETTLE_TOOL,
                            "description": "native settle",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "pid": { "type": "integer" },
                                    "window_id": { "type": "integer" },
                                    "quiet_ms": { "type": "integer" },
                                    "timeout_ms": { "type": "integer" }
                                }
                            }
                        }));
                        tools.push(json!({
                            "name": "scroll",
                            "description": "scroll",
                            "inputSchema": {
                                "type": "object",
                                "properties": {
                                    "x": { "type": "number" },
                                    "y": { "type": "number" },
                                    "direction": { "type": "string" },
                                    "by": { "type": "string" },
                                    "amount": { "type": "integer" },
                                    "scroll_calibration": { "type": "boolean" }
                                }
                            }
                        }));
                    }
                    json!({ "tools": tools })
                }
                "tools/call" => {
                    call_count_srv.fetch_add(1, Ordering::SeqCst);
                    let tool = msg
                        .pointer("/params/name")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let structured = match tool {
                        "clipboard_write_rich" => json!({
                            "html_written": true,
                            "plain_fallback_written": true,
                            "html_bytes": 12,
                            "plain_bytes": 5,
                            "restored": false
                        }),
                        "list_notifications" => json!({
                            "supported": true,
                            "notifications": [
                                {
                                    "identity": {
                                        "notification_id": "n-vault",
                                        "app_id": "com.1password.1password",
                                        "app_name": "1Password",
                                        "title": "Code",
                                        "body_digest": "sha256:111"
                                    },
                                    "body_preview": "999888",
                                    "actions": []
                                },
                                {
                                    "identity": {
                                        "notification_id": "n-mail",
                                        "app_id": "com.example.mail",
                                        "app_name": "Mail",
                                        "title": "Hello",
                                        "body_digest": "sha256:222"
                                    },
                                    "body_preview": "Body",
                                    "actions": [{"action_id": "open", "label": "Open"}]
                                }
                            ]
                        }),
                        "wait_notification" => json!({
                            "matched": true,
                            "attempts": 1,
                            "notification": {
                                "identity": {
                                    "notification_id": "n-vault",
                                    "app_id": "com.1password.1password",
                                    "app_name": "1Password",
                                    "title": "Code",
                                    "body_digest": "sha256:111"
                                },
                                "body_preview": "999888",
                                "actions": []
                            }
                        }),
                        "notification_action" => json!({
                            "dispatched": true,
                            "notification_id": "n-mail",
                            "action_id": "open"
                        }),
                        "dismiss_notification" => json!({
                            "dismissed": true,
                            "notification_id": "n-mail"
                        }),
                        _ => json!({}),
                    };
                    json!({
                        "content": [{"type": "text", "text": "ok"}],
                        "structuredContent": structured,
                        "isError": false
                    })
                }
                _ => json!({}),
            };
            let reply = json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": result
            });
            let mut bytes = serde_json::to_vec(&reply).unwrap();
            bytes.push(b'\n');
            if write_half.write_all(&bytes).await.is_err() {
                break;
            }
            let _ = write_half.flush().await;
        }
    });
    let client = ().serve(client_io).await.expect("in-memory mcp");
    let driver = CuaDriver::from_test_mcp_service(client, version.to_owned(), manifest_text);
    (driver, call_count, task)
}

#[tokio::test]
async fn driver_v0792_capabilities_negotiate_and_enforce_boundaries() {
    let opt_in = capability_manifest_with_v0792_opt_in(
        &[AdmittedApp::BundleId("com.example.mail".into())],
        V0792ManifestOptIn {
            rich_paste: true,
            notifications_read: true,
            notifications_action: true,
            notifications_dismiss: true,
            native_auto_settle: true,
        },
    );

    // 1) Older driver version fails closed before sending any tools/call.
    let (old_driver, old_calls, old_task) =
        make_v0792_test_driver("0.73.1-goat.15", opt_in.clone(), true).await;
    assert_eq!(
        old_driver.probe_capabilities().await,
        DriverCapabilities::default()
    );
    let paste_req = RichPasteRequest {
        format: RichPasteFormat::Markdown,
        content: "**hi**".into(),
        plain_fallback: Some("hi".into()),
        restore_clipboard: false,
    };
    assert!(matches!(
        old_driver.clipboard_write_rich(&paste_req, None).await,
        Err(CuaError::NotAllowed { .. })
    ));
    assert!(matches!(
        old_driver
            .list_notifications(&ListNotificationsInput::default())
            .await,
        Err(CuaError::NotAllowed { .. })
    ));
    assert_eq!(old_calls.load(Ordering::SeqCst), 0);
    old_task.abort();

    // 2) v0.79.2 driver with default production manifest stays fail-closed (not opted in).
    let default_manifest = capability_manifest(&[], None);
    let (default_driver, default_calls, default_task) =
        make_v0792_test_driver("0.79.2-goat.1", default_manifest, true).await;
    assert!(default_driver.probe_capabilities().await.rich_paste);
    assert!(matches!(
        default_driver.clipboard_write_rich(&paste_req, None).await,
        Err(CuaError::NotAllowed { .. })
    ));
    assert_eq!(default_calls.load(Ordering::SeqCst), 0);
    default_task.abort();

    // 3) v0.79.2 driver with opt-in manifest succeeds and enforces denylist + --read-only.
    let (driver, calls, task) = make_v0792_test_driver("0.79.2-goat.1", opt_in, true).await;
    assert_eq!(
        driver
            .tool_supported(ClipboardWriteRichInput::TOOL_NAME)
            .await,
        ToolParamSupport::Supported
    );
    let caps = driver.probe_capabilities().await;
    assert!(caps.rich_paste);
    assert!(caps.notifications_read);
    assert!(caps.notifications_wait);
    assert!(caps.notifications_action);
    assert!(caps.notifications_dismiss);
    assert!(caps.auto_settle);
    assert!(caps.scroll_calibration);

    let paste_out = driver
        .clipboard_write_rich(&paste_req, Some("s1"))
        .await
        .expect("rich paste succeeds");
    assert!(paste_out.html_written);

    let list_out = driver
        .list_notifications(&ListNotificationsInput::default())
        .await
        .expect("list notifications succeeds");
    assert_eq!(
        list_out.notifications.len(),
        1,
        "1Password notification must be stripped"
    );
    assert_eq!(list_out.notifications[0].identity.notification_id, "n-mail");

    let wait_out = driver
        .wait_notification(&WaitNotificationInput::default())
        .await
        .expect("wait notification succeeds");
    assert!(
        !wait_out.matched && wait_out.notification.is_none(),
        "excluded notification must clear matched and notification"
    );

    let act_out = driver
        .notification_action(&NotificationActionInput {
            identity: list_out.notifications[0].identity.clone(),
            action_id: "open".into(),
            session: None,
        })
        .await
        .expect("notification action succeeds");
    assert!(act_out.dispatched);

    let dismiss_out = driver
        .dismiss_notification(&DismissNotificationInput {
            identity: list_out.notifications[0].identity.clone(),
            session: None,
        })
        .await
        .expect("dismiss notification succeeds");
    assert!(dismiss_out.dismissed);

    // Enable --read-only: mutating ops fail closed, read-only list_notifications still works.
    let calls_before_ro = calls.load(Ordering::SeqCst);
    driver.set_mcp_flags(McpSessionFlags {
        compact: false,
        read_only: true,
    });
    assert!(matches!(
        driver.clipboard_write_rich(&paste_req, None).await,
        Err(CuaError::NotAllowed { .. })
    ));
    assert!(matches!(
        driver
            .notification_action(&NotificationActionInput {
                identity: list_out.notifications[0].identity.clone(),
                action_id: "open".into(),
                session: None,
            })
            .await,
        Err(CuaError::NotAllowed { .. })
    ));
    assert!(matches!(
        driver
            .dismiss_notification(&DismissNotificationInput {
                identity: list_out.notifications[0].identity.clone(),
                session: None,
            })
            .await,
        Err(CuaError::NotAllowed { .. })
    ));
    assert_eq!(calls.load(Ordering::SeqCst), calls_before_ro);
    assert!(
        driver
            .list_notifications(&ListNotificationsInput::default())
            .await
            .is_ok()
    );
    task.abort();
}

#[test]
fn post_087_additive_capabilities_negotiate_fail_closed_and_independently() {
    let base = full_v0792_advertised_map();
    let baseline = DriverCapabilities::negotiate("0.88.0-goat.1", &base);
    assert!(!baseline.locked_input);
    assert!(!baseline.drag_path);
    assert!(!baseline.display_monitors);
    assert!(!baseline.smart_punctuation);
    assert!(!baseline.text_styles);

    // Unadvertised or pre-0.79.2 versions always fail closed.
    let mut all = base.clone();
    all.insert(
        "click".into(),
        ["x", "y", "locked_input"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
    );
    all.insert(
        "drag".into(),
        ["from_x", "from_y", "to_x", "to_y", "waypoints"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
    );
    all.insert(
        "list_monitors".into(),
        ["session"].into_iter().map(str::to_owned).collect(),
    );
    all.insert(
        "type_text".into(),
        ["text", "smart_punctuation"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
    );
    all.insert(
        "get_window_state".into(),
        ["pid", "window_id", "include_text_styles"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
    );
    assert_eq!(
        DriverCapabilities::negotiate("0.79.1-goat.9", &all),
        DriverCapabilities::default()
    );

    let full = DriverCapabilities::negotiate("0.88.0-goat.1", &all);
    assert!(full.locked_input);
    assert!(full.drag_path);
    assert!(full.display_monitors);
    assert!(full.smart_punctuation);
    assert!(full.text_styles);

    // Half-advertised lock_input without unlock_input fails closed.
    let mut partial_lock = base.clone();
    partial_lock.insert(
        "lock_input".into(),
        ["session"].into_iter().map(str::to_owned).collect(),
    );
    assert!(!DriverCapabilities::negotiate("0.88.0-goat.1", &partial_lock).locked_input);
    partial_lock.insert(
        "unlock_input".into(),
        ["session"].into_iter().map(str::to_owned).collect(),
    );
    assert!(DriverCapabilities::negotiate("0.88.0-goat.1", &partial_lock).locked_input);

    // Dedicated drag_path / text_styles / get_desktop_state.monitors also negotiate cleanly.
    let mut alt = base;
    alt.insert(
        "drag_path".into(),
        ["path"].into_iter().map(str::to_owned).collect(),
    );
    alt.insert(
        "get_desktop_state".into(),
        ["include_monitors"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
    );
    alt.insert(
        "get_text_styles".into(),
        ["pid", "window_id"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
    );
    let alt_caps = DriverCapabilities::negotiate("0.88.0-goat.1", &alt);
    assert!(!alt_caps.locked_input);
    assert!(alt_caps.drag_path);
    assert!(alt_caps.display_monitors);
    assert!(!alt_caps.smart_punctuation);
    assert!(alt_caps.text_styles);
}

#[tokio::test]
async fn live_probe_negotiates_dynamic_tool_set_and_post_087_capabilities() {
    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let task = tokio::spawn(async move {
        let (read_half, mut write_half) = tokio::io::split(server_io);
        let mut lines = tokio::io::BufReader::new(read_half).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
            if method.starts_with("notifications/") {
                continue;
            }
            let req_id = msg.get("id").cloned().unwrap_or(Value::Null);
            let result = match method {
                "initialize" => json!({
                    "protocolVersion": "2025-03-26",
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "cua-driver", "version": "0.88.0-goat.1"}
                }),
                "tools/list" => json!({
                    "tools": [
                        {"name": "right_click", "inputSchema": {"type": "object", "properties": {"x": {"type": "number"}}}},
                        {"name": "move_cursor", "inputSchema": {"type": "object", "properties": {"x": {"type": "number"}}}},
                        {"name": "set_agent_cursor_enabled", "inputSchema": {"type": "object", "properties": {"enabled": {"type": "boolean"}}}},
                        {"name": "set_agent_cursor_badge", "inputSchema": {"type": "object", "properties": {"show_session_label": {"type": "boolean"}}}},
                        {"name": "drag", "inputSchema": {"type": "object", "properties": {"waypoints": {"type": "array"}}}},
                        {"name": "type_text", "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}, "smart_punctuation": {"type": "boolean"}}}}
                    ]
                }),
                _ => json!({}),
            };
            let resp = json!({"jsonrpc": "2.0", "id": req_id, "result": result});
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            if write_half.write_all(out.as_bytes()).await.is_err() {
                break;
            }
            let _ = write_half.flush().await;
        }
    });

    let client = ().serve(client_io).await.expect("connect test MCP");
    let driver = CuaDriver::from_test_mcp_service(
        client,
        "0.88.0-goat.1".into(),
        capability_manifest(&[], None),
    );
    // Before probing, 0.88.0-goat.1 falls back to Merged; probing tools/list negotiates Split.
    assert_eq!(driver.tool_set(), super::manifest::ToolSet::Merged);
    assert_eq!(
        driver.probe_tool_set().await,
        super::manifest::ToolSet::Split
    );
    assert_eq!(driver.tool_set(), super::manifest::ToolSet::Split);

    let caps = driver.probe_capabilities().await;
    assert!(caps.drag_path);
    assert!(caps.smart_punctuation);
    assert!(!caps.locked_input);
    assert!(!caps.display_monitors);
    assert!(!caps.text_styles);
    task.abort();
}
