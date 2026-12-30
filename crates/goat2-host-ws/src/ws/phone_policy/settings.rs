use super::*;

pub(super) fn update_appearance_policy(frame: &ClientFrame) -> PhoneFramePolicy {
    // This machine's appearance (devlog 2026-12-11 prompt themes, D8): a phone follows the theme
    // with the scope it reads threads with, and answers an agent theme review (Keep / Undo /
    // Restore / Reset) with settings:write. The palette, theme list and mode stay with the
    // desktop's Settings > Appearance: any other update_appearance field is local-UI only.
    match frame {
        ClientFrame::UpdateAppearance {
            theme_mode: None,
            theme_id: None,
            custom_themes: None,
            theme_action: Some(_),
            layout: None,
            ..
        } => PhoneFramePolicy::Scope("settings:write"),
        _ => PhoneFramePolicy::LocalUiOnly,
    }
}

pub(super) fn codex_hooks_policy(
    has_machine: bool,
    request: &goat2_contracts::CodexHooksRequest,
) -> PhoneFramePolicy {
    // Codex hooks: remote-machine requests, arbitrary folder probes (`cwd`), and all
    // trust/enablement writes stay LocalUiOnly; local global/thread list stays orchestration:read.
    if has_machine {
        return PhoneFramePolicy::LocalUiOnly;
    }
    match request {
        goat2_contracts::CodexHooksRequest::List { cwd: Some(_), .. }
        | goat2_contracts::CodexHooksRequest::Update { .. } => PhoneFramePolicy::LocalUiOnly,
        goat2_contracts::CodexHooksRequest::List { cwd: None, .. } => {
            PhoneFramePolicy::Scope("orchestration:read")
        }
    }
}

pub(super) fn proactive_action_policy(
    action: &goat2_contracts::ProactiveAction,
) -> PhoneFramePolicy {
    match action {
        goat2_contracts::ProactiveAction::GetStatus
        | goat2_contracts::ProactiveAction::ListBriefings { .. }
        | goat2_contracts::ProactiveAction::ListAudit { .. } => {
            PhoneFramePolicy::Scope("orchestration:read")
        }
        goat2_contracts::ProactiveAction::RunNow { .. }
        | goat2_contracts::ProactiveAction::DismissBriefing { .. }
        | goat2_contracts::ProactiveAction::MarkBriefingRead { .. }
        | goat2_contracts::ProactiveAction::SnoozeItem { .. }
        | goat2_contracts::ProactiveAction::MuteSource { .. }
        | goat2_contracts::ProactiveAction::DiscardDraft { .. } => {
            PhoneFramePolicy::Scope("orchestration:operate")
        }
        goat2_contracts::ProactiveAction::PrepareDraftSend { .. }
        | goat2_contracts::ProactiveAction::SendDraft { .. }
        // Like the settings they are part of.
        | goat2_contracts::ProactiveAction::AddWatch { .. }
        | goat2_contracts::ProactiveAction::SetWatchMuted { .. }
        | goat2_contracts::ProactiveAction::RemoveWatch { .. }
        | goat2_contracts::ProactiveAction::UpdateDiscordToken { .. } => {
            PhoneFramePolicy::Scope("settings:write")
        }
    }
}

/// Host-local settings: paired phones may ONLY update the phone-safe fields listed below for this
/// host (`machine: None`) under `settings:write`. Every field is destructured exhaustively (no `..`)
/// so any future setting fails to compile until classified.
pub(super) fn update_settings_policy(frame: &ClientFrame) -> PhoneFramePolicy {
    let ClientFrame::UpdateSettings {
        req_id: _,
        client_request_id: _,
        goat_bot_alerts,
        notifications,
        proactive_bot,
        allowed_model_providers,
        driver_default_accounts,
        provider_account_order,
        paused_accounts,
        automatic_account_switching,
        exclude_api_keys_from_auto_switch,
        codex_allow_extra_credits,
        running_session_switch_policy,
        claude_oauth_usage_checks,
        storage_cleanup,
        worktree_cleanup,
        snooze_presets,
        snooze_limited_threads,
        auto_resume_limited_threads,
        keep_awake_while_agents_work,
        keep_awake_display,
        artifact_storage_limit_gib,
        project_server_idle_minutes,
        project_server_max_per_project,
        project_server_max_global,
        project_server_memory_cap_mib,
        hub_standby_replication,
        hub_standby_machines,
        lan_connections,
        public_webhook_base_url,
        direct_mode,
        automatic_runtime_updates,
        automatic_server_updates,
        automatic_update_window,
        computer_use_enabled,
        enable_computer_screen_capture,
        cua_strict_input_guards,
        final_confirm,
        vault_fence_enabled,
        enforce_workspace_transfer_in_full_access,
        default_execution_machine,
        prompt_suggestions,
        enable_agent_browser_access,
        blocked_browser_hosts,
        browser_capture_redaction,
        show_agent_cursor,
        cursor_name_label,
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
        sidebar_auto_settle_on_merge,
        sidebar_auto_settle_keep_pull_requests,
        new_worktrees_start_from_origin,
        text_generation_model_selection,
        source_control_writing_style,
        github_account_choices,
        github_account_choice_patch,
        source_control_custom_instructions,
        follow_change_request_templates,
        thread_title_instructions,
        disabled_global_skills,
        agent_tool_listing,
        enable_agent_theme_writes,
        mcp_lazy_start_servers,
        mcp_eager_servers,
        disabled_built_in_skills,
        provider_order,
        set_model_favorites,
        remote_live_access,
        pull_request_watch_policy,
        machine,
    } = frame
    else {
        return PhoneFramePolicy::LocalUiOnly;
    };

    // A phone may change, on this machine only, its notifications, prompt suggestions, starred models (#6330), the
    // Vault fence (SV-6B), the default execution machine and the memory and Dreaming choices of #5921: on/off,
    // retention, L1 approval, automatic Dreaming and the providers that may receive memory, so consent can be
    // revoked from the phone. The Dreaming model, sync, semantic index and every other setting stay on a local UI.
    let has_phone_patch = goat_bot_alerts.is_some()
        || notifications.is_some()
        || proactive_bot.is_some()
        || default_execution_machine.is_some()
        || prompt_suggestions.is_some()
        || vault_fence_enabled.is_some()
        || set_model_favorites.is_some()
        || memory_enabled.is_some()
        || memory_episodic_retention.is_some()
        || memory_dream_enabled.is_some()
        || memory_dream_require_l1_approval.is_some()
        || memory_dream_authorized_providers.is_some();
    let only_phone_fields = machine.is_none()
        && storage_cleanup.is_none()
        && worktree_cleanup.is_none()
        && snooze_presets.is_none()
        && snooze_limited_threads.is_none()
        && auto_resume_limited_threads.is_none()
        && keep_awake_while_agents_work.is_none()
        && keep_awake_display.is_none()
        && artifact_storage_limit_gib.is_none()
        && project_server_idle_minutes.is_none()
        && project_server_max_per_project.is_none()
        && project_server_max_global.is_none()
        && project_server_memory_cap_mib.is_none()
        && hub_standby_replication.is_none()
        && hub_standby_machines.is_none()
        && lan_connections.is_none()
        && public_webhook_base_url.is_none()
        && direct_mode.is_none()
        && automatic_runtime_updates.is_none()
        && automatic_server_updates.is_none()
        && automatic_update_window.is_none()
        && computer_use_enabled.is_none()
        && enable_computer_screen_capture.is_none()
        && cua_strict_input_guards.is_none()
        && enforce_workspace_transfer_in_full_access.is_none()
        && final_confirm.is_none()
        && enable_agent_browser_access.is_none()
        && blocked_browser_hosts.is_none()
        && browser_capture_redaction.is_none()
        && show_agent_cursor.is_none()
        && cursor_name_label.is_none()
        && cursor_window_border.is_none()
        && memory_sync_enabled.is_none()
        && memory_dream_model.is_none()
        && memory_semantic_enabled.is_none()
        && automatic_git_fetch_interval.is_none()
        && sidebar_auto_settle_on_merge.is_none()
        && sidebar_auto_settle_keep_pull_requests.is_none()
        && new_worktrees_start_from_origin.is_none()
        && text_generation_model_selection.is_none()
        && source_control_writing_style.is_none()
        && github_account_choices.is_none()
        && github_account_choice_patch.is_none()
        && source_control_custom_instructions.is_none()
        && follow_change_request_templates.is_none()
        && thread_title_instructions.is_none()
        && disabled_global_skills.is_none()
        && agent_tool_listing.is_none()
        && enable_agent_theme_writes.is_none()
        && mcp_lazy_start_servers.is_none()
        && mcp_eager_servers.is_none()
        && disabled_built_in_skills.is_none()
        && provider_order.is_none()
        && remote_live_access.is_none()
        && pull_request_watch_policy.is_none()
        && allowed_model_providers.is_none()
        && driver_default_accounts.is_none()
        && provider_account_order.is_none()
        && paused_accounts.is_none()
        && automatic_account_switching.is_none()
        && exclude_api_keys_from_auto_switch.is_none()
        && codex_allow_extra_credits.is_none()
        && running_session_switch_policy.is_none()
        && claude_oauth_usage_checks.is_none();
    if has_phone_patch && only_phone_fields {
        PhoneFramePolicy::Scope("settings:write")
    } else {
        PhoneFramePolicy::LocalUiOnly
    }
}
