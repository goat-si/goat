// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cua AI, Inc.

use serde_json::json;

use crate::notifications::{
    contracts as notification_contracts, DismissNotificationInput, ListNotificationsInput,
    NotificationActionInput, NotificationActionSpec, NotificationIdentity, NotificationRecord,
    WaitNotificationInput,
};
use crate::rich_paste::{
    ClipboardWriteRichInput, RichPasteFormat, RichPasteRequest, MAX_RICH_PASTE_BYTES,
};
use crate::{ClipboardWriteInput, ToolInput, COMPUTER_DENYLIST_REFUSED_CODE};

#[test]
fn computer_denylist_refused_code_is_stable() {
    assert_eq!(COMPUTER_DENYLIST_REFUSED_CODE, "computer_denylist_refused");
}

#[test]
fn notification_contracts_have_no_top_level_one_of_and_all_props_documented() {
    let contracts = notification_contracts();
    let names: Vec<&str> = contracts.iter().map(|c| c.name.as_str()).collect();
    assert!(names.contains(&"list_notifications"));
    assert!(names.contains(&"notification_action"));
    assert!(names.contains(&"dismiss_notification"));
    assert!(names.contains(&"wait_notification"));

    for contract in contracts {
        for forbidden in ["oneOf", "anyOf", "allOf"] {
            assert!(
                contract.input_schema.get(forbidden).is_none(),
                "{} must not have top-level {forbidden}",
                contract.name
            );
        }
        let props = contract.input_schema["properties"]
            .as_object()
            .expect("properties object");
        for (prop, schema) in props {
            let desc = schema
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            assert!(
                !desc.trim().is_empty(),
                "{}.{prop} must carry a non-empty description",
                contract.name
            );
        }
    }
}

#[test]
fn notification_identity_and_inputs_round_trip_additively() {
    let id = NotificationIdentity {
        notification_id: "notif-42".into(),
        app_id: Some("com.example.mail".into()),
        app_name: Some("Mail".into()),
        title: "New Message".into(),
        body_digest: "sha256:abcdef".into(),
        posted_at_ms: Some(1_700_000_000_000),
    };
    let rec = NotificationRecord {
        identity: id.clone(),
        body_preview: Some("Hello world".into()),
        actions: vec![NotificationActionSpec {
            action_id: "reply".into(),
            label: "Reply".into(),
        }],
    };
    let round_tripped: NotificationRecord =
        serde_json::from_value(serde_json::to_value(&rec).unwrap()).unwrap();
    assert_eq!(round_tripped, rec);

    let list_in: ListNotificationsInput = serde_json::from_value(json!({})).unwrap();
    assert!(list_in.app_id.is_none());
    let action_in: NotificationActionInput = serde_json::from_value(json!({
        "identity": id,
        "action_id": "reply"
    }))
    .unwrap();
    assert_eq!(action_in.action_id, "reply");
    let dismiss_in: DismissNotificationInput = serde_json::from_value(json!({
        "identity": action_in.identity
    }))
    .unwrap();
    assert_eq!(dismiss_in.identity.notification_id, "notif-42");
    let wait_in: WaitNotificationInput = serde_json::from_value(json!({
        "timeout_ms": 0
    }))
    .unwrap();
    assert_eq!(wait_in.timeout_ms, Some(0));
}

#[test]
fn rich_paste_contract_and_additive_clipboard_write_fields() {
    assert_eq!(MAX_RICH_PASTE_BYTES, 1_048_576);
    let legacy: ClipboardWriteInput = serde_json::from_value(json!({"text": "plain"})).unwrap();
    assert_eq!(legacy.text.as_deref(), Some("plain"));

    let rich: ClipboardWriteRichInput = serde_json::from_value(json!({
        "markdown": "**bold**"
    }))
    .unwrap();
    assert_eq!(rich.markdown.as_deref(), Some("**bold**"));

    let schema = ClipboardWriteRichInput::input_schema();
    assert!(schema.get("oneOf").is_none());
    let legacy_schema = ClipboardWriteInput::input_schema();
    assert!(legacy_schema.get("oneOf").is_none());

    let req = RichPasteRequest {
        format: RichPasteFormat::Markdown,
        content: "# Hi".into(),
        plain_fallback: None,
        restore_clipboard: true,
    };
    assert!(req.validate().is_ok());

    let oversized = RichPasteRequest {
        format: RichPasteFormat::Html,
        content: "a".repeat(MAX_RICH_PASTE_BYTES + 1),
        plain_fallback: None,
        restore_clipboard: false,
    };
    assert!(oversized.validate().is_err());
}
