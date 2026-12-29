//! `ClientFrame::UpdateSettings` and MCP server frame builders for agent and human patches.

use std::collections::{BTreeMap, HashSet};

use goat2_contracts::{ClientFrame, McpServerConfig, ModelSelection, is_ecmascript_whitespace};
use serde_json::{Map, Value};

use super::parse::{
    invalid_value_error, parse_account_defaults, parse_account_lists, parse_agent_tool_listing,
    parse_allowed_model_providers, parse_artifact_storage_limit,
    parse_automatic_git_fetch_interval, parse_blocked_browser_hosts, parse_bool_value,
    parse_browser_capture_redaction, parse_cursor_name_label, parse_direct_mode,
    parse_dream_authorized_providers, parse_goat_bot_alerts, parse_mcp_lazy_servers,
    parse_mcp_servers, parse_memory_dream_model, parse_memory_episodic_retention,
    parse_model_selection, parse_proactive_bot, parse_project_server_limit, parse_provider_order,
    parse_public_webhook_base_url, parse_remote_live_access, parse_snooze_presets,
    parse_standby_machines, parse_storage_cleanup, parse_string_list, parse_switch_policy,
    parse_title_instructions, parse_update_window, parse_worktree_cleanup,
};
use super::validate::{validate_human_patch, validate_patch};
use crate::api::{ErrorCode, SurfaceError};

/// Returns an empty `ClientFrame::UpdateSettings` with every optional setting field set to `None`.
fn empty_update_settings_frame(req_id: String, client_request_id: String) -> ClientFrame {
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
        computer_use_enabled: None,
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
        text_generation_model_selection: None,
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

/// Validates `patch` and builds a `ClientFrame::UpdateSettings` containing only the
/// agent-writable fields.
pub fn build_update_frame(
    req_id: String,
    client_request_id: String,
    patch: &Map<String, Value>,
) -> Result<ClientFrame, Box<SurfaceError>> {
    validate_patch(patch)?;

    let mut frame = empty_update_settings_frame(req_id, client_request_id);
    let ClientFrame::UpdateSettings {
        computer_use_enabled,
        prompt_suggestions,
        new_worktrees_start_from_origin,
        text_generation_model_selection,
        source_control_writing_style,
        source_control_custom_instructions,
        follow_change_request_templates,
        thread_title_instructions,
        disabled_global_skills,
        disabled_built_in_skills,
        agent_tool_listing,
        mcp_lazy_start_servers,
        mcp_eager_servers,
        storage_cleanup,
        worktree_cleanup,
        snooze_presets,
        snooze_limited_threads,
        auto_resume_limited_threads,
        automatic_git_fetch_interval,
        sidebar_auto_settle_on_merge,
        sidebar_auto_settle_keep_pull_requests,
        ..
    } = &mut frame
    else {
        unreachable!("empty_update_settings_frame always returns UpdateSettings");
    };

    for (key, value) in patch {
        match key.as_str() {
            "computerUseEnabled" => *computer_use_enabled = Some(parse_bool_value(key, value)?),
            "newWorktreesStartFromOrigin" => {
                *new_worktrees_start_from_origin = Some(parse_bool_value(key, value)?);
            }
            "textGenerationModelSelection" => {
                *text_generation_model_selection = Some(parse_model_selection(key, value)?);
            }
            "sourceControlWritingStyle" => {
                *source_control_writing_style = Some(
                    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?,
                );
            }
            "sourceControlCustomInstructions" => {
                *source_control_custom_instructions = Some(
                    value
                        .as_str()
                        .ok_or_else(|| invalid_value_error(key))?
                        .trim_matches(is_ecmascript_whitespace)
                        .to_owned(),
                );
            }
            "followChangeRequestTemplates" => {
                *follow_change_request_templates = Some(parse_bool_value(key, value)?);
            }
            "threadTitleInstructions" => {
                *thread_title_instructions = Some(parse_title_instructions(key, value)?);
            }
            "disabledGlobalSkills" => {
                *disabled_global_skills = Some(parse_string_list(key, value)?);
            }
            "disabledBuiltInSkills" => {
                *disabled_built_in_skills = Some(parse_string_list(key, value)?);
            }
            "mcpLazyStartServers" => {
                *mcp_lazy_start_servers = Some(parse_mcp_lazy_servers(key, value)?);
            }
            "mcpEagerServers" => {
                *mcp_eager_servers = Some(parse_mcp_lazy_servers(key, value)?);
            }
            "agentToolListing" => {
                *agent_tool_listing = Some(parse_agent_tool_listing(key, value)?);
            }
            "storageCleanup" => *storage_cleanup = Some(parse_storage_cleanup(key, value)?),
            "worktreeCleanup" => *worktree_cleanup = Some(parse_worktree_cleanup(key, value)?),
            "snoozePresets" => *snooze_presets = Some(parse_snooze_presets(key, value)?),
            "snoozeLimitedThreads" => {
                *snooze_limited_threads = Some(parse_bool_value(key, value)?);
            }
            "autoResumeLimitedThreads" => {
                *auto_resume_limited_threads = Some(parse_bool_value(key, value)?);
            }
            "automaticGitFetchInterval" => {
                *automatic_git_fetch_interval =
                    Some(parse_automatic_git_fetch_interval(key, value)?);
            }
            "sidebarAutoSettleOnMerge" => {
                *sidebar_auto_settle_on_merge = Some(parse_bool_value(key, value)?);
            }
            "sidebarAutoSettleKeepPullRequests" => {
                *sidebar_auto_settle_keep_pull_requests = Some(parse_bool_value(key, value)?);
            }
            "promptSuggestions" => *prompt_suggestions = Some(parse_bool_value(key, value)?),
            _ => unreachable!("validate_patch enforces agent-writable allowlist"),
        }
    }

    Ok(frame)
}

/// Builds a `ClientFrame::UpdateSettings` frame that updates only `textGenerationModelSelection`.
pub fn text_generation_update_frame(
    client_request_id: String,
    selection: ModelSelection,
) -> ClientFrame {
    let mut frame = empty_update_settings_frame("mcp".to_owned(), client_request_id);
    if let ClientFrame::UpdateSettings {
        text_generation_model_selection,
        ..
    } = &mut frame
    {
        *text_generation_model_selection = Some(selection);
    }
    frame
}

/// Validates `patch` across all `UpdateSettings` fields for human callers and builds a
/// `ClientFrame::UpdateSettings`. Refuses `mcpServers`, which requires dedicated MCP frames.
pub fn build_human_update_frame(
    req_id: String,
    client_request_id: String,
    patch: &Map<String, Value>,
) -> Result<ClientFrame, Box<SurfaceError>> {
    validate_human_patch(patch)?;
    if patch.contains_key("mcpServers") {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "mcp_servers_requires_dedicated_frames",
            "mcpServers requires dedicated MCP server upsert/remove frames (use build_human_update_frames or `goat2 mcp`).",
            false,
        )));
    }
    if patch.contains_key("tailscaleProxyRouting")
        || patch.contains_key("cliProxyEnabled")
        || patch.contains_key("cliProxyEndpoint")
    {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "routing_settings_requires_dedicated_endpoint",
            "Proxy routing settings must be updated through the local UI routing endpoint (/api/fleet/routing-settings).",
            false,
        )));
    }
    // goat-si/goat#6330: stars change one at a time (update_settings.setModelFavorites), never as a whole list.
    if patch.contains_key("modelFavorites") {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "model_favorites_requires_star",
            "Model favorites are starred and unstarred in the model picker.",
            false,
        )));
    }

    let mut frame = empty_update_settings_frame(req_id, client_request_id);
    let ClientFrame::UpdateSettings {
        goat_bot_alerts,
        storage_cleanup,
        worktree_cleanup,
        snooze_presets,
        snooze_limited_threads,
        auto_resume_limited_threads,
        sidebar_auto_settle_on_merge,
        sidebar_auto_settle_keep_pull_requests,
        keep_awake_while_agents_work,
        keep_awake_display,
        artifact_storage_limit_gib,
        project_server_idle_minutes,
        project_server_max_per_project,
        project_server_max_global,
        project_server_memory_cap_mib,
        hub_standby_replication,
        hub_standby_machines,
        driver_default_accounts,
        provider_account_order,
        paused_accounts,
        automatic_account_switching,
        exclude_api_keys_from_auto_switch,
        codex_allow_extra_credits,
        running_session_switch_policy,
        claude_oauth_usage_checks,
        lan_connections,
        public_webhook_base_url,
        automatic_runtime_updates,
        automatic_server_updates,
        automatic_update_window,
        computer_use_enabled,
        cua_strict_input_guards,
        enable_computer_screen_capture,
        final_confirm,
        vault_fence_enabled,
        enforce_workspace_transfer_in_full_access,
        default_execution_machine,
        prompt_suggestions,
        enable_agent_browser_access,
        show_agent_cursor,
        cursor_name_label,
        direct_mode,
        cursor_window_border,
        memory_enabled,
        memory_sync_enabled,
        memory_episodic_retention,
        memory_dream_enabled,
        memory_dream_require_l1_approval,
        memory_dream_model,
        memory_dream_authorized_providers,
        memory_semantic_enabled,
        automatic_git_fetch_interval,
        new_worktrees_start_from_origin,
        text_generation_model_selection,
        source_control_writing_style,
        github_account_choices,
        pull_request_watch_policy,
        source_control_custom_instructions,
        follow_change_request_templates,
        thread_title_instructions,
        disabled_global_skills,
        agent_tool_listing,
        mcp_lazy_start_servers,
        mcp_eager_servers,
        enable_agent_theme_writes,
        disabled_built_in_skills,
        provider_order,
        blocked_browser_hosts,
        browser_capture_redaction,
        remote_live_access,
        notifications,
        proactive_bot,
        allowed_model_providers,
        ..
    } = &mut frame
    else {
        unreachable!("empty_update_settings_frame always returns UpdateSettings");
    };

    for (key, value) in patch {
        match key.as_str() {
            "goatBotAlerts" => *goat_bot_alerts = Some(parse_goat_bot_alerts(key, value)?),
            "storageCleanup" => *storage_cleanup = Some(parse_storage_cleanup(key, value)?),
            "worktreeCleanup" => *worktree_cleanup = Some(parse_worktree_cleanup(key, value)?),
            "snoozePresets" => *snooze_presets = Some(parse_snooze_presets(key, value)?),
            "snoozeLimitedThreads" => {
                *snooze_limited_threads = Some(parse_bool_value(key, value)?);
            }
            "autoResumeLimitedThreads" => {
                *auto_resume_limited_threads = Some(parse_bool_value(key, value)?);
            }
            "sidebarAutoSettleOnMerge" => {
                *sidebar_auto_settle_on_merge = Some(parse_bool_value(key, value)?);
            }
            "sidebarAutoSettleKeepPullRequests" => {
                *sidebar_auto_settle_keep_pull_requests = Some(parse_bool_value(key, value)?);
            }
            "keepAwakeWhileAgentsWork" => {
                *keep_awake_while_agents_work = Some(parse_bool_value(key, value)?);
            }
            "keepAwakeDisplay" => *keep_awake_display = Some(parse_bool_value(key, value)?),
            "artifactStorageLimitGiB" => {
                *artifact_storage_limit_gib = Some(parse_artifact_storage_limit(key, value)?);
            }
            "projectServerIdleMinutes" => {
                *project_server_idle_minutes = Some(parse_project_server_limit(key, value)?);
            }
            "projectServerMaxPerProject" => {
                *project_server_max_per_project = Some(parse_project_server_limit(key, value)?);
            }
            "projectServerMaxGlobal" => {
                *project_server_max_global = Some(parse_project_server_limit(key, value)?);
            }
            "projectServerMemoryCapMiB" => {
                *project_server_memory_cap_mib = Some(parse_project_server_limit(key, value)?);
            }
            "hubStandbyReplication" => {
                *hub_standby_replication = Some(parse_bool_value(key, value)?);
            }
            "hubStandbyMachines" => {
                *hub_standby_machines = Some(parse_standby_machines(key, value)?);
            }
            "driverDefaultAccounts" => {
                *driver_default_accounts = Some(Box::new(parse_account_defaults(key, value)?));
            }
            "providerAccountOrder" => {
                *provider_account_order = Some(Box::new(parse_account_lists(key, value)?));
            }
            "pausedAccounts" => {
                *paused_accounts = Some(Box::new(parse_account_lists(key, value)?));
            }
            "runningSessionSwitchPolicy" => {
                *running_session_switch_policy = Some(parse_switch_policy(key, value)?);
            }
            "automaticAccountSwitching" => {
                *automatic_account_switching = Some(parse_bool_value(key, value)?);
            }
            "excludeApiKeysFromAutoSwitch" => {
                *exclude_api_keys_from_auto_switch = Some(parse_bool_value(key, value)?);
            }
            "codexAllowExtraCredits" => {
                *codex_allow_extra_credits = Some(parse_bool_value(key, value)?);
            }
            "claudeOAuthUsageChecks" => {
                *claude_oauth_usage_checks = Some(parse_bool_value(key, value)?);
            }
            "publicWebhookBaseUrl" => {
                *public_webhook_base_url = Some(parse_public_webhook_base_url(key, value)?);
            }
            "lanConnections" => *lan_connections = Some(parse_bool_value(key, value)?),
            "automaticRuntimeUpdates" => {
                *automatic_runtime_updates = Some(parse_bool_value(key, value)?);
            }
            "automaticServerUpdates" => {
                *automatic_server_updates = Some(parse_bool_value(key, value)?);
            }
            "automaticUpdateWindow" => {
                *automatic_update_window = Some(parse_update_window(key, value)?);
            }
            "computerUseEnabled" => *computer_use_enabled = Some(parse_bool_value(key, value)?),
            "cuaStrictInputGuards" => {
                *cua_strict_input_guards = Some(parse_bool_value(key, value)?);
            }
            "enableComputerScreenCapture" => {
                *enable_computer_screen_capture = Some(parse_bool_value(key, value)?);
            }
            "finalConfirm" => *final_confirm = Some(parse_bool_value(key, value)?),
            "vaultFenceEnabled" => *vault_fence_enabled = Some(parse_bool_value(key, value)?),
            "enforceWorkspaceTransferInFullAccess" => {
                *enforce_workspace_transfer_in_full_access = Some(parse_bool_value(key, value)?);
            }
            "defaultExecutionMachine" => {
                *default_execution_machine = Some(
                    value
                        .as_str()
                        .ok_or_else(|| invalid_value_error(key))?
                        .to_owned(),
                );
            }
            "promptSuggestions" => *prompt_suggestions = Some(parse_bool_value(key, value)?),
            "enableAgentBrowserAccess" => {
                *enable_agent_browser_access = Some(parse_bool_value(key, value)?);
            }
            "showAgentCursor" => *show_agent_cursor = Some(parse_bool_value(key, value)?),
            "cursorNameLabel" => *cursor_name_label = Some(parse_cursor_name_label(key, value)?),
            "directMode" => *direct_mode = Some(parse_direct_mode(key, value)?),
            "cursorWindowBorder" => *cursor_window_border = Some(parse_bool_value(key, value)?),
            "memoryEnabled" => *memory_enabled = Some(parse_bool_value(key, value)?),
            "memorySyncEnabled" => *memory_sync_enabled = Some(parse_bool_value(key, value)?),
            "memoryEpisodicRetention" => {
                *memory_episodic_retention = Some(parse_memory_episodic_retention(key, value)?);
            }
            "memoryDreamEnabled" => *memory_dream_enabled = Some(parse_bool_value(key, value)?),
            "memoryDreamRequireL1Approval" => {
                *memory_dream_require_l1_approval = Some(parse_bool_value(key, value)?);
            }
            "memoryDreamModel" => {
                *memory_dream_model = Some(Box::new(parse_memory_dream_model(key, value)?));
            }
            "memoryDreamAuthorizedProviders" => {
                *memory_dream_authorized_providers =
                    Some(Box::new(parse_dream_authorized_providers(key, value)?));
            }
            "memorySemanticEnabled" => {
                *memory_semantic_enabled = Some(parse_bool_value(key, value)?);
            }
            "automaticGitFetchInterval" => {
                *automatic_git_fetch_interval =
                    Some(parse_automatic_git_fetch_interval(key, value)?);
            }
            "newWorktreesStartFromOrigin" => {
                *new_worktrees_start_from_origin = Some(parse_bool_value(key, value)?);
            }
            "textGenerationModelSelection" => {
                *text_generation_model_selection = Some(parse_model_selection(key, value)?);
            }
            "sourceControlWritingStyle" => {
                *source_control_writing_style = Some(
                    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?,
                );
            }
            "pullRequestWatchPolicy" => {
                *pull_request_watch_policy = Some(
                    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?,
                );
            }
            "githubAccountChoices" => {
                *github_account_choices = Some(
                    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?,
                );
            }
            "sourceControlCustomInstructions" => {
                *source_control_custom_instructions = Some(
                    value
                        .as_str()
                        .ok_or_else(|| invalid_value_error(key))?
                        .trim_matches(is_ecmascript_whitespace)
                        .to_owned(),
                );
            }
            "followChangeRequestTemplates" => {
                *follow_change_request_templates = Some(parse_bool_value(key, value)?);
            }
            "threadTitleInstructions" => {
                *thread_title_instructions = Some(parse_title_instructions(key, value)?);
            }
            "disabledGlobalSkills" => {
                *disabled_global_skills = Some(parse_string_list(key, value)?);
            }
            "mcpLazyStartServers" => {
                *mcp_lazy_start_servers = Some(parse_mcp_lazy_servers(key, value)?);
            }
            "mcpEagerServers" => {
                *mcp_eager_servers = Some(parse_mcp_lazy_servers(key, value)?);
            }
            "agentToolListing" => {
                *agent_tool_listing = Some(parse_agent_tool_listing(key, value)?);
            }
            "enableAgentThemeWrites" => {
                *enable_agent_theme_writes = Some(parse_bool_value(key, value)?);
            }
            "disabledBuiltInSkills" => {
                *disabled_built_in_skills = Some(parse_string_list(key, value)?);
            }
            "remoteLiveAccess" => {
                *remote_live_access = Some(parse_remote_live_access(key, value)?);
            }
            "notifications" => {
                let parsed: goat2_contracts::HostNotificationSettings =
                    serde_json::from_value(value.clone()).map_err(|_| invalid_value_error(key))?;
                *notifications = Some(parsed.normalized());
            }
            "proactiveBot" => {
                *proactive_bot = Some(Box::new(parse_proactive_bot(key, value)?.normalized()));
            }
            "allowedModelProviders" => {
                *allowed_model_providers =
                    Some(Box::new(parse_allowed_model_providers(key, value)?));
            }
            "providerOrder" => *provider_order = Some(parse_provider_order(key, value)?),
            "blockedBrowserHosts" => {
                *blocked_browser_hosts = Some(parse_blocked_browser_hosts(key, value)?);
            }
            "browserCaptureRedaction" => {
                *browser_capture_redaction = Some(parse_browser_capture_redaction(key, value)?);
            }
            _ => unreachable!(
                "validate_human_patch enforces known settings and mcpServers rejected above"
            ),
        }
    }

    Ok(frame)
}

/// Validates `patch` across all `HostSettings` fields and emits the full sequence of
/// `ClientFrame`s required to apply it (`UpsertMcpServer`, `RemoveMcpServer`, `UpdateSettings`).
pub fn build_human_update_frames(
    req_id_prefix: &str,
    client_request_id_prefix: &str,
    patch: &Map<String, Value>,
    current_mcp_servers: Option<&BTreeMap<String, McpServerConfig>>,
) -> Result<Vec<ClientFrame>, Box<SurfaceError>> {
    validate_human_patch(patch)?;

    let mut frames = Vec::new();

    if let Some(mcp_val) = patch.get("mcpServers") {
        let servers = parse_mcp_servers("mcpServers", mcp_val)?;
        let target_names: HashSet<String> = servers.keys().cloned().collect();

        for (idx, (name, server)) in servers.into_iter().enumerate() {
            frames.push(ClientFrame::UpsertMcpServer {
                machine: None,
                req_id: format!("{req_id_prefix}-mcp-upsert-{idx}"),
                client_request_id: format!("{client_request_id_prefix}-mcp-upsert-{idx}"),
                name,
                server,
            });
        }

        if let Some(current) = current_mcp_servers {
            for (idx, name) in current
                .keys()
                .filter(|name| !target_names.contains(name.as_str()))
                .enumerate()
            {
                frames.push(ClientFrame::RemoveMcpServer {
                    req_id: format!("{req_id_prefix}-mcp-remove-{idx}"),
                    client_request_id: format!("{client_request_id_prefix}-mcp-remove-{idx}"),
                    name: name.clone(),
                    machine: None,
                });
            }
        }
    }

    let settings_patch: Map<String, Value> = patch
        .iter()
        .filter(|(key, _)| key.as_str() != "mcpServers")
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if !settings_patch.is_empty() {
        frames.push(build_human_update_frame(
            format!("{req_id_prefix}-settings"),
            format!("{client_request_id_prefix}-settings"),
            &settings_patch,
        )?);
    }

    Ok(frames)
}
