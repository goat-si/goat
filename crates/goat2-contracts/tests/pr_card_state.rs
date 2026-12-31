use std::num::NonZeroU32;

use goat2_contracts::{
    CardFile, ClientFrame, HostAdmission, HostDiskPressure, HostFrame, HostPressure,
    HostPressureLevel, HostSettings, HostSettingsFile, PullRequestChecksState,
    PullRequestMergeability, PullRequestRef, PullRequestReviewDecision, PullRequestState,
    PullRequestSummary, ThreadCard, ThreadCardPullRequest, ThreadId, codegen,
};
use serde_json::json;

#[test]
fn pull_request_summary_metadata_fields_round_trip_and_reject_null() {
    let schema = jsonschema::validator_for(&codegen::schema_value::<PullRequestSummary>()).unwrap();
    let full = json!({
        "host": "github.com",
        "repository": "goat-si/goat",
        "number": 42,
        "url": "https://github.com/goat-si/goat/pull/42",
        "state": "merged",
        "title": "Add PR card state",
        "headBranch": "feat/pr-card",
        "baseBranch": "goat2",
        "isDraft": false,
        "updatedAt": "2026-12-04T09:00:00Z",
        "syncedAt": "2026-12-04T09:01:00Z",
        "viewerReviewRequested": true,
        "mergedAt": "2026-12-04T08:59:00Z",
        "closedAt": "2026-12-04T08:59:00Z"
    });
    assert!(schema.is_valid(&full), "schema rejected full summary");
    let decoded: PullRequestSummary = serde_json::from_value(full.clone()).unwrap();
    assert_eq!(decoded.viewer_review_requested, Some(true));
    assert_eq!(decoded.merged_at.as_deref(), Some("2026-12-04T08:59:00Z"));
    assert_eq!(decoded.closed_at.as_deref(), Some("2026-12-04T08:59:00Z"));
    assert_eq!(serde_json::to_value(&decoded).unwrap(), full);

    for bad_field in ["viewerReviewRequested", "mergedAt", "closedAt"] {
        let mut with_null = full.clone();
        with_null[bad_field] = serde_json::Value::Null;
        assert!(
            serde_json::from_value::<PullRequestSummary>(with_null).is_err(),
            "{bad_field}: null must be rejected"
        );
    }
}

#[test]
fn thread_card_pr_and_background_wake_validate_and_omit_defaults() {
    let pr = ThreadCardPullRequest {
        host: "github.com".into(),
        repository: "goat-si/goat".into(),
        number: NonZeroU32::new(7).unwrap(),
        url: "https://github.com/goat-si/goat/pull/7".into(),
        state: PullRequestState::Open,
        title: "Card PR state".into(),
        head_branch: "feat/card".into(),
        base_branch: "goat2".into(),
        is_draft: false,
        updated_at: Some("2026-12-04T09:00:00Z".into()),
        merged_at: None,
        closed_at: None,
        linked_at: Some("2026-12-04T08:00:00Z".into()),
        review_decision: Some(PullRequestReviewDecision::Approved),
        checks_state: Some(PullRequestChecksState::Passing),
        mergeability: Some(PullRequestMergeability::Mergeable),
        watching: true,
        watch_holding: true,
        watch_started_at: Some("2026-12-04T08:30:00Z".into()),
    };
    let pr_json = serde_json::to_value(&pr).unwrap();
    let pr_schema =
        jsonschema::validator_for(&codegen::schema_value::<ThreadCardPullRequest>()).unwrap();
    assert!(pr_schema.is_valid(&pr_json), "invalid pr json: {pr_json}");
    let decoded_pr: ThreadCardPullRequest = serde_json::from_value(pr_json).unwrap();
    assert_eq!(decoded_pr, pr);

    // Non-watching omits watching/watchHolding/watchStartedAt.
    let quiet_pr = ThreadCardPullRequest {
        watching: false,
        watch_holding: false,
        watch_started_at: None,
        ..pr.clone()
    };
    let quiet_json = serde_json::to_value(&quiet_pr).unwrap();
    assert!(quiet_json.get("watching").is_none());
    assert!(quiet_json.get("watchHolding").is_none());
    assert!(quiet_json.get("watchStartedAt").is_none());

    // ThreadCard carries wire-only pullRequests and backgroundWake, omits defaults, rejects null.
    let card_schema = jsonschema::validator_for(&codegen::schema_value::<ThreadCard>()).unwrap();
    let mut file: CardFile =
        serde_json::from_str(include_str!("fixtures/card_file/example.json")).unwrap();
    let base_json = serde_json::to_value(&file.card).unwrap();
    assert!(base_json.get("pullRequests").is_none());
    assert!(base_json.get("backgroundWake").is_none());

    file.card.pull_requests = Some(vec![pr]);
    file.card.background_wake = true;
    let decorated_json = serde_json::to_value(&file.card).unwrap();
    assert!(
        card_schema.is_valid(&decorated_json),
        "schema rejected decorated ThreadCard: {decorated_json}"
    );
    assert_eq!(decorated_json["backgroundWake"], true);
    assert_eq!(decorated_json["pullRequests"].as_array().unwrap().len(), 1);
    let decoded_card: ThreadCard = serde_json::from_value(decorated_json.clone()).unwrap();
    assert_eq!(decoded_card.pull_requests, file.card.pull_requests);
    assert!(decoded_card.background_wake);

    let mut null_prs = decorated_json;
    null_prs["pullRequests"] = serde_json::Value::Null;
    assert!(
        serde_json::from_value::<ThreadCard>(null_prs).is_err(),
        "pullRequests: null must be rejected"
    );

    // CARD_PULL_REQUESTS_MAX (32) is enforced by serde in both directions as well as JSON schema.
    let mut max_card = file.card.clone();
    let sample_pr = max_card.pull_requests.clone().unwrap().pop().unwrap();
    max_card.pull_requests = Some(vec![
        sample_pr.clone();
        goat2_contracts::limits::CARD_PULL_REQUESTS_MAX
    ]);
    let max_json = serde_json::to_value(&max_card).expect("32 PRs must serialize");
    assert!(card_schema.is_valid(&max_json));
    assert_eq!(
        serde_json::from_value::<ThreadCard>(max_json)
            .expect("32 PRs must deserialize")
            .pull_requests
            .unwrap()
            .len(),
        goat2_contracts::limits::CARD_PULL_REQUESTS_MAX
    );

    let mut over_card = file.card.clone();
    over_card.pull_requests = Some(vec![
        sample_pr.clone();
        goat2_contracts::limits::CARD_PULL_REQUESTS_MAX + 1
    ]);
    assert!(
        serde_json::to_value(&over_card).is_err(),
        "33 PRs must be rejected on serialize"
    );
    let mut over_json = serde_json::to_value(&max_card).unwrap();
    over_json["pullRequests"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::to_value(&sample_pr).unwrap());
    assert!(!card_schema.is_valid(&over_json));
    assert!(
        serde_json::from_value::<ThreadCard>(over_json).is_err(),
        "33 PRs must be rejected on deserialize"
    );
}

#[test]
fn host_settings_auto_settle_pr_defaults_and_update_frame() {
    let legacy = json!({ "version": 1, "settings": {} });
    let file: HostSettingsFile = serde_json::from_value(legacy).unwrap();
    assert!(file.settings.sidebar_auto_settle_on_merge);
    assert!(!file.settings.sidebar_auto_settle_keep_pull_requests);
    assert!(HostSettings::default().sidebar_auto_settle_on_merge);
    assert!(!HostSettings::default().sidebar_auto_settle_keep_pull_requests);

    let schema = jsonschema::validator_for(&codegen::schema_value::<ClientFrame>()).unwrap();
    let update = json!({
        "type": "update_settings",
        "reqId": "r1",
        "clientRequestId": "c1",
        "sidebarAutoSettleOnMerge": false,
        "sidebarAutoSettleKeepPullRequests": true
    });
    assert!(schema.is_valid(&update), "schema rejected update_settings");
    let frame: ClientFrame = serde_json::from_value(update).unwrap();
    match frame {
        ClientFrame::UpdateSettings {
            sidebar_auto_settle_on_merge,
            sidebar_auto_settle_keep_pull_requests,
            ..
        } => {
            assert_eq!(sidebar_auto_settle_on_merge, Some(false));
            assert_eq!(sidebar_auto_settle_keep_pull_requests, Some(true));
        }
        other => panic!("unexpected frame: {other:?}"),
    }

    let null_merge = json!({
        "type": "update_settings",
        "reqId": "r2",
        "clientRequestId": "c2",
        "sidebarAutoSettleOnMerge": null
    });
    assert!(serde_json::from_value::<ClientFrame>(null_merge).is_err());
}

#[test]
fn watch_thread_pr_and_pr_refreshes_frames_are_closed_and_schema_valid() {
    let client_schema = jsonschema::validator_for(&codegen::schema_value::<ClientFrame>()).unwrap();
    let host_schema = jsonschema::validator_for(&codegen::schema_value::<HostFrame>()).unwrap();

    let watch_req = json!({
        "type": "watch_thread_pull_request",
        "reqId": "r1",
        "clientRequestId": "c1",
        "threadId": "thr_1",
        "pullRequest": { "host": "github.com", "repository": "goat-si/goat", "number": 42 },
        "watching": true,
        "url": "https://github.com/goat-si/goat/pull/42"
    });
    assert!(client_schema.is_valid(&watch_req));
    let decoded: ClientFrame = serde_json::from_value(watch_req.clone()).unwrap();
    match decoded {
        ClientFrame::WatchThreadPullRequest {
            thread_id,
            pull_request,
            watching,
            url,
            machine,
            ..
        } => {
            assert_eq!(thread_id, ThreadId::new("thr_1"));
            assert_eq!(
                pull_request,
                PullRequestRef {
                    host: "github.com".into(),
                    repository: "goat-si/goat".into(),
                    number: NonZeroU32::new(42).unwrap(),
                }
            );
            assert!(watching);
            assert_eq!(
                url.as_deref(),
                Some("https://github.com/goat-si/goat/pull/42")
            );
            assert!(machine.is_none());
        }
        other => panic!("unexpected frame: {other:?}"),
    }

    // Unknown field rejected.
    let mut extra = watch_req.clone();
    extra["extra"] = json!(1);
    assert!(serde_json::from_value::<ClientFrame>(extra).is_err());

    // Invalid URL rejected.
    let mut bad_url = watch_req;
    bad_url["url"] = json!("https://evil.example/goat-si/goat/pull/42");
    assert!(serde_json::from_value::<ClientFrame>(bad_url).is_err());

    // SubscribePullRequestRefreshes closed frame.
    let sub = json!({
        "type": "subscribe_pull_request_refreshes",
        "subId": "sub_pr_refreshes"
    });
    assert!(client_schema.is_valid(&sub));
    assert!(matches!(
        serde_json::from_value::<ClientFrame>(sub).unwrap(),
        ClientFrame::SubscribePullRequestRefreshes { .. }
    ));
    let sub_extra = json!({
        "type": "subscribe_pull_request_refreshes",
        "subId": "sub_pr_refreshes",
        "unknown": true
    });
    assert!(serde_json::from_value::<ClientFrame>(sub_extra).is_err());

    // HostFrame::PullRequestRefreshes
    let refreshes = HostFrame::PullRequestRefreshes {
        sub_id: "sub_pr_refreshes".into(),
        epoch: 7,
    };
    let refreshes_json = serde_json::to_value(&refreshes).unwrap();
    assert!(host_schema.is_valid(&refreshes_json));
    assert_eq!(refreshes_json["type"], "pull_request_refreshes");
    assert_eq!(refreshes_json["epoch"], 7);

    let unsafe_epoch = json!({
        "type": "pull_request_refreshes",
        "subId": "sub_pr_refreshes",
        "epoch": goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER + 1
    });
    assert!(
        !host_schema.is_valid(&unsafe_epoch),
        "schema must enforce MAX_SAFE_WIRE_INTEGER on PullRequestRefreshes.epoch"
    );
    assert!(serde_json::from_value::<HostFrame>(unsafe_epoch).is_err());

    // HostStatus::thread_pr_tracking omitted when false, present when true.
    let status = HostFrame::HostStatus {
        contracts_version: 0,
        vault_fence: None,
        vault_lock: None,
        bot_tools: false,
        bot_skills_denylist: false,
        bot_turn_economy: false,
        bot_cache_keepwarm: false,
        sub_id: "hs".into(),
        pressure: HostPressure {
            level: HostPressureLevel::Ok,
            hard_hold: None,
            since: "2026-12-04T09:00:00Z".into(),
            reasons: vec![],
            load_per_core: None,
            event_loop_delay_ms: None,
        },
        disk: HostDiskPressure {
            level: HostPressureLevel::Ok,
            since: "2026-12-04T09:00:00Z".into(),
            available_bytes: 100_000_000_000,
            total_bytes: 500_000_000_000,
        },
        admission: HostAdmission {
            running: 0,
            waiting: 0,
            waiting_thread_ids: vec![],
            max_runs: None,
        },
        folders_not_responding: Vec::new(),
        bot_stall_alerts: false,
        bot_stall_stop: false,
        bot_work_ledger: false,
        phones: None,
        push: false,
        launch_pages: false,
        cross_machine_launch_pages: false,
        descendant_pages: false,
        fleet_thread_pages: false,
        archived_pages: false,
        zero_idle_bootstrap: false,
        workspace_files_thread_scope: false,
        remote_panels: false,
        remote_mark_read: false,
        mark_read_many: false,
        read_attended: false,
        remote_thread_commands: false,
        remote_secret_answers: false,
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
        checkpoint_revert_markers: false,
        remote_preview: false,
        provider_routes: Vec::new(),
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
        thread_pr_tracking: true,
        git_pull: false,
        secrets: false,
        slack_channel: false,
        bot_channels: false,
        sidecars: false,
        remote_thread_context: false,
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
        machine_identity: false,
        thread_find: false,
        multi_account_settings: false,
        cloud_agents: false,
        conversation_branching: false,
        decision_free_text: false,
        fleet_usage: false,
        keybindings: false,
        appearance_sync: false,
        appearance_review: false,
        theme_studio: false,
        storage_measure: false,
        storage_compact: false,
        dev_import: None,
        pull_request_methods: Vec::new(),
        bot_model_policy: false,
        bot_chat_tabs: false,
        quoted_reply: false,
        remote_bot_revision: None,
    };
    let status_json = serde_json::to_value(&status).unwrap();
    assert!(host_schema.is_valid(&status_json));
    assert_eq!(status_json["threadPrTracking"], true);
}
