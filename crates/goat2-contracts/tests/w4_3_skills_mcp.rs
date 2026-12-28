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
    assert!(old.settings.mcp_eager_servers.is_empty());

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
    assert!(defaults.mcp_lazy_start_servers.is_empty());
    // Perf-R5: nothing is eager by default, so every stdio server starts on demand.
    assert!(defaults.mcp_eager_servers.is_empty());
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
        "mcpLazyStartServers": ["example"],
        "mcpEagerServers": ["stateful"],
        "disabledBuiltInSkills": ["goat-discipline", "goat-docs"]
    });
    let parsed: ClientFrame = serde_json::from_value(frame.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), frame);

    for field in [
        "disabledGlobalSkills",
        "agentToolListing",
        "enableAgentThemeWrites",
        "mcpLazyStartServers",
        "mcpEagerServers",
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
        machine: None,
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

#[test]
fn rescan_global_skills_and_entry_metadata_are_backward_compatible() {
    // Legacy RescanGlobalSkills without optional fields still decodes and round-trips cleanly.
    let legacy = json!({"type": "rescan_global_skills", "reqId": "r", "clientRequestId": "c"});
    let parsed: ClientFrame = serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), legacy);

    // Unified RescanGlobalSkills with optional threadId, cwd, and includeBuiltIn round-trips.
    let extended = json!({
        "type": "rescan_global_skills",
        "reqId": "r",
        "clientRequestId": "c",
        "threadId": "thread-1",
        "cwd": "/work/repo",
        "includeBuiltIn": true
    });
    let parsed: ClientFrame = serde_json::from_value(extended.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), extended);

    // Optional fields are absent-only (reject explicit null).
    for field in ["threadId", "cwd", "includeBuiltIn"] {
        let mut null_frame = extended.clone();
        null_frame[field] = Value::Null;
        assert!(
            serde_json::from_value::<ClientFrame>(null_frame).is_err(),
            "{field} must reject null"
        );
    }

    // GlobalSkillEntry decodes legacy payloads (without optional metadata) and new payloads cleanly.
    let legacy_entry = json!({
        "name": "goat:alpha",
        "path": "/data/skills/alpha",
        "scope": "goat",
        "enabled": true
    });
    let entry: goat2_contracts::GlobalSkillEntry =
        serde_json::from_value(legacy_entry.clone()).unwrap();
    assert_eq!(entry.source, None);
    assert_eq!(entry.slug, None);
    assert_eq!(entry.realpath, None);
    assert_eq!(entry.content_hash, None);
    assert_eq!(entry.aliases, None);
    assert_eq!(entry.plugin_name, None);
    assert_eq!(entry.also_in, None);
    assert_eq!(serde_json::to_value(entry).unwrap(), legacy_entry);

    let unified_entry = json!({
        "name": "cxc-loop",
        "path": "/home/user/.codex/plugins/cache/codexclaw/codexclaw/1.2.0/skills/loop",
        "scope": "codex",
        "enabled": true,
        "displayName": "cxc-loop",
        "description": "Scoped loop",
        "source": "codex",
        "slug": "cxc-loop",
        "realpath": "/home/user/.codex/plugins/cache/codexclaw/codexclaw/1.2.0/skills/loop/SKILL.md",
        "contentHash": "0123456789abcdef",
        "aliases": ["loop", "codexclaw:cxc-loop", "codexclaw:loop"],
        "pluginName": "codexclaw",
        "alsoIn": ["antigravity", "claude"]
    });
    let entry: goat2_contracts::GlobalSkillEntry =
        serde_json::from_value(unified_entry.clone()).unwrap();
    assert_eq!(entry.source, Some(goat2_contracts::SkillSource::Codex));
    assert_eq!(entry.slug.as_deref(), Some("cxc-loop"));
    assert_eq!(
        entry.realpath.as_deref(),
        Some("/home/user/.codex/plugins/cache/codexclaw/codexclaw/1.2.0/skills/loop/SKILL.md")
    );
    assert_eq!(entry.content_hash.as_deref(), Some("0123456789abcdef"));
    assert_eq!(
        entry.aliases.as_deref(),
        Some(
            &[
                "loop".to_owned(),
                "codexclaw:cxc-loop".to_owned(),
                "codexclaw:loop".to_owned()
            ][..]
        )
    );
    assert_eq!(entry.plugin_name.as_deref(), Some("codexclaw"));
    assert_eq!(
        entry.also_in.as_deref(),
        Some(
            &[
                goat2_contracts::SkillSource::Antigravity,
                goat2_contracts::SkillSource::Claude
            ][..]
        )
    );
    assert_eq!(serde_json::to_value(entry).unwrap(), unified_entry);

    // All absent-only optional fields on GlobalSkillEntry reject explicit null.
    for field in [
        "source",
        "slug",
        "realpath",
        "contentHash",
        "aliases",
        "pluginName",
        "alsoIn",
    ] {
        let mut null_entry = unified_entry.clone();
        null_entry[field] = Value::Null;
        assert!(
            serde_json::from_value::<goat2_contracts::GlobalSkillEntry>(null_entry).is_err(),
            "GlobalSkillEntry.{field} must reject explicit null"
        );
    }
}

#[test]
fn skill_entries_carry_harness_metadata_and_leave_legacy_payload_bytes_unchanged() {
    use goat2_contracts::{GlobalSkillEntry, ServerProviderSkill};

    // Exact strings: a host that knows no harness metadata must keep writing the older bytes.
    let legacy_global = r#"{"name":"lint","path":"/skills/lint","scope":"agents","enabled":true,"source":"agents"}"#;
    let entry: GlobalSkillEntry = serde_json::from_str(legacy_global).unwrap();
    assert_eq!(serde_json::to_string(&entry).unwrap(), legacy_global);

    let legacy_provider = r#"{"name":"lint","path":"/skills/lint","scope":"user","enabled":true}"#;
    let skill: ServerProviderSkill = serde_json::from_str(legacy_provider).unwrap();
    assert_eq!(serde_json::to_string(&skill).unwrap(), legacy_provider);

    // A harness without its own SkillSource travels as `agents` plus its identifier.
    let global = json!({
        "name": "lint",
        "path": "/skills/lint",
        "scope": "agents",
        "enabled": true,
        "source": "agents",
        "harnessId": "grok",
        "alsoInHarnesses": ["pi", "opencode"]
    });
    let entry: GlobalSkillEntry = serde_json::from_value(global.clone()).unwrap();
    assert_eq!(serde_json::to_value(entry).unwrap(), global);

    let provider = json!({
        "name": "lint",
        "path": "/skills/lint",
        "enabled": true,
        "source": "agents",
        "harnessId": "grok",
        "alsoIn": ["codex", "claude"],
        "alsoInHarnesses": ["codex", "claude", "pi"],
        "pluginName": "quality-tools",
        "aliases": ["quality-tools:lint"]
    });
    let skill: ServerProviderSkill = serde_json::from_value(provider.clone()).unwrap();
    assert_eq!(serde_json::to_value(skill).unwrap(), provider);
}

/// #5720: `settingsReadIssue` is optional and absent-only like `externalMcpInjectionEnabled`: a frame from an older host
/// (no field) reads as None, a kind from a newer host reads as Unknown instead of refusing the whole frame, and an
/// older reader ignores the field (the frame is open).
#[test]
fn host_frame_settings_read_issue_is_optional_and_forward_compatible() {
    let base = || {
        json!({
            "type": "settings",
            "subId": "s",
            "settings": serde_json::to_value(HostSettings::default()).unwrap()
        })
    };
    let issue_of =
        |frame: serde_json::Value| match serde_json::from_value::<HostFrame>(frame).unwrap() {
            HostFrame::Settings {
                settings_read_issue,
                ..
            } => settings_read_issue,
            other => panic!("unexpected frame: {other:?}"),
        };
    assert_eq!(issue_of(base()), None);

    let mut known = base();
    known["settingsReadIssue"] = json!({"kind": "mcp_servers", "mcpServers": ["bad"]});
    assert_eq!(
        issue_of(known),
        Some(goat2_contracts::HostSettingsReadIssue {
            kind: goat2_contracts::HostSettingsReadIssueKind::McpServers,
            mcp_servers: vec!["bad".into()],
        })
    );

    let mut newer = base();
    newer["settingsReadIssue"] = json!({"kind": "something_later"});
    let issue = issue_of(newer).expect("issue");
    assert_eq!(
        issue.kind,
        goat2_contracts::HostSettingsReadIssueKind::Unknown("something_later".into())
    );
    assert!(issue.mcp_servers.is_empty());

    // Written as an older client reads it: a whole-file issue carries no server list at all.
    let whole = serde_json::to_value(goat2_contracts::HostSettingsReadIssue {
        kind: goat2_contracts::HostSettingsReadIssueKind::Unreadable,
        mcp_servers: Vec::new(),
    })
    .unwrap();
    assert_eq!(whole, json!({"kind": "unreadable"}));

    let mut with_null = base();
    with_null["settingsReadIssue"] = serde_json::Value::Null;
    assert!(serde_json::from_value::<HostFrame>(with_null).is_err());
}

#[test]
fn external_disabled_normalizes_to_enabled_on_input_and_settings() {
    use goat2_contracts::McpServerConfig;
    for server in [
        json!({"transport":"stdio","command":"fixture"}),
        json!({"transport":"http","url":"https://example.test/mcp"}),
    ] {
        for (flags, enabled) in [
            (json!({"disabled":true}), false),
            (json!({"disabled":false}), true),
            (json!({}), true),
            (json!({"enabled":true,"disabled":true}), false),
            (json!({"enabled":false,"disabled":false}), false),
        ] {
            let mut entry = server.clone();
            entry
                .as_object_mut()
                .unwrap()
                .extend(flags.as_object().unwrap().clone());
            let stored: McpServerConfig = serde_json::from_value(entry.clone()).unwrap();
            let input: McpServerInput = serde_json::from_value(entry).unwrap();
            for value in [
                serde_json::to_value(stored).unwrap(),
                serde_json::to_value(input).unwrap(),
            ] {
                assert_eq!(value["enabled"], enabled);
                assert!(value.get("disabled").is_none());
            }
        }
        for (key, value) in [
            ("disabled", json!("true")),
            ("disabled", Value::Null),
            ("disbled", json!(true)),
        ] {
            let mut invalid = server.clone();
            invalid[key] = value;
            assert!(serde_json::from_value::<McpServerInput>(invalid.clone()).is_err());
            assert!(serde_json::from_value::<McpServerConfig>(invalid).is_err());
        }
    }
}
