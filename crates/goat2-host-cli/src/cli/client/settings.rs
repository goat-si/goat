//! Settings commands (`goat2 settings get|set`) and the settings update frame.

use super::*;

pub(super) async fn execute_settings_get(data_dir: &Path, key: Option<&str>) -> CliOutcome {
    if let Some(k) = key
        && !crate::control::settings::is_known_key(k)
    {
        return CliOutcome::error(
            "unknown_setting",
            format!(
                "unknown setting key: {}",
                crate::secrets::redact::redact_text(k)
            ),
        );
    }

    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let res = client.get_settings().await;
    let secrets = client.secrets.clone();
    client.close().await;

    let settings = match res {
        Ok(s) => s,
        Err(err) => return err,
    };

    let mut settings_val = match serde_json::to_value(&settings) {
        Ok(v) => v,
        Err(err) => {
            return CliOutcome::error(
                "protocol_error",
                scrub_text(&format!("failed to encode settings: {err}"), &secrets),
            );
        }
    };
    settings_val["storageCleanup"] = settings.storage_cleanup.shown();
    crate::control::redact_value(&mut settings_val, &secrets);

    if let Some(k) = key {
        let Some(val) = settings_val.get(k).cloned() else {
            return CliOutcome::error("unknown_setting", format!("unknown setting key: {k}"));
        };
        CliOutcome::Applied(json!({ "key": k, "value": val }))
    } else {
        CliOutcome::Applied(json!({ "settings": settings_val }))
    }
}

pub(super) fn settings_frame_req_id(frame: &ClientFrame) -> Option<&str> {
    match frame {
        ClientFrame::UpdateSettings { req_id, .. }
        | ClientFrame::UpsertMcpServer { req_id, .. }
        | ClientFrame::RemoveMcpServer { req_id, .. } => Some(req_id.as_str()),
        _ => None,
    }
}

pub(super) async fn execute_settings_set(
    data_dir: &Path,
    key: &str,
    raw_value: &str,
) -> CliOutcome {
    let raw_secret = [raw_value.to_owned()];
    let mut parsed_value = match crate::control::settings::parse_human_cli_value(key, raw_value) {
        Ok(val) => val,
        Err(err) => return map_surface_error(*err, &raw_secret),
    };

    let mut patch = Map::new();
    patch.insert(key.to_owned(), parsed_value.clone());

    if key == "mcpServers" {
        let mut client = match HostClient::connect(data_dir).await {
            Ok(c) => c,
            Err(err) => return err,
        };

        let current_settings = match client.get_settings().await {
            Ok(s) => s,
            Err(err) => {
                client.close().await;
                return err;
            }
        };

        let req_prefix = client.next_id("settings-set");
        let client_req_prefix = client.next_id("req");
        let frames = match crate::control::settings::build_human_update_frames(
            &req_prefix,
            &client_req_prefix,
            &patch,
            Some(&current_settings.mcp_servers),
        ) {
            Ok(frames) => frames,
            Err(err) => {
                let mut secrets = client.secrets.clone();
                secrets.push(raw_value.to_owned());
                client.close().await;
                return map_surface_error(*err, &secrets);
            }
        };

        let total_frames = frames.len();
        let mut applied_ops: Vec<String> = Vec::with_capacity(total_frames);
        for frame in &frames {
            let Some(req_id) = settings_frame_req_id(frame) else {
                client.close().await;
                return CliOutcome::error(
                    "protocol_error",
                    "unexpected frame type generated for settings update",
                );
            };
            let op_label = match frame {
                ClientFrame::UpsertMcpServer { name, .. } => format!("upsert:{name}"),
                ClientFrame::RemoveMcpServer { name, .. } => format!("remove:{name}"),
                _ => "update_settings".to_owned(),
            };
            if let Err(err) = client.send_command(req_id, frame, COMMAND_TIMEOUT).await {
                let secrets = client.secrets.clone();
                client.close().await;
                if applied_ops.is_empty() {
                    return err;
                }
                return match err {
                    CliOutcome::Error { code, message } => CliOutcome::Error {
                        code,
                        message: scrub_text(
                            &format!(
                                "{message} (partial apply: {}/{total_frames} completed before '{op_label}': {})",
                                applied_ops.len(),
                                applied_ops.join(", ")
                            ),
                            &secrets,
                        ),
                    },
                    other => other,
                };
            }
            applied_ops.push(op_label);
        }

        // Re-fetch host settings so output contains only redacted McpSecretSlot metadata.
        let updated_res = client.get_settings().await;
        let mut secrets = client.secrets.clone();
        secrets.push(raw_value.to_owned());
        client.close().await;

        let updated_settings = match updated_res {
            Ok(s) => s,
            Err(err) => return err,
        };

        let mut mcp_val = match serde_json::to_value(&updated_settings.mcp_servers) {
            Ok(v) => v,
            Err(err) => {
                return CliOutcome::error(
                    "protocol_error",
                    scrub_text(&format!("failed to encode mcpServers: {err}"), &secrets),
                );
            }
        };
        crate::control::redact_value(&mut mcp_val, &secrets);
        return CliOutcome::Applied(json!({
            "key": key,
            "value": mcp_val,
        }));
    }

    let req_id = format!("cli-settings-set-{}", uuid::Uuid::new_v4().simple());
    let client_request_id = format!("cli-req-{}", uuid::Uuid::new_v4().simple());
    let frame = match crate::control::settings::build_human_update_frame(
        req_id.clone(),
        client_request_id,
        &patch,
    ) {
        Ok(frame) => frame,
        Err(err) => return map_surface_error(*err, &raw_secret),
    };

    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let res = client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await;
    let secrets = client.secrets.clone();
    client.close().await;

    if let Err(err) = res {
        return err;
    }

    crate::control::redact_value(&mut parsed_value, &secrets);
    CliOutcome::Applied(json!({
        "key": key,
        "value": parsed_value,
    }))
}

pub(super) fn update_settings_frame(
    req_id: String,
    client_request_id: String,
    computer_use_enabled: Option<bool>,
    text_generation_model_selection: Option<ModelSelection>,
) -> ClientFrame {
    ClientFrame::UpdateSettings {
        req_id,
        client_request_id,
        goat_bot_alerts: None,
        storage_cleanup: None,
        worktree_cleanup: None,
        snooze_presets: None,
        snooze_limited_threads: None,
        auto_resume_limited_threads: None,
        sidebar_auto_settle_on_merge: None,
        sidebar_auto_settle_keep_pull_requests: None,
        keep_awake_while_agents_work: None,
        keep_awake_display: None,
        artifact_storage_limit_gib: None,
        project_server_idle_minutes: None,
        project_server_max_per_project: None,
        project_server_max_global: None,
        project_server_memory_cap_mib: None,
        hub_standby_replication: None,
        hub_standby_machines: None,
        lan_connections: None,
        public_webhook_base_url: None,
        direct_mode: None,
        automatic_runtime_updates: None,
        automatic_server_updates: None,
        automatic_update_window: None,
        computer_use_enabled,
        cua_strict_input_guards: None,
        enable_computer_screen_capture: None,
        final_confirm: None,
        vault_fence_enabled: None,
        enforce_workspace_transfer_in_full_access: None,
        default_execution_machine: None,
        prompt_suggestions: None,
        enable_agent_browser_access: None,
        blocked_browser_hosts: None,
        browser_capture_redaction: None,
        show_agent_cursor: None,
        cursor_name_label: None,
        cursor_window_border: None,
        new_worktrees_start_from_origin: None,
        text_generation_model_selection,
        source_control_writing_style: None,
        github_account_choices: None,
        github_account_choice_patch: None,
        pull_request_watch_policy: None,
        source_control_custom_instructions: None,
        follow_change_request_templates: None,
        thread_title_instructions: None,
        disabled_global_skills: None,
        agent_tool_listing: None,
        enable_agent_theme_writes: None,
        mcp_lazy_start_servers: None,
        mcp_eager_servers: None,
        disabled_built_in_skills: None,
        memory_enabled: None,
        memory_sync_enabled: None,
        memory_episodic_retention: None,
        memory_dream_enabled: None,
        memory_dream_require_l1_approval: None,
        memory_dream_model: None,
        memory_dream_authorized_providers: None,
        memory_semantic_enabled: None,
        automatic_git_fetch_interval: None,
        provider_order: None,
        set_model_favorites: None,
        remote_live_access: None,
        notifications: None,
        proactive_bot: None,
        allowed_model_providers: None,
        driver_default_accounts: None,
        provider_account_order: None,
        paused_accounts: None,
        automatic_account_switching: None,
        exclude_api_keys_from_auto_switch: None,
        codex_allow_extra_credits: None,
        running_session_switch_policy: None,
        claude_oauth_usage_checks: None,
        machine: None,
    }
}

/// An update_settings frame that changes only the account policies change names.
pub(crate) fn policy_frame(
    req_id: String,
    client_request_id: String,
    change: &crate::cli::args::PolicyChange,
    target: Option<MachineRef>,
) -> ClientFrame {
    let mut frame = update_settings_frame(req_id, client_request_id, None, None);
    if let ClientFrame::UpdateSettings {
        automatic_account_switching,
        exclude_api_keys_from_auto_switch,
        codex_allow_extra_credits,
        claude_oauth_usage_checks,
        running_session_switch_policy,
        machine,
        ..
    } = &mut frame
    {
        *automatic_account_switching = change.auto_switch;
        *exclude_api_keys_from_auto_switch = change.exclude_api_keys;
        *codex_allow_extra_credits = change.codex_credits;
        // Passive only is the absence of the reads the setting allows.
        *claude_oauth_usage_checks = change.passive_only.map(|only| !only);
        *running_session_switch_policy = change.session_switch;
        *machine = target;
    }
    frame
}
