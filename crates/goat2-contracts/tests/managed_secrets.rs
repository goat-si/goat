use goat2_contracts::{
    ClientFrame, CommandValue, HostFrame, ManagedSecretEntry, SecretPlaintext, SecretScope,
    SecretSourceKind,
};
use serde_json::json;

#[test]
fn managed_secrets_client_frames_round_trip_and_redact_debug() {
    let canary = "canary-super-secret-value-9f8e7d6c";

    let list_json = json!({
        "type": "list_secrets",
        "reqId": "req-1",
        "clientRequestId": "cid-1"
    });
    let list: ClientFrame = serde_json::from_value(list_json.clone()).unwrap();
    assert_eq!(list.client_request_id(), Some("cid-1"));
    assert_eq!(serde_json::to_value(&list).unwrap(), list_json);

    let create_json = json!({
        "type": "create_secret",
        "reqId": "req-2",
        "clientRequestId": "cid-2",
        "name": "OPENAI_API_KEY",
        "scope": "provider",
        "domain": "api.openai.com",
        "description": "Production API key",
        "value": canary
    });
    let create: ClientFrame = serde_json::from_value(create_json.clone()).unwrap();
    assert_eq!(create.client_request_id(), Some("cid-2"));
    assert!(!format!("{create:?}").contains(canary));
    assert_eq!(serde_json::to_value(&create).unwrap(), create_json);

    let rotate_json = json!({
        "type": "rotate_secret",
        "reqId": "req-3",
        "clientRequestId": "cid-3",
        "id": "sec_0123456789abcdef0123456789abcdef",
        "value": canary
    });
    let rotate: ClientFrame = serde_json::from_value(rotate_json.clone()).unwrap();
    assert_eq!(rotate.client_request_id(), Some("cid-3"));
    assert!(!format!("{rotate:?}").contains(canary));
    assert_eq!(serde_json::to_value(&rotate).unwrap(), rotate_json);

    let revoke_json = json!({
        "type": "revoke_secret",
        "reqId": "req-4",
        "clientRequestId": "cid-4",
        "id": "sec_0123456789abcdef0123456789abcdef"
    });
    let revoke: ClientFrame = serde_json::from_value(revoke_json.clone()).unwrap();
    assert_eq!(revoke.client_request_id(), Some("cid-4"));
    assert_eq!(serde_json::to_value(&revoke).unwrap(), revoke_json);
}

#[test]
fn managed_secrets_command_results_carry_metadata_only() {
    let entry = ManagedSecretEntry {
        id: "sec_0123456789abcdef0123456789abcdef".into(),
        name: "WEBHOOK_SIGNING_KEY".into(),
        scope: SecretScope::Webhook,
        domain: Some("hooks.example.com".into()),
        project_title: None,
        description: Some("Signing secret".into()),
        source: SecretSourceKind::LocalVault,
        provider_hint: None,
        created_at: "2026-12-02T01:00:00Z".into(),
        rotated_at: None,
        last_used_at: None,
        allow_cross_machine_auto_transfer: false,
        vault: None,
    };

    let list_frame = HostFrame::command_ok(
        "req-1",
        CommandValue {
            secrets: Some(Box::new(vec![entry.clone()])),
            ..CommandValue::default()
        },
    );
    let list_wire = serde_json::to_value(&list_frame).unwrap();
    assert_eq!(list_wire["type"], "command_result");
    assert_eq!(list_wire["ok"], true);
    assert_eq!(list_wire["value"]["secrets"][0]["id"], entry.id);
    assert_eq!(list_wire["value"]["secrets"][0]["name"], entry.name);
    assert_eq!(list_wire["value"]["secrets"][0]["scope"], "webhook");
    assert_eq!(list_wire["value"]["secrets"][0]["source"], "local_vault");
    assert!(list_wire["value"]["secrets"][0].get("value").is_none());
    assert_eq!(
        serde_json::from_value::<HostFrame>(list_wire).unwrap(),
        list_frame
    );

    let create_frame = HostFrame::command_ok(
        "req-2",
        CommandValue {
            secret: Some(Box::new(entry.clone())),
            ..CommandValue::default()
        },
    );
    let create_wire = serde_json::to_value(&create_frame).unwrap();
    assert_eq!(create_wire["value"]["secret"]["id"], entry.id);
    assert!(create_wire["value"]["secret"].get("value").is_none());
    assert_eq!(
        serde_json::from_value::<HostFrame>(create_wire).unwrap(),
        create_frame
    );

    let revoke_frame = HostFrame::command_ok(
        "req-4",
        CommandValue {
            revoked_secret_id: Some(Box::new(entry.id.clone())),
            ..CommandValue::default()
        },
    );
    let revoke_wire = serde_json::to_value(&revoke_frame).unwrap();
    assert_eq!(revoke_wire["value"]["revokedSecretId"], entry.id);
    assert_eq!(
        serde_json::from_value::<HostFrame>(revoke_wire).unwrap(),
        revoke_frame
    );
}

#[test]
fn secret_plaintext_non_string_error_never_echoes_input() {
    let err =
        serde_json::from_value::<SecretPlaintext>(json!(["canary-super-secret-value-9f8e7d6c"]))
            .unwrap_err()
            .to_string();
    assert!(!err.contains("canary-super-secret-value-9f8e7d6c"), "{err}");
}

#[test]
fn host_status_omits_secrets_when_false_and_emits_true_when_enabled() {
    let validator =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<HostFrame>()).unwrap();
    let mut base_status: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    let status_off: HostFrame = serde_json::from_value(base_status.clone()).unwrap();
    let off_wire = serde_json::to_value(&status_off).unwrap();
    assert!(off_wire.get("secrets").is_none());
    assert!(validator.is_valid(&off_wire));

    base_status["secrets"] = json!(true);
    assert!(validator.is_valid(&base_status));
    let status_on: HostFrame = serde_json::from_value(base_status).unwrap();
    let HostFrame::HostStatus { secrets, .. } = &status_on else {
        panic!("expected HostStatus");
    };
    assert!(*secrets);
    let on_wire = serde_json::to_value(&status_on).unwrap();
    assert_eq!(on_wire["secrets"], json!(true));
}
