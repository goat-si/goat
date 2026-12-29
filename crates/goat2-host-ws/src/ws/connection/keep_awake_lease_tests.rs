use super::*;

#[test]
fn pong_and_unfocused_presence_do_not_refresh_keep_awake_lease() {
    let pong: ClientFrame =
        serde_json::from_value(serde_json::json!({"type": "pong", "at": "2026-12-20T00:00:00Z"}))
            .unwrap();
    assert!(!refreshes_keep_awake_lease(&pong));

    let bg_presence: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "set_client_presence",
        "seq": 1,
        "deviceKind": "mobile",
        "focused": false,
        "visible": true,
        "activeThreadIds": [],
        "voiceActive": false,
        "bannersDeliverable": true
    }))
    .unwrap();
    assert!(!refreshes_keep_awake_lease(&bg_presence));

    let fg_presence: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "set_client_presence",
        "seq": 2,
        "deviceKind": "mobile",
        "focused": true,
        "visible": true,
        "activeThreadIds": [],
        "voiceActive": false,
        "bannersDeliverable": true
    }))
    .unwrap();
    assert!(refreshes_keep_awake_lease(&fg_presence));

    let sub: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "subscribe_projects",
        "subId": "s1"
    }))
    .unwrap();
    assert!(refreshes_keep_awake_lease(&sub));
}

#[test]
fn phone_policy_rejects_a_public_webhook_address_update() {
    let allowed = |patch: serde_json::Value| {
        let mut frame = serde_json::json!({
            "type": "update_settings", "reqId": "r1", "clientRequestId": "c1", "promptSuggestions": true
        });
        frame
            .as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        phone::phone_frame_allowed_for_grant(
            &serde_json::from_value(frame).unwrap(),
            goat2_contracts::PhoneTrustLevel::Owner,
            &crate::phones::default_owner_scopes(),
        )
    };
    assert!(allowed(serde_json::json!({})));
    assert!(!allowed(
        serde_json::json!({"publicWebhookBaseUrl": "https://hooks.example.com"})
    ));
    assert!(!allowed(serde_json::json!({"publicWebhookBaseUrl": ""})));
}

#[test]
fn phone_policy_rejects_keep_awake_display_update() {
    let frame: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_settings",
        "reqId": "r1",
        "clientRequestId": "c1",
        "keepAwakeDisplay": true
    }))
    .unwrap();
    assert!(!phone::phone_frame_allowed_for_grant(
        &frame,
        goat2_contracts::PhoneTrustLevel::Owner,
        &crate::phones::default_owner_scopes(),
    ));
}
