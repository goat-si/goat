//! Unit & contract-parity tests for `settings_suite` (`MIG-05` + `PAR-12` + `PAR-08`).

use goat2_contracts::ClientFrame;
use serde_json::{Value, json};

use super::*;

fn assert_parses_as_client_frame(built: &BuiltClientFrame) -> ClientFrame {
    assert_eq!(built.schema_version, SETTINGS_SUITE_SCHEMA_VERSION);
    let parsed: ClientFrame = serde_json::from_str(&built.frame_json).unwrap_or_else(|err| {
        panic!(
            "frame `{}` failed goat2_contracts::ClientFrame deserialization: {err}\njson: {}",
            built.frame_type, built.frame_json
        )
    });
    let raw: Value = serde_json::from_str(&built.frame_json).expect("valid JSON");
    assert_eq!(raw["type"].as_str(), Some(built.frame_type));
    assert_eq!(raw["reqId"].as_str(), Some(built.req_id.as_str()));
    assert_eq!(
        raw["clientRequestId"].as_str(),
        Some(built.client_request_id.as_str())
    );
    parsed
}

fn sample_machine() -> WireMachineRefInput {
    WireMachineRefInput {
        node_id: "node-mac-studio-1".to_owned(),
        name: "Mac Studio".to_owned(),
    }
}

#[test]
fn all_18_settings_frames_match_goat2_contracts_client_frame_schema() {
    // 1. rotate_webhook_token
    let f = build_rotate_webhook_token_frame("req-1", "creq-1", "sched_1").expect("rotate");
    assert!(matches!(
        assert_parses_as_client_frame(&f),
        ClientFrame::RotateWebhookToken { .. }
    ));

    // 2. list_webhook_deliveries (both omitted and present deliveryId)
    let f_min =
        build_list_webhook_deliveries_frame("req-2a", "creq-2a", "sched_1", None).expect("list");
    assert!(!f_min.frame_json.contains("deliveryId"));
    assert!(matches!(
        assert_parses_as_client_frame(&f_min),
        ClientFrame::ListWebhookDeliveries {
            delivery_id: None,
            ..
        }
    ));
    let f_full =
        build_list_webhook_deliveries_frame("req-2b", "creq-2b", "sched_1", Some("whdel-1"))
            .expect("list full");
    assert!(matches!(
        assert_parses_as_client_frame(&f_full),
        ClientFrame::ListWebhookDeliveries {
            delivery_id: Some(_),
            ..
        }
    ));

    // 3. replay_webhook_delivery
    let f = build_replay_webhook_delivery_frame("req-3", "creq-3", "sched_1", "whdel-1")
        .expect("replay");
    assert!(matches!(
        assert_parses_as_client_frame(&f),
        ClientFrame::ReplayWebhookDelivery { .. }
    ));

    // 4. test_webhook_task (omitted and present body)
    let f_min = build_test_webhook_task_frame("req-4a", "creq-4a", "sched_1", None).expect("test");
    assert!(!f_min.frame_json.contains("\"body\""));
    assert!(matches!(
        assert_parses_as_client_frame(&f_min),
        ClientFrame::TestWebhookTask { body: None, .. }
    ));
    let f_full = build_test_webhook_task_frame(
        "req-4b",
        "creq-4b",
        "sched_1",
        Some("{\"action\":\"opened\"}"),
    )
    .expect("test full");
    assert!(matches!(
        assert_parses_as_client_frame(&f_full),
        ClientFrame::TestWebhookTask { body: Some(_), .. }
    ));

    // 5. list_app_event_catalog
    let f = build_list_app_event_catalog_frame("req-5", "creq-5").expect("catalog");
    assert!(matches!(
        assert_parses_as_client_frame(&f),
        ClientFrame::ListAppEventCatalog { .. }
    ));

    // 6. list_app_event_attempts
    let f = build_list_app_event_attempts_frame("req-6", "creq-6", "sched_1").expect("attempts");
    assert!(matches!(
        assert_parses_as_client_frame(&f),
        ClientFrame::ListAppEventAttempts { .. }
    ));

    // 7. test_app_event_task
    let f_min =
        build_test_app_event_task_frame("req-7a", "creq-7a", "sched_1", None).expect("ae min");
    assert!(!f_min.frame_json.contains("\"text\""));
    assert!(matches!(
        assert_parses_as_client_frame(&f_min),
        ClientFrame::TestAppEventTask { text: None, .. }
    ));
    let f_full = build_test_app_event_task_frame(
        "req-7b",
        "creq-7b",
        "sched_1",
        Some("Build failed on main"),
    )
    .expect("ae full");
    assert!(matches!(
        assert_parses_as_client_frame(&f_full),
        ClientFrame::TestAppEventTask { text: Some(_), .. }
    ));

    // 8. list_computer_use_apps (local & remote)
    let f_local = build_list_computer_use_apps_frame("req-8a", "creq-8a", "thread-1", None)
        .expect("cu apps local");
    assert!(matches!(
        assert_parses_as_client_frame(&f_local),
        ClientFrame::ListComputerUseApps { machine: None, .. }
    ));
    let f_remote =
        build_list_computer_use_apps_frame("req-8b", "creq-8b", "thread-1", Some(sample_machine()))
            .expect("cu apps remote");
    assert!(matches!(
        assert_parses_as_client_frame(&f_remote),
        ClientFrame::ListComputerUseApps {
            machine: Some(_),
            ..
        }
    ));

    // 9. resume_computer_use
    let f = build_resume_computer_use_frame("req-9", "creq-9", Some(sample_machine()))
        .expect("resume cu");
    assert!(matches!(
        assert_parses_as_client_frame(&f),
        ClientFrame::ResumeComputerUse {
            machine: Some(_),
            ..
        }
    ));

    // 10. stop_computer_use (with and without reason/machine)
    let f_min = build_stop_computer_use_frame("req-10a", "creq-10a", None, None).expect("stop min");
    assert!(matches!(
        assert_parses_as_client_frame(&f_min),
        ClientFrame::StopComputerUse {
            reason: None,
            machine: None,
            ..
        }
    ));
    let f_full = build_stop_computer_use_frame(
        "req-10b",
        "creq-10b",
        Some("Stopped computer use (Esc)"),
        Some(sample_machine()),
    )
    .expect("stop full");
    assert!(matches!(
        assert_parses_as_client_frame(&f_full),
        ClientFrame::StopComputerUse {
            reason: Some(_),
            machine: Some(_),
            ..
        }
    ));

    // 11. revoke_computer_use_app
    let f = build_revoke_computer_use_app_frame(
        "req-11",
        "creq-11",
        "thread-1",
        "Notes",
        Some(sample_machine()),
    )
    .expect("revoke cu");
    assert!(matches!(
        assert_parses_as_client_frame(&f),
        ClientFrame::RevokeComputerUseApp {
            machine: Some(_),
            ..
        }
    ));

    // 12. computer_use_permissions
    let f = build_computer_use_permissions_frame("req-12", "creq-12", None).expect("cu perms");
    assert!(matches!(
        assert_parses_as_client_frame(&f),
        ClientFrame::ComputerUsePermissions { machine: None, .. }
    ));

    // 13. rescan_global_skills (minimal & full)
    let f_min = build_rescan_global_skills_frame("req-13a", "creq-13a", None, None, None, None)
        .expect("rescan min");
    assert!(!f_min.frame_json.contains("threadId"));
    assert!(!f_min.frame_json.contains("includeBuiltIn"));
    assert!(matches!(
        assert_parses_as_client_frame(&f_min),
        ClientFrame::RescanGlobalSkills {
            thread_id: None,
            machine: None,
            cwd: None,
            include_built_in: None,
            ..
        }
    ));
    let f_full = build_rescan_global_skills_frame(
        "req-13b",
        "creq-13b",
        Some("thread-1"),
        Some(sample_machine()),
        Some("/Users/dev/project"),
        Some(true),
    )
    .expect("rescan full");
    assert!(matches!(
        assert_parses_as_client_frame(&f_full),
        ClientFrame::RescanGlobalSkills {
            thread_id: Some(_),
            machine: Some(_),
            cwd: Some(_),
            include_built_in: Some(true),
            ..
        }
    ));

    // 14. list_bot_notes
    let f = build_list_bot_notes_frame("req-14", "creq-14", "bot-1").expect("list bot notes");
    assert!(matches!(
        assert_parses_as_client_frame(&f),
        ClientFrame::ListBotNotes { .. }
    ));

    // 15. write_bot_notes (both with and without expectedRevision)
    let f_min = build_write_bot_notes_frame("req-15a", "creq-15a", "bot-1", "", None)
        .expect("write bot notes clear");
    assert!(!f_min.frame_json.contains("expectedRevision"));
    assert!(matches!(
        assert_parses_as_client_frame(&f_min),
        ClientFrame::WriteBotNotes {
            expected_revision: None,
            ..
        }
    ));
    let f_full =
        build_write_bot_notes_frame("req-15b", "creq-15b", "bot-1", "hello", Some("rev-1"))
            .expect("write bot notes rev");
    assert!(matches!(
        assert_parses_as_client_frame(&f_full),
        ClientFrame::WriteBotNotes {
            expected_revision: Some(_),
            ..
        }
    ));

    // 16. fleet_update_check
    let f_min =
        build_fleet_update_check_frame("req-16a", "creq-16a", None, None, None).expect("fleet min");
    assert!(matches!(
        assert_parses_as_client_frame(&f_min),
        ClientFrame::FleetUpdateCheck {
            include_runtimes: None,
            force: None,
            hosts: None,
            ..
        }
    ));
    let f_full = build_fleet_update_check_frame(
        "req-16b",
        "creq-16b",
        Some(true),
        Some(false),
        Some(vec!["local".to_owned(), "build-linux-1".to_owned()]),
    )
    .expect("fleet full");
    assert!(matches!(
        assert_parses_as_client_frame(&f_full),
        ClientFrame::FleetUpdateCheck {
            include_runtimes: Some(true),
            force: Some(false),
            hosts: Some(_),
            ..
        }
    ));

    // 17. read_appearance
    let f = build_read_appearance_frame("req-17", "creq-17").expect("appearance");
    assert!(matches!(
        assert_parses_as_client_frame(&f),
        ClientFrame::ReadAppearance { .. }
    ));

    // 18. proactive_action (all 12 variants via JSON builder!)
    let proactive_payloads = [
        r#"{"action":"get_status"}"#,
        r#"{"action":"list_briefings","limit":20}"#,
        r#"{"action":"run_now","forceIncludeRecent":true}"#,
        r#"{"action":"dismiss_briefing","briefingId":"br_1"}"#,
        r#"{"action":"mark_briefing_read","briefingId":"br_1"}"#,
        r#"{"action":"snooze_item","causeKey":"pr:42","untilMs":1766200000000}"#,
        r#"{"action":"mute_source","kind":"github","sourceId":"goat-si/goat","muted":true}"#,
        r#"{"action":"prepare_draft_send","draftId":"dr_1"}"#,
        r#"{"action":"send_draft","draftId":"dr_1","approvalNonce":"nonce-1","expectedChannelId":"C123","expectedThreadTs":"1700.1","text":"LGTM","approvedTextSha256":"abc123"}"#,
        r#"{"action":"discard_draft","draftId":"dr_1"}"#,
        r#"{"action":"update_discord_token"}"#,
        r#"{"action":"update_discord_token","token":"bot-token-value"}"#,
        r#"{"action":"list_audit","limit":50}"#,
    ];
    for (idx, payload) in proactive_payloads.iter().enumerate() {
        let f = build_proactive_action_frame_from_json(
            &format!("req-18-{idx}"),
            &format!("creq-18-{idx}"),
            payload,
        )
        .unwrap_or_else(|e| panic!("proactive payload #{idx} failed: {e}"));
        assert!(matches!(
            assert_parses_as_client_frame(&f),
            ClientFrame::ProactiveAction { .. }
        ));
    }
}

#[test]
fn frame_builders_reject_invalid_inputs_and_never_echo_secrets() {
    assert!(build_rotate_webhook_token_frame("", "c", "sched_1").is_err());
    assert!(build_rotate_webhook_token_frame("r", "c", "").is_err());
    assert!(build_stop_computer_use_frame("r", "c", Some(" leading "), None).is_err());
    assert!(build_stop_computer_use_frame("r", "c", Some("line\nbreak"), None).is_err());
    assert!(build_revoke_computer_use_app_frame("r", "c", "t1", " Notes ", None).is_err());
    assert!(
        build_computer_use_permissions_frame(
            "r",
            "c",
            Some(WireMachineRefInput {
                node_id: "-bad-leading-dash".to_owned(),
                name: "Valid".to_owned(),
            })
        )
        .is_err()
    );
    assert!(build_test_webhook_task_frame("r", "c", "sched_1", Some(&"a".repeat(65_537))).is_err());
    assert!(
        build_test_app_event_task_frame("r", "c", "sched_1", Some(&"a".repeat(8_001))).is_err()
    );
    assert!(build_rescan_global_skills_frame("r", "c", None, None, Some(""), None).is_err());

    // Closed schema rejects unknown field on proactive_action
    assert!(
        build_proactive_action_frame_from_json(
            "r",
            "c",
            r#"{"action":"get_status","extraField":true}"#
        )
        .is_err()
    );

    // Discord token secret is never echoed in Debug or error strings
    let secret = "super-secret-discord-token-xyz";
    let err = build_proactive_action_frame_from_json(
        "r",
        "c",
        &format!(r#"{{"action":"update_discord_token","token":"{secret}\n"}}"#),
    )
    .expect_err("control char in token must fail");
    assert!(!err.to_string().contains(secret));

    let dbg = format!(
        "{:?}",
        ProactiveActionInput::UpdateDiscordToken {
            token: Some(secret.to_owned())
        }
    );
    assert!(!dbg.contains(secret));
    assert!(dbg.contains("[REDACTED]"));
}

#[test]
fn notification_preferences_partial_patch_preserves_sibling_keys_and_validates_bounds() {
    let mut store = SettingsSuiteStore::new();

    // Seed initial full notification preferences including an unknown future host sibling key.
    let (rev1, _) = store
        .merge_notification_preferences_json(
            "env-mac",
            &json!({
                "notifications": {
                    "agentScope": "owned_agents_only",
                    "turnCompleteMode": "long_only",
                    "phoneOnlyWhenAway": true,
                    "awayAfterSecs": 120,
                    "heldEscalationSecs": 45,
                    "muteExemptNeedsYou": true,
                    "quietHours": {
                        "enabled": true,
                        "start": "22:30",
                        "end": "07:15",
                        "timezone": "Asia/Seoul",
                        "futureQuietFlag": "keep-me"
                    },
                    "futureSiblingKey": { "nested": 42 }
                },
                "goatBotAlerts": "needs_you"
            })
            .to_string(),
        )
        .expect("initial seed");
    assert_eq!(rev1, 1);

    // Partial patch touches ONLY `phoneOnlyWhenAway` and `quietHours.enabled`.
    let (rev2, patch_envelope_json) = store
        .merge_notification_preferences_json(
            "env-mac",
            r#"{"phoneOnlyWhenAway":false,"quietHours":{"enabled":false}}"#,
        )
        .expect("partial patch");
    assert_eq!(rev2, 2);

    let env: Value = serde_json::from_str(&patch_envelope_json).expect("valid envelope");
    assert_eq!(env["schemaVersion"], 1);
    assert_eq!(env["environmentId"], "env-mac");
    assert_eq!(env["section"], "notifications");
    assert_eq!(env["revision"], 2);

    let data = &env["data"];
    assert_eq!(data["phoneOnlyWhenAway"], false);
    // Sibling canonical keys MUST remain untouched
    assert_eq!(data["agentScope"], "owned_agents_only");
    assert_eq!(data["turnCompleteMode"], "long_only");
    assert_eq!(data["awayAfterSecs"], 120);
    assert_eq!(data["heldEscalationSecs"], 45);
    assert_eq!(data["muteExemptNeedsYou"], true);
    assert_eq!(data["goatBotAlerts"], "needs_you");
    // Unknown sibling keys MUST remain untouched
    assert_eq!(data["futureSiblingKey"]["nested"], 42);
    // Nested quietHours siblings MUST remain untouched
    assert_eq!(data["quietHours"]["enabled"], false);
    assert_eq!(data["quietHours"]["start"], "22:30");
    assert_eq!(data["quietHours"]["end"], "07:15");
    assert_eq!(data["quietHours"]["timezone"], "Asia/Seoul");
    assert_eq!(data["quietHours"]["futureQuietFlag"], "keep-me");

    // Atomic validation failure: bad awayAfterSecs must NOT mutate stored state or revision!
    let bad = store.merge_notification_preferences_json(
        "env-mac",
        r#"{"phoneOnlyWhenAway":true,"awayAfterSecs":3}"#,
    );
    assert!(bad.is_err());
    assert_eq!(store.revision("env-mac").expect("rev"), 2);
    let snap = store.snapshot_environment("env-mac").expect("snap");
    assert!(!snap.notifications.phone_only_when_away);
    assert_eq!(snap.notifications.away_after_secs, 120);

    // Explicit null clears optional fields without touching siblings
    let (rev3, _) = store
        .merge_notification_preferences_json("env-mac", r#"{"agentScope":null,"quietHours":null}"#)
        .expect("clear optionals");
    assert_eq!(rev3, 3);
    let snap = store.snapshot_environment("env-mac").expect("snap");
    assert!(snap.notifications.agent_scope.is_none());
    assert!(snap.notifications.quiet_hours.is_none());
    assert_eq!(snap.notifications.away_after_secs, 120);
    assert_eq!(snap.notifications.extra["futureSiblingKey"]["nested"], 42);
}

#[test]
fn per_environment_hydration_covers_all_settings_suite_domains_and_redacts_webhook_secrets() {
    let mut store = SettingsSuiteStore::new();

    // 1. Provider Accounts + incremental authState merge
    store
        .hydrate_section_json(
            "env-a",
            SettingsSection::ProviderAccounts,
            &json!({
                "providers": [
                    { "instanceId": "codex", "driver": "codex", "enabled": true },
                    { "instanceId": "claude", "driver": "claude", "enabled": true }
                ]
            })
            .to_string(),
        )
        .expect("providers");
    store
        .hydrate_section_json(
            "env-a",
            SettingsSection::ProviderAccounts,
            &json!({
                "authState": { "instanceId": "codex", "phase": "ready" }
            })
            .to_string(),
        )
        .expect("auth state");

    // 2. Global & Project Skills
    store
        .hydrate_section_json(
            "env-a",
            SettingsSection::Skills,
            &json!({
                "globalSkills": {
                    "globalSkillsDir": "/Users/dev/.agents/skills",
                    "skills": [{ "name": "goat-discipline" }]
                },
                "disabledBuiltInSkills": ["goat-docs", "goat-docs"]
            })
            .to_string(),
        )
        .expect("global skills");
    store
        .hydrate_section_json(
            "env-a",
            SettingsSection::Skills,
            &json!({
                "cwd": "/Users/dev/repo",
                "skills": [{ "name": "repo-skill" }]
            })
            .to_string(),
        )
        .expect("project skills");

    // 3. MCP Servers (list + single upsert)
    store
        .hydrate_section_json(
            "env-a",
            SettingsSection::McpServers,
            &json!({
                "mcpServers": [{ "name": "github", "enabled": true }]
            })
            .to_string(),
        )
        .expect("mcp list");
    store
        .hydrate_section_json(
            "env-a",
            SettingsSection::McpServers,
            &json!({
                "mcpServer": { "name": "linear", "enabled": false }
            })
            .to_string(),
        )
        .expect("mcp upsert");

    // 4. Scheduled Tasks
    store
        .hydrate_section_json(
            "env-a",
            SettingsSection::ScheduledTasks,
            &json!({
                "scheduledTasks": [
                    { "id": "sched_1", "title": "Nightly", "enabled": true, "webhookSecretOnce": "whsec_leak_1" }
                ]
            })
            .to_string(),
        )
        .expect("scheduled tasks");

    // 5. Webhooks & Deliveries + Rotation (must strip webhookSecretOnce!)
    store
        .hydrate_section_json(
            "env-a",
            SettingsSection::Webhooks,
            &json!({
                "scheduledTaskId": "sched_1",
                "webhookDeliveries": [
                    { "id": "whdel-1", "taskId": "sched_1", "outcome": "accepted" }
                ],
                "scheduledTaskWebhookRotation": {
                    "scheduledTaskId": "sched_1",
                    "webhookSecretOnce": "whsec_secret_do_not_cache",
                    "secretAlreadyRevealed": true
                }
            })
            .to_string(),
        )
        .expect("webhooks");

    // 6. App Events Catalog & Attempts
    store
        .hydrate_section_json(
            "env-a",
            SettingsSection::AppEvents,
            &json!({
                "appEventCatalog": [
                    { "provider": "github", "connectionId": "gh-1", "label": "goat-si/goat", "available": true }
                ],
                "appEventAttempts": [
                    { "id": "att-1", "taskId": "sched_1", "outcome": "started" }
                ]
            })
            .to_string(),
        )
        .expect("app events");

    // 7. Computer Use Apps, Permissions & Control State
    store
        .hydrate_section_json(
            "env-a",
            SettingsSection::ComputerUse,
            &json!({
                "computerUsePermissions": { "platform": "macos", "readiness": "ready" },
                "computerUseState": { "emergencyStopped": false },
                "computerUseApps": { "threadId": "thread-1", "apps": [{ "app": "Notes" }] }
            })
            .to_string(),
        )
        .expect("computer use");

    // 8. Bot Notes
    store
        .hydrate_section_json(
            "env-a",
            SettingsSection::BotNotes,
            &json!({
                "botId": "bot-1",
                "notes": { "revision": "rev-9", "notes": [{ "id": "n1", "text": "hello" }], "truncated": false }
            })
            .to_string(),
        )
        .expect("bot notes");

    // 9. Fleet Update Status
    store
        .hydrate_section_json(
            "env-a",
            SettingsSection::FleetUpdate,
            &json!({
                "fleetUpdateCheck": {
                    "checkedAt": "2026-12-20T14:00:00Z",
                    "checkingMore": false,
                    "appAndServers": [
                        { "id": "other", "isLocal": false, "updateAvailable": true, "availableVersion": "2.0.1" },
                        { "id": "env-a", "isLocal": true, "updateAvailable": true, "availableVersion": "2.1.0" }
                    ]
                }
            })
            .to_string(),
        )
        .expect("fleet update");

    // 10. Appearance & Proactive
    store
        .hydrate_section_json(
            "env-a",
            SettingsSection::Appearance,
            &json!({ "appearance": { "themeMode": "dark" } }).to_string(),
        )
        .expect("appearance");
    store
        .hydrate_section_json(
            "env-a",
            SettingsSection::Proactive,
            &json!({ "proactive": { "status": { "enabled": true, "unreadBriefings": 2 } } })
                .to_string(),
        )
        .expect("proactive");

    // Verify complete canonical snapshot JSON
    let (rev, full_json) = store
        .snapshot_environment_json("env-a")
        .expect("full snapshot");
    assert_eq!(rev, 14);
    // Secrets MUST NEVER appear in cached snapshot JSON
    assert!(!full_json.contains("whsec_leak_1"));
    assert!(!full_json.contains("whsec_secret_do_not_cache"));

    let full: Value = serde_json::from_str(&full_json).expect("valid snapshot JSON");
    assert_eq!(full["schemaVersion"], 1);
    assert_eq!(full["environmentId"], "env-a");
    assert_eq!(
        full["providerAccounts"]["accounts"]["codex"]["driver"],
        "codex"
    );
    assert_eq!(
        full["providerAccounts"]["authStates"]["codex"]["phase"],
        "ready"
    );
    assert_eq!(
        full["skills"]["globalSkillsDir"],
        "/Users/dev/.agents/skills"
    );
    assert_eq!(
        full["skills"]["disabledBuiltInSkills"],
        json!(["goat-docs"])
    );
    assert_eq!(
        full["skills"]["projectSkills"]["/Users/dev/repo"][0]["name"],
        "repo-skill"
    );
    assert_eq!(full["mcpServers"]["servers"]["github"]["enabled"], true);
    assert_eq!(full["mcpServers"]["servers"]["linear"]["enabled"], false);
    assert_eq!(
        full["scheduledTasks"]["tasks"]["sched_1"]["hasRotatedSecret"],
        true
    );
    assert_eq!(
        full["webhooks"]["deliveriesByTask"]["sched_1"][0]["id"],
        "whdel-1"
    );
    assert_eq!(
        full["webhooks"]["rotationMetaByTask"]["sched_1"]["hasRotatedSecret"],
        true
    );
    assert_eq!(full["appEvents"]["catalog"][0]["provider"], "github");
    assert_eq!(
        full["appEvents"]["attemptsByTask"]["sched_1"][0]["id"],
        "att-1"
    );
    assert_eq!(full["computerUse"]["permissions"]["readiness"], "ready");
    assert_eq!(
        full["computerUse"]["allowedAppsByThread"]["thread-1"][0]["app"],
        "Notes"
    );
    assert_eq!(full["botNotes"]["byBot"]["bot-1"]["revision"], "rev-9");
    assert_eq!(full["fleetUpdate"]["availableVersion"], "2.1.0");
    assert_eq!(full["appearance"]["appearance"]["themeMode"], "dark");
    assert_eq!(full["proactive"]["status"]["unreadBriefings"], 2);

    // Multi-environment isolation: env-b stays completely untouched & default!
    let (rev_b, env_b_json) = store.snapshot_environment_json("env-b").expect("env-b");
    assert_eq!(rev_b, 0);
    let env_b: Value = serde_json::from_str(&env_b_json).expect("valid env-b JSON");
    assert_eq!(env_b["providerAccounts"]["hydrated"], false);
    assert_eq!(env_b["notifications"]["phoneOnlyWhenAway"], false);

    assert_eq!(store.list_environments(), vec!["env-a".to_owned()]);
    assert!(store.remove_environment("env-a").expect("remove"));
    assert!(!store.remove_environment("env-a").expect("remove again"));
    assert!(store.list_environments().is_empty());
}

#[test]
fn provider_accounts_hydration_preserves_aside_share_active_thread_mcp() {
    let mut store = SettingsSuiteStore::new();
    let payload = json!({
        "providers": [
            {
                "instanceId": "aside",
                "driver": "aside",
                "enabled": true,
                "shareActiveThreadMcp": true,
                "probe": { "installed": true, "status": "ready", "auth": { "status": "authenticated" } }
            },
            {
                "instanceId": "aside-off",
                "driver": "aside",
                "enabled": true,
                "probe": { "installed": true, "status": "warning", "auth": { "status": "unauthenticated" } }
            }
        ]
    });

    store
        .hydrate_section_json(
            "env-aside",
            SettingsSection::ProviderAccounts,
            &payload.to_string(),
        )
        .expect("hydrate provider accounts");

    let (_, json_str) = store
        .snapshot_environment_json("env-aside")
        .expect("snapshot");
    let snap: Value = serde_json::from_str(&json_str).expect("valid JSON");
    assert_eq!(
        snap["providerAccounts"]["accounts"]["aside"]["shareActiveThreadMcp"],
        json!(true)
    );
    assert!(
        snap["providerAccounts"]["accounts"]["aside-off"]
            .get("shareActiveThreadMcp")
            .is_none()
    );
}

#[test]
fn environment_capacity_cap_enforced() {
    let mut store = SettingsSuiteStore::new();
    for i in 0..MAX_ENVIRONMENTS {
        store
            .merge_notification_preferences_json(
                &format!("env-{i:03}"),
                r#"{"phoneOnlyWhenAway":true}"#,
            )
            .expect("within cap");
    }
    let overflow =
        store.merge_notification_preferences_json("env-overflow", r#"{"phoneOnlyWhenAway":false}"#);
    assert!(matches!(
        overflow,
        Err(SettingsSuiteDomainError::CapacityExceeded { .. })
    ));
}

#[test]
fn phone_delivery_and_its_mirror_always_say_the_same() {
    let mut state = super::types::NotificationPreferencesState::default();
    let mut merge = |patch: Value| {
        super::notifications::merge_notification_patch(&mut state, &patch).unwrap();
        let sent = serde_json::to_value(&state).unwrap();
        (
            sent.get("phoneDelivery").cloned(),
            sent["phoneOnlyWhenAway"].clone(),
        )
    };
    // A host from before the member: only the older one, and nothing new is sent to it.
    assert_eq!(
        merge(json!({ "phoneOnlyWhenAway": true })),
        (None, json!(true))
    );
    // A host that has it.
    let away = (Some(json!("when_away")), json!(true));
    let always = (Some(json!("always")), json!(false));
    assert_eq!(
        merge(json!({ "phoneDelivery": "always", "phoneOnlyWhenAway": false })),
        always
    );
    // The settings page changes one member.
    assert_eq!(merge(json!({ "phoneOnlyWhenAway": true })), away);
    assert_eq!(merge(json!({ "phoneOnlyWhenAway": false })), always);
    assert_eq!(merge(json!({ "phoneDelivery": "when_away" })), away);
    assert_eq!(merge(json!({ "awayAfterSecs": 90 })), away);
}
