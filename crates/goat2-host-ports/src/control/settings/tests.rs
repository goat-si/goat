//! Unit tests for `control::settings` catalog, parsing, validation, and frame building.

use goat2_contracts::{ClientFrame, HostSettings, McpSecretInput, McpServerInput};
use serde_json::{Map, Value, json};

use super::parse::parse_mcp_lazy_servers;
use super::*;
use crate::api::ErrorCode;

mod registry_tests {
    use super::*;
    use crate::mcp::control_extended::SETTINGS_SCHEMA;

    /// The two text tables say the same about every setting as the control registry.
    #[test]
    fn descriptions_agree_with_the_control_registry() {
        let keys: Vec<&str> = known_setting_keys().collect();
        assert_eq!(keys.len(), ALL_SETTING_DESCRIPTORS.len());
        assert_eq!(keys.len(), SETTINGS_SCHEMA.len());
        for descriptor in &ALL_SETTING_DESCRIPTORS {
            assert!(keys.contains(&descriptor.key), "{}", descriptor.key);
            assert_eq!(descriptor.agent_writable, is_agent_writable(descriptor.key));
        }
        for spec in &SETTINGS_SCHEMA {
            assert!(keys.contains(&spec.key), "{}", spec.key);
            assert_eq!(spec.writable_by == "agent", is_agent_writable(spec.key));
        }
        assert!(!is_known_key("pullRequestWatchPolicySupported"));
        assert!(!is_known_key("delete_thread"));
    }

    /// A setting agents may write shows its value: a missing arm would read as null.
    #[test]
    fn every_agent_setting_can_be_read() {
        let settings = HostSettings::default();
        for key in known_setting_keys().filter(|key| is_agent_writable(key)) {
            assert!(agent_setting_value(&settings, key).is_some(), "{key}");
        }
    }

    /// What an agent is refused today is what the registry calls more than routine.
    #[test]
    fn refused_agent_values_are_never_routine() {
        for value in [json!(true), json!(false)] {
            let refused = agent_value_refusal("computerUseEnabled", &value).is_err();
            let (risk, _) = goat2_contracts::control("computerUseEnabled")
                .unwrap()
                .risk_for(&value);
            assert_eq!(risk > goat2_contracts::ControlRiskClass::R0Routine, refused);
        }
    }
}

mod storage_cleanup_tests {
    use super::*;

    /// The wire leaves these two out while they have their defaults; a reader still sees them.
    #[test]
    fn build_output_settings_are_shown_at_any_value() {
        let mut settings = HostSettings::default();
        for (hours, gib) in [(Some(24), Some(50)), (Some(48), Some(7)), (None, None)] {
            settings.storage_cleanup.worktree_build_output_hours = hours;
            settings.storage_cleanup.worktree_build_output_budget_gib = gib;
            let value = agent_setting_value(&settings, "storageCleanup").unwrap();
            assert_eq!(value.get("worktreeBuildOutputHours"), Some(&json!(hours)));
            assert_eq!(value.get("worktreeBuildOutputBudgetGib"), Some(&json!(gib)));
            assert_eq!(value["worktreeAfterDays"], json!(7));
        }
    }
}

mod model_favorites_tests {
    //! goat-si/goat#6330: stars are a person's setting that changes one star at a time
    //! (update_settings.setModelFavorites); no settings patch, agent or person, replaces the list.
    use super::*;

    #[test]
    fn model_favorites_are_person_only_and_never_written_as_a_whole_list() {
        assert!(is_known_key("modelFavorites"));
        assert!(is_person_only("modelFavorites"));
        assert!(!is_agent_writable("modelFavorites"));
        let mut patch = Map::new();
        patch.insert(
            "modelFavorites".to_owned(),
            json!([{ "provider": "codex", "model": "gpt-6-luna" }]),
        );
        assert!(validate_human_patch(&patch).is_ok());
        let refused = build_human_update_frame("r".into(), "c".into(), &patch)
            .expect_err("a whole list is refused");
        assert_eq!(refused.reason, "model_favorites_requires_star");
        patch.insert(
            "modelFavorites".to_owned(),
            json!([{ "provider": "codex" }]),
        );
        assert!(validate_human_patch(&patch).is_err());
    }
}

mod lazy_server_list_tests {
    use super::*;

    #[test]
    fn cleans_and_validates_server_names() {
        assert_eq!(
            parse_mcp_lazy_servers("mcpLazyStartServers", &json!([" a ", "a", "b"])).unwrap(),
            vec!["a", "b"]
        );
        assert!(parse_mcp_lazy_servers("mcpLazyStartServers", &json!([""])).is_err());
        assert!(parse_mcp_lazy_servers("mcpLazyStartServers", &json!(true)).is_err());
        assert!(parse_mcp_lazy_servers("mcpLazyStartServers", &json!(vec!["a"; 257])).is_err());
    }
}

mod memory_v3_external_sources_tests {
    //! Memory v3 (docs/design/memory-v3-personal-assistant.md §6): external read-only folders are
    //! registered only through the memory_external_source_* commands, never through a settings
    //! patch, so no agent, phone, peer or generic settings write can add or widen one.
    use super::*;

    fn patch() -> Map<String, Value> {
        let mut p = Map::new();
        p.insert(
            "memoryExternalSources".to_owned(),
            json!([{ "path": "/data/notes" }]),
        );
        p
    }

    #[test]
    fn agent_settings_update_refuses_external_memory_folders() {
        let err = validate_patch(&patch()).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest, "{err:?}");
        assert!(!is_known_key("memoryExternalSources"));
        assert!(!is_agent_writable("memoryExternalSources"));
    }

    #[test]
    fn generic_settings_writes_cannot_carry_external_memory_folders() {
        assert!(
            build_human_update_frame("r".to_owned(), "c".to_owned(), &patch()).is_err(),
            "the human settings path refuses the key too"
        );
        let settings = serde_json::to_value(HostSettings::default()).unwrap();
        assert!(
            settings.get("memoryExternalSources").is_none(),
            "not a HostSettings field"
        );
        let frame: Result<ClientFrame, _> = serde_json::from_value(json!({
            "type": "update_settings",
            "reqId": "r",
            "clientRequestId": "c",
            "memoryExternalSources": [{ "path": "/data/notes" }]
        }));
        if let Ok(frame) = frame {
            let back = serde_json::to_value(&frame).unwrap();
            assert!(back.get("memoryExternalSources").is_none(), "{back}");
        }
    }

    #[test]
    fn parse_human_cli_value_handles_memory_dream_model() {
        let auto = parse_human_cli_value("memoryDreamModel", r#"{"mode":"auto"}"#)
            .expect("auto dream model JSON should parse");
        assert_eq!(auto, json!({"mode": "auto"}));

        let det = parse_human_cli_value("memoryDreamModel", r#"{"mode":"deterministic_only"}"#)
            .expect("deterministic_only dream model JSON should parse");
        assert_eq!(det, json!({"mode": "deterministic_only"}));

        assert!(
            parse_human_cli_value("memoryDreamModel", "not-json").is_err(),
            "malformed JSON must return an error, never panic"
        );
        assert!(
            parse_human_cli_value("memoryDreamModel", r#"{"mode":"pinned"}"#).is_err(),
            "pinned mode without selection must be rejected by validator"
        );
    }

    #[test]
    fn human_settings_accepts_opt_out_tokens_for_memory_dream_authorized_providers() {
        let mut patch = Map::new();
        patch.insert(
            "memoryDreamAuthorizedProviders".to_owned(),
            json!(["!antigravity", "!*", "codex"]),
        );
        let frame = build_human_update_frame("req-1".to_owned(), "cid-1".to_owned(), &patch)
            .expect("opt-out and wildcard tokens must pass human settings validator");
        let serialized = serde_json::to_value(&frame).expect("serialize frame");
        assert_eq!(
            serialized["memoryDreamAuthorizedProviders"],
            json!(["!antigravity", "!*", "codex"])
        );

        let mut bad_patch = Map::new();
        bad_patch.insert("memoryDreamAuthorizedProviders".to_owned(), json!(["!123"]));
        assert!(
            build_human_update_frame("req-2".to_owned(), "cid-2".to_owned(), &bad_patch).is_err(),
            "invalid opt-out token must be rejected"
        );
    }
}

#[test]
fn external_disabled_with_redacted_secret_slots_keeps_the_secret_and_opt_out() {
    let entry = json!({
        "transport":"stdio","command":"fixture","disabled":true,
        "env":{"KEY":{"hasValue":true}}
    });
    let input = parse_mcp_server_entry(&entry).unwrap();
    assert!(
        matches!(input, McpServerInput::Stdio {enabled:false, env, ..}
        if env.get("KEY") == Some(&McpSecretInput::Keep))
    );
}

#[test]
fn default_execution_machine_is_a_person_only_string() {
    let key = "defaultExecutionMachine";
    for raw in ["last", "hub", "desk.1"] {
        let value = parse_human_cli_value(key, raw).unwrap();
        assert_eq!(value, json!(raw));
        let patch = Map::from_iter([(key.to_owned(), value)]);
        let frame = build_human_update_frame("r".into(), "c".into(), &patch).unwrap();
        assert_eq!(serde_json::to_value(frame).unwrap()[key], raw);
        assert_eq!(
            parse_cli_value(key, raw).unwrap_err().code,
            ErrorCode::PermissionDenied
        );
        assert_eq!(
            validate_patch(&patch).unwrap_err().code,
            ErrorCode::PermissionDenied
        );
    }
    for bad in [json!(""), json!("not a machine"), Value::Null, json!(true)] {
        assert!(validate_human_value_for_key(key, &bad).is_err());
    }
}
