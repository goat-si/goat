use goat2_contracts::{
    ClientFrame, CommandValue, DevImportReport, DevImportSectionStatus, DevImportStatus,
    HostAdmission, HostDiskPressure, HostFrame, HostPressure, HostPressureLevel, codegen,
};
use serde_json::json;

#[test]
fn dev_import_client_frames_are_closed_and_round_trip() {
    let schema = codegen::schema_value::<ClientFrame>();
    let validator = jsonschema::validator_for(&schema).expect("compile ClientFrame schema");

    for frame_type in ["import_from_dev", "dismiss_dev_import_offer"] {
        let valid = json!({
            "type": frame_type,
            "reqId": "r1",
            "clientRequestId": "c1",
        });
        assert!(
            validator.is_valid(&valid),
            "schema must accept {frame_type}: {valid}"
        );
        let decoded: ClientFrame = serde_json::from_value(valid.clone()).expect("decode frame");
        assert_eq!(decoded.client_request_id(), Some("c1"));
        assert_eq!(serde_json::to_value(&decoded).unwrap(), valid);

        // Closed frame rejects unknown fields.
        let extra = json!({
            "type": frame_type,
            "reqId": "r1",
            "clientRequestId": "c1",
            "sourceDir": "/etc/passwd",
        });
        assert!(
            !validator.is_valid(&extra),
            "schema must reject extra field on {frame_type}"
        );
        assert!(
            serde_json::from_value::<ClientFrame>(extra).is_err(),
            "serde must reject extra field on {frame_type}"
        );
    }
}

#[test]
fn dev_import_status_and_report_are_absent_only_and_round_trip() {
    let host_schema = codegen::schema_value::<HostFrame>();
    let host_validator = jsonschema::validator_for(&host_schema).expect("compile HostFrame schema");

    let status_frame = HostFrame::HostStatus {
        vault_fence: None,
        vault_lock: None,
        contracts_version: 0,
        remote_thread_commands: false,
        remote_secret_answers: false,
        decision_free_text: false,
        push: false,
        launch_pages: false,
        cross_machine_launch_pages: false,
        descendant_pages: false,
        fleet_thread_pages: false,
        archived_pages: false,
        zero_idle_bootstrap: false,
        remote_assets: false,
        remote_artifacts: false,
        artifact_library: false,
        remote_artifact_library: false,
        artifact_shares: false,
        artifact_ai: false,
        thread_groups: false,
        external_jobs: false,
        codex_hooks: false,
        board_ws: false,
        board_ws_v2: false,
        mobile_routine_crud: false,
        board_resolve: false,
        remote_board: false,
        remote_skills: false,
        remote_projects: false,
        checkpoint_revert_markers: false,
        remote_preview: false,
        fleet_usage: false,
        sub_id: "hs-1".into(),
        provider_routes: Vec::new(),
        pressure: HostPressure {
            level: HostPressureLevel::Ok,
            hard_hold: None,
            since: "2026-12-03T00:00:00Z".into(),
            reasons: vec![],
            load_per_core: None,
            event_loop_delay_ms: None,
        },
        disk: HostDiskPressure {
            level: HostPressureLevel::Ok,
            since: "2026-12-03T00:00:00Z".into(),
            available_bytes: 100,
            total_bytes: 200,
        },
        admission: HostAdmission {
            running: 0,
            waiting: 0,
            waiting_thread_ids: vec![],
            max_runs: None,
        },
        folders_not_responding: vec![],
        phones: None,
        workspace_files_thread_scope: false,
        remote_panels: false,
        remote_mark_read: false,
        mark_read_many: false,
        read_attended: false,
        remote_delete_archive: false,
        multi_folder_threads: false,
        remote_side_chat_fork: false,
        checkpoint_restore_plan: false,
        remote_more_thread_commands: false,
        remote_thread_workspace: false,
        remote_remove_worktree: false,
        remote_worktree_scripts: false,
        remote_conversation_branching: false,
        storage_cleanup_background: false,
        remote_merge_and_receipts: false,
        soft_delete_receipts: None,
        remote_settings: false,
        remote_provider_setup: false,
        remote_provider_flows: false,
        secret_intake: false,
        remote_vault: false,
        machine_check: false,
        secret_providers: false,
        project_servers: false,
        remote_storage: false,
        remote_skills_mcp: false,
        remote_mcp_edit: false,
        remote_source_control: false,
        remote_computer_use: false,
        remote_devices: false,
        remote_memory: false,
        execution_machine_defaults: false,
        remote_bots: false,
        remote_routines: false,
        remote_secrets: false,
        vault_items: false,
        remote_fleet_routing: false,
        remote_usage_ledger: false,
        keybindings: false,
        appearance_sync: false,
        appearance_review: false,
        theme_studio: false,
        storage_measure: false,
        storage_compact: false,
        keep_awake_while_agents_work: false,
        artifacts: false,
        lan_connections: None,
        pool_owner: None,
        pool_main: None,
        pool_brain: None,
        computer_use_apps: false,
        desktop_apps: false,
        computer_use_permissions: false,
        computer_use_permission_guide: false,
        screen_relay: false,
        screen_relay_cap_update: false,
        screen_relay_ready: false,
        screen_relay_owner_metadata: false,
        screen_relay_refusal_diagnostic: false,
        git_text_generation: false,
        forge: false,
        vcs_live_status: false,
        thread_pr_tracking: false,
        git_pull: false,
        secrets: false,
        slack_channel: false,
        bot_channels: false,
        sidecars: false,
        remote_thread_context: false,
        bot_stall_alerts: false,
        bot_stall_stop: false,
        bot_work_ledger: false,
        pull_request_methods: Vec::new(),
        ssh_connect: false,
        machine_invite: false,
        bot_proposals: false,
        code_join: false,
        code_joins: Vec::new(),
        account_join_approvals: Vec::new(),
        phone_account_admits_push: false,
        phone_account_admits: Vec::new(),
        phone_sign_key_binds_push: false,
        phone_sign_key_binds: Vec::new(),
        tailnet_peers: false,
        bot_tools: false,
        bot_skills_denylist: false,
        bot_turn_economy: false,
        bot_cache_keepwarm: false,
        machine_identity: false,
        thread_find: false,
        multi_account_settings: false,
        cloud_agents: false,
        conversation_branching: false,
        dev_import: Some(DevImportStatus {
            available: true,
            offer_prompt: true,
        }),
        bot_model_policy: false,
        bot_chat_tabs: false,
        quoted_reply: false,
        remote_bot_revision: None,
    };
    let status_json = serde_json::to_value(&status_frame).unwrap();
    assert!(status_json.get("botProposals").is_none());
    assert!(host_validator.is_valid(&status_json), "{status_json}");
    let decoded_status: HostFrame = serde_json::from_value(status_json.clone()).unwrap();
    assert_eq!(decoded_status, status_frame);
    let mut enabled = status_json.clone();
    enabled["botProposals"] = json!(true);
    assert!(host_validator.is_valid(&enabled));
    let enabled_frame: HostFrame = serde_json::from_value(enabled.clone()).unwrap();
    assert_eq!(serde_json::to_value(enabled_frame).unwrap(), enabled);

    // Null devImport is rejected (absent-only).
    let mut null_status = status_json.clone();
    null_status["devImport"] = json!(null);
    assert!(serde_json::from_value::<HostFrame>(null_status).is_err());

    // Report inside command_result round-trips and rejects null.
    let report = DevImportReport {
        settings: DevImportSectionStatus::Imported,
        provider_instances: DevImportSectionStatus::SkippedExisting,
        provider_instances_imported: 0,
        projects: DevImportSectionStatus::Imported,
        projects_imported: 3,
        projects_skipped: 1,
        approved_setup_scripts: DevImportSectionStatus::NotFound,
        approved_setup_scripts_imported: 0,
    };
    let result_frame = HostFrame::command_ok(
        "r1",
        CommandValue {
            dev_import: Some(report.clone()),
            ..Default::default()
        },
    );
    let result_json = serde_json::to_value(&result_frame).unwrap();
    assert!(host_validator.is_valid(&result_json), "{result_json}");
    let decoded_result: HostFrame = serde_json::from_value(result_json.clone()).unwrap();
    assert_eq!(decoded_result, result_frame);

    let mut null_report = result_json;
    null_report["value"]["devImport"] = json!(null);
    assert!(serde_json::from_value::<HostFrame>(null_report).is_err());
}
