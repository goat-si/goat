use std::collections::BTreeMap;

use goat2_contracts::{
    AgentToolListing, ClientFrame, HostFrame, HostSettings, HostSettingsFile, McpSecretInput,
    McpServerInput, RESERVED_MCP_SERVER_NAME_ERROR, validate_mcp_server_name,
};
use serde_json::{Value, json};

#[test]
fn older_settings_json_decodes_with_w4_3_defaults() {
    let old: HostSettingsFile =
        serde_json::from_value(json!({"version": 1, "settings": {"goatBotAlerts": "off"}}))
            .unwrap();
    assert_eq!(old.settings.disabled_global_skills, Vec::<String>::new());
    assert_eq!(old.settings.agent_tool_listing, AgentToolListing::Core);
    assert!(!old.settings.enable_agent_theme_writes);
    assert_eq!(old.settings.disabled_built_in_skills, Vec::<String>::new());
    assert!(old.settings.mcp_servers.is_empty());

    // Forward compatibility: a future 6th built-in skill written by a newer GOAT build decodes cleanly.
    let future: HostSettingsFile = serde_json::from_value(json!({
        "version": 1,
        "settings": {
            "disabledBuiltInSkills": ["goat-docs", "future-built-in-skill-v6"]
        }
    }))
    .unwrap();
    assert_eq!(
        future.settings.disabled_built_in_skills,
        vec![
            "goat-docs".to_owned(),
            "future-built-in-skill-v6".to_owned()
        ]
    );

    let defaults = HostSettings::default();
    assert_eq!(defaults.agent_tool_listing, AgentToolListing::Core);
    assert!(!defaults.enable_agent_theme_writes);
    assert!(defaults.disabled_global_skills.is_empty());
    assert!(defaults.disabled_built_in_skills.is_empty());
    assert!(defaults.mcp_servers.is_empty());
}

#[test]
fn update_settings_new_fields_are_absent_only() {
    let frame = json!({
        "type": "update_settings",
        "reqId": "r",
        "clientRequestId": "c",
        "disabledGlobalSkills": ["goat:code-review"],
        "agentToolListing": "core_eval",
        "enableAgentThemeWrites": true,
        "disabledBuiltInSkills": ["goat-discipline", "goat-docs"]
    });
    let parsed: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), frame);

    for field in [
        "disabledGlobalSkills",
        "agentToolListing",
        "enableAgentThemeWrites",
        "disabledBuiltInSkills",
    ] {
        let mut null_frame = frame.clone();
        null_frame[field] = Value::Null;
        assert!(
            serde_json::from_value::<ClientFrame>(null_frame).is_err(),
            "{field} must reject explicit null"
        );
    }

    // Absent fields are fine.
    let minimal = json!({"type": "update_settings", "reqId": "r", "clientRequestId": "c"});
    assert!(serde_json::from_value::<ClientFrame>(minimal).is_ok());
}

#[test]
fn host_frame_settings_external_mcp_injection_flag_is_absent_only() {
    let without_flag = json!({
        "type": "settings",
        "subId": "s",
        "settings": serde_json::to_value(HostSettings::default()).unwrap()
    });
    let decoded: HostFrame = serde_json::from_value(without_flag).unwrap();
    match decoded {
        HostFrame::Settings {
            external_mcp_injection_enabled,
            ..
        } => assert_eq!(external_mcp_injection_enabled, None),
        other => panic!("unexpected frame: {other:?}"),
    }

    let with_null = json!({
        "type": "settings",
        "subId": "s",
        "settings": serde_json::to_value(HostSettings::default()).unwrap(),
        "externalMcpInjectionEnabled": null
    });
    assert!(serde_json::from_value::<HostFrame>(with_null).is_err());
}

#[test]
fn client_frame_upsert_mcp_server_redacts_debug_and_errors() {
    let frame = ClientFrame::UpsertMcpServer {
        req_id: "r".into(),
        client_request_id: "c".into(),
        name: "linear".into(),
        server: McpServerInput::Http {
            enabled: true,
            url: "https://mcp.linear.app/sse".into(),
            headers: BTreeMap::from([(
                "Authorization".into(),
                McpSecretInput::Value {
                    value: "Bearer super-secret-frame-marker".into(),
                },
            )]),
        },
    };
    let text = format!("{frame:?} {frame:#?}");
    assert!(
        !text.contains("super-secret-frame-marker"),
        "ClientFrame Debug leaked secret: {text}"
    );
    assert!(frame.client_request_id() == Some("c"));

    // Bad payload must not echo secret marker in serde error.
    let bad = json!({
        "type": "upsert_mcp_server",
        "reqId": "r",
        "clientRequestId": "c",
        "name": "linear",
        "server": {
            "transport": "http",
            "url": "https://mcp.linear.app/sse",
            "headers": {
                "Authorization": {
                    "kind": "value",
                    "value": ["secret-array-marker"]
                }
            }
        }
    });
    let err = serde_json::from_value::<ClientFrame>(bad)
        .unwrap_err()
        .to_string();
    assert!(
        !err.contains("secret-array-marker"),
        "ClientFrame serde error echoed secret: {err}"
    );
}

#[test]
fn reserved_goat_name_error_matches_contract() {
    for variant in ["goat", "GOAT", "Goat"] {
        assert_eq!(
            validate_mcp_server_name(variant).unwrap_err(),
            RESERVED_MCP_SERVER_NAME_ERROR
        );
    }
}
