//! Regression tests covering every C-Gate Round 1 finding (P1-1..5, P2-1..3, P3-1..2).

use serde_json::{Value, json};

use super::*;

#[test]
fn p1_1_cumulative_map_and_array_capacity_caps_enforced_while_updates_succeed() {
    let mut store = SettingsSuiteStore::new();

    // Notifications extra keys cap (64)
    for i in 0..64 {
        store
            .merge_notification_preferences_json("env-cap", &format!(r#"{{"k{i}":{i}}}"#))
            .expect("within extra cap");
    }
    // Updating existing key at cap MUST succeed
    store
        .merge_notification_preferences_json("env-cap", r#"{"k0":999}"#)
        .expect("updating existing extra key at cap succeeds");
    // Inserting 65th distinct key MUST fail
    assert!(matches!(
        store.merge_notification_preferences_json("env-cap", r#"{"k64":64}"#),
        Err(SettingsSuiteDomainError::CapacityExceeded { .. })
    ));

    // QuietHours extra keys cap (64)
    for i in 0..64 {
        store
            .merge_notification_preferences_json(
                "env-cap",
                &format!(r#"{{"quietHours":{{"q{i}":{i}}}}}"#),
            )
            .expect("within quietHours extra cap");
    }
    assert!(matches!(
        store.merge_notification_preferences_json("env-cap", r#"{"quietHours":{"q64":64}}"#),
        Err(SettingsSuiteDomainError::CapacityExceeded { .. })
    ));

    // ComputerUse apps array cap (256 matching goat2_contracts::ComputerUseApps)
    let too_many_apps: Vec<Value> = (0..257)
        .map(|i| json!({"app": format!("App{i}")}))
        .collect();
    assert!(matches!(
        store.hydrate_section_json(
            "env-cap",
            SettingsSection::ComputerUse,
            &json!({"computerUseApps":{"threadId":"t1","apps":too_many_apps}}).to_string()
        ),
        Err(SettingsSuiteDomainError::CapacityExceeded { .. })
    ));

    // Cumulative single-upsert cap on mcpServer (512)
    for i in 0..512 {
        store
            .hydrate_section_json(
                "env-cap",
                SettingsSection::McpServers,
                &json!({"mcpServer":{"name":format!("srv-{i}"),"enabled":true}}).to_string(),
            )
            .expect("within mcp cap");
    }
    // Update existing server at cap MUST succeed
    store
        .hydrate_section_json(
            "env-cap",
            SettingsSection::McpServers,
            &json!({"mcpServer":{"name":"srv-0","enabled":false}}).to_string(),
        )
        .expect("update existing server at cap");
    // 513th distinct server MUST fail
    assert!(matches!(
        store.hydrate_section_json(
            "env-cap",
            SettingsSection::McpServers,
            &json!({"mcpServer":{"name":"srv-overflow","enabled":true}}).to_string(),
        ),
        Err(SettingsSuiteDomainError::CapacityExceeded { .. })
    ));
}

#[test]
fn p1_2_webhooks_handles_real_rotate_result_shape_and_recursive_secret_redaction() {
    let mut store = SettingsSuiteStore::new();
    let payload = json!({
        "scheduledTaskWebhookRotation": {
            "task": {
                "scheduledTaskId": "sched_real_1",
                "title": "CI hook",
                "webhookSecretOnce": "whsec_nested_secret"
            },
            "webhookSecretOnce": "whsec_top_secret",
            "secretAlreadyRevealed": false
        }
    });
    let (_, json_out) = store
        .hydrate_section_json("env-1", SettingsSection::Webhooks, &payload.to_string())
        .expect("real RotateWebhookTokenResult shape must succeed");

    assert!(!json_out.contains("whsec_nested_secret"));
    assert!(!json_out.contains("whsec_top_secret"));
    let parsed: Value = serde_json::from_str(&json_out).expect("json");
    let meta = &parsed["data"]["rotationMetaByTask"]["sched_real_1"];
    assert_eq!(meta["hasRotatedSecret"], true);
    assert_eq!(meta["secretAlreadyRevealed"], true);
    assert_eq!(meta["task"]["hasRotatedSecret"], true);
    assert_eq!(meta["task"]["secretAlreadyRevealed"], true);
}

#[test]
fn p1_3_mcp_servers_hydrates_real_host_settings_map_shape() {
    let mut store = SettingsSuiteStore::new();
    let host_frame_settings = json!({
        "type": "settings",
        "settings": {
            "mcpServers": {
                "github": { "command": "npx", "enabled": true },
                "linear": { "url": "https://mcp.linear.app", "enabled": false }
            }
        }
    });
    let (_, json_out) = store
        .hydrate_section_json(
            "env-1",
            SettingsSection::McpServers,
            &host_frame_settings.to_string(),
        )
        .expect("HostFrame::Settings mcpServers object map must succeed");

    let parsed: Value = serde_json::from_str(&json_out).expect("json");
    assert_eq!(parsed["data"]["servers"]["github"]["command"], "npx");
    assert_eq!(parsed["data"]["servers"]["linear"]["enabled"], false);
}

#[test]
fn p1_4_computer_use_hydrates_flat_permissions_with_state_field() {
    let mut store = SettingsSuiteStore::new();
    let flat_perms = json!({
        "platform": "macos",
        "state": "ready",
        "accessibility": "granted",
        "screenRecording": "granted",
        "nextStep": null,
        "panes": [],
        "checkedAt": "2026-12-20T14:00:00Z"
    });
    let (_, json_out) = store
        .hydrate_section_json(
            "env-1",
            SettingsSection::ComputerUse,
            &flat_perms.to_string(),
        )
        .expect("flat ComputerUsePermissions with `state` must succeed");

    let parsed: Value = serde_json::from_str(&json_out).expect("json");
    assert_eq!(parsed["data"]["permissions"]["state"], "ready");
    assert_eq!(parsed["data"]["permissions"]["platform"], "macos");
}

#[test]
fn p1_5_and_p2_2_notifications_handles_host_frame_settings_and_rejects_bad_wrappers_and_signed_hhmm()
 {
    let mut store = SettingsSuiteStore::new();

    // HostFrame::Settings applies BOTH settings.goatBotAlerts and settings.notifications
    let (_, out) = store
        .merge_notification_preferences_json(
            "env-1",
            &json!({
                "type": "settings",
                "settings": {
                    "goatBotAlerts": "off",
                    "notifications": {
                        "phoneOnlyWhenAway": false,
                        "awayAfterSecs": 75
                    }
                }
            })
            .to_string(),
        )
        .expect("HostFrame::Settings notifications merge");
    let parsed: Value = serde_json::from_str(&out).expect("json");
    assert_eq!(parsed["data"]["goatBotAlerts"], "off");
    assert_eq!(parsed["data"]["phoneOnlyWhenAway"], false);
    assert_eq!(parsed["data"]["awayAfterSecs"], 75);

    // HostFrame::Settings with ONLY settings.goatBotAlerts also succeeds without corrupting extra
    store
        .merge_notification_preferences_json(
            "env-1",
            &json!({"settings": {"goatBotAlerts": "needs_you"}}).to_string(),
        )
        .expect("settings.goatBotAlerts only");
    let snap = store.snapshot_environment("env-1").expect("snap");
    assert_eq!(
        snap.notifications.goat_bot_alerts.as_deref(),
        Some("needs_you")
    );
    assert!(!snap.notifications.extra.contains_key("settings"));

    // Malformed wrapper keys must fail instead of inserting into `extra`
    assert!(
        store
            .merge_notification_preferences_json("env-1", r#"{"notifications":null}"#)
            .is_err()
    );
    assert!(
        store
            .merge_notification_preferences_json("env-1", r#"{"notifications":"bad"}"#)
            .is_err()
    );
    assert!(
        store
            .merge_notification_preferences_json("env-1", r#"{"settings":{}}"#)
            .is_err()
    );
    assert!(
        store
            .merge_notification_preferences_json("env-1", r#"{"settings":null}"#)
            .is_err()
    );

    // Strict HH:MM rejects leading `+` or `-`
    assert!(
        store
            .merge_notification_preferences_json("env-1", r#"{"quietHours":{"start":"+1:+5"}}"#)
            .is_err()
    );
    assert!(
        store
            .merge_notification_preferences_json("env-1", r#"{"quietHours":{"end":"-1:00"}}"#)
            .is_err()
    );
}

#[test]
fn p2_1_p2_3_p3_1_p3_2_debug_redaction_skills_settings_and_validators() {
    // P2-1: BuiltClientFrame Debug redacts frame_json (never leaks Discord token)
    let secret = "discord_super_secret_token_999";
    let built = build_proactive_action_frame_from_json(
        "r1",
        "c1",
        &format!(r#"{{"action":"update_discord_token","token":"{secret}"}}"#),
    )
    .expect("build discord token frame");
    let dbg = format!("{built:?}");
    assert!(!dbg.contains(secret));
    assert!(dbg.contains("[REDACTED"));

    // P2-3: hydrate_skills reads settings.disabledBuiltInSkills and preserves globalSkills even with cwd
    let mut store = SettingsSuiteStore::new();
    store
        .hydrate_section_json(
            "env-1",
            SettingsSection::Skills,
            &json!({
                "cwd": "/tmp/ws",
                "globalSkills": {
                    "globalSkillsDir": "/home/dev/.agents/skills",
                    "skills": [{ "name": "global-one" }]
                },
                "settings": {
                    "disabledBuiltInSkills": ["goat-docs"]
                }
            })
            .to_string(),
        )
        .expect("hydrate skills with globalSkills + cwd + settings");
    let snap = store.snapshot_environment("env-1").expect("snap");
    assert_eq!(snap.skills.global_skills.len(), 1);
    assert!(snap.skills.project_skills.is_empty());
    assert_eq!(snap.skills.disabled_built_in_skills, vec!["goat-docs"]);

    // P3-1: U+0085 (NEL) is NOT trimmed as ECMAScript whitespace; rejected as control char
    assert!(
        build_computer_use_permissions_frame(
            "r",
            "c",
            Some(WireMachineRefInput {
                node_id: "mac-1".to_owned(),
                name: "\u{0085}Mac".to_owned(),
            }),
        )
        .is_err()
    );

    // P3-2: whitespace-only entity IDs rejected
    assert!(build_rotate_webhook_token_frame("r", "c", "   ").is_err());
    assert!(build_list_bot_notes_frame("r", "c", "\t ").is_err());
    assert!(build_list_computer_use_apps_frame("r", "c", "  ", None).is_err());
}
