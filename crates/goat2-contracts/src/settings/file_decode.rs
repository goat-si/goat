//! Version check and file-only compatibility decoder for `<dataDir>/settings.json`.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::{
    CursorNameLabel, DirectMode, HOST_SETTINGS_FILE_VERSION, HostSettings, ModelFavorite,
    PullRequestWatchPolicy, SourceControlWritingStyle, artifact_storage_limit_gib,
    automatic_git_fetch_interval, default_artifact_storage_limit_gib,
    default_automatic_git_fetch_interval, default_goat_bot_alerts,
    default_text_generation_model_selection, default_true, dream_authorized_providers,
    hub_standby_machines, model_favorites, project_server_limits, provider_order,
    source_control_instructions, title_instructions,
};
use crate::attention::GoatBotAlerts;
use crate::browser_capture_redaction::BrowserCaptureRedaction;
use crate::memory::{MemoryDreamModelConfig, MemoryEpisodicRetention};
use crate::model::ModelSelection;
use crate::skills_mcp::{AgentToolListing, McpServerConfig};

// File-only compatibility for v1's null override. Decode through a typed struct so duplicate
// known fields still fail rather than being silently collapsed by an intermediate JSON map.
pub(super) fn read_file_settings<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<HostSettings, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct FileSettings {
        #[serde(default = "default_goat_bot_alerts")]
        goat_bot_alerts: GoatBotAlerts,
        #[serde(default = "default_true")]
        new_worktrees_start_from_origin: bool,
        #[serde(default = "default_text_generation_model_selection")]
        text_generation_model_selection: ModelSelection,
        #[serde(default)]
        source_control_writing_style: SourceControlWritingStyle,
        #[serde(default)]
        github_account_choices: BTreeMap<String, String>,
        #[serde(default, deserialize_with = "source_control_instructions::deserialize")]
        source_control_custom_instructions: String,
        #[serde(default = "default_true")]
        follow_change_request_templates: bool,
        #[serde(default, deserialize_with = "title_instructions::deserialize")]
        thread_title_instructions: String,
        #[serde(default)]
        disabled_global_skills: Vec<String>,
        #[serde(default)]
        agent_tool_listing: AgentToolListing,
        #[serde(default)]
        enable_agent_theme_writes: bool,
        #[serde(default)]
        mcp_lazy_start_servers: Vec<String>,
        #[serde(default)]
        mcp_eager_servers: Vec<String>,
        #[serde(default)]
        disabled_built_in_skills: Vec<String>,
        #[serde(default)]
        mcp_servers: BTreeMap<String, McpServerConfig>,
        #[serde(default)]
        storage_cleanup: crate::storage_cleanup::StorageCleanupSettings,
        #[serde(default)]
        worktree_cleanup: Option<crate::storage_cleanup::WorktreeCleanup>,
        #[serde(
            default = "crate::snooze::default_snooze_presets",
            deserialize_with = "crate::snooze::list::deserialize"
        )]
        snooze_presets: Vec<crate::SnoozePreset>,
        #[serde(default)]
        snooze_limited_threads: bool,
        #[serde(default)]
        auto_resume_limited_threads: bool,
        #[serde(default = "default_true")]
        keep_awake_while_agents_work: bool,
        #[serde(default)]
        keep_awake_display: bool,
        #[serde(
            rename = "artifactStorageLimitGiB",
            default = "default_artifact_storage_limit_gib",
            deserialize_with = "artifact_storage_limit_gib"
        )]
        artifact_storage_limit_gib: u32,
        #[serde(
            default = "project_server_limits::default_idle_minutes",
            deserialize_with = "project_server_limits::idle_minutes"
        )]
        project_server_idle_minutes: u32,
        #[serde(
            default = "project_server_limits::default_max_per_project",
            deserialize_with = "project_server_limits::max_per_project"
        )]
        project_server_max_per_project: u32,
        #[serde(
            default = "project_server_limits::default_max_global",
            deserialize_with = "project_server_limits::max_global"
        )]
        project_server_max_global: u32,
        #[serde(
            rename = "projectServerMemoryCapMiB",
            default = "project_server_limits::default_memory_cap_mib",
            deserialize_with = "project_server_limits::memory_cap_mib"
        )]
        project_server_memory_cap_mib: u32,
        #[serde(default)]
        hub_standby_replication: bool,
        #[serde(default, deserialize_with = "hub_standby_machines::deserialize_file")]
        hub_standby_machines: Vec<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        lan_connections: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        direct_mode: Option<DirectMode>,
        /// Retired with the Go Pen node: read from an older settings.json and dropped at the next write.
        #[serde(default, rename = "penImpl")]
        _pen_impl: Option<serde::de::IgnoredAny>,
        #[serde(default = "default_true")]
        automatic_runtime_updates: bool,
        #[serde(default = "default_true")]
        automatic_server_updates: bool,
        #[serde(default, deserialize_with = "crate::update_window::deserialize_file")]
        automatic_update_window: Option<crate::AutomaticUpdateWindow>,
        #[serde(default = "default_true")]
        computer_use_enabled: bool,
        #[serde(default = "default_true")]
        enable_computer_screen_capture: bool,
        #[serde(default)]
        cua_strict_input_guards: bool,
        #[serde(default)]
        final_confirm: bool,
        #[serde(default)]
        vault_fence_enabled: bool,
        #[serde(default)]
        enforce_workspace_transfer_in_full_access: bool,
        #[serde(default = "default_true")]
        prompt_suggestions: bool,
        #[serde(
            default = "crate::execution_machine::default_execution_machine",
            deserialize_with = "crate::execution_machine::setting::deserialize_lenient"
        )]
        default_execution_machine: String,
        #[serde(default = "default_true")]
        enable_agent_browser_access: bool,
        #[serde(
            default,
            deserialize_with = "crate::blocked_browser_hosts::deserialize"
        )]
        blocked_browser_hosts: Vec<String>,
        #[serde(
            default,
            deserialize_with = "crate::browser_capture_redaction::deserialize_lenient"
        )]
        browser_capture_redaction: BrowserCaptureRedaction,
        #[serde(default = "default_true")]
        show_agent_cursor: bool,
        #[serde(default)]
        cursor_name_label: CursorNameLabel,
        #[serde(default = "default_true")]
        cursor_window_border: bool,
        #[serde(default = "default_true")]
        memory_enabled: bool,
        #[serde(default = "default_true")]
        memory_sync_enabled: bool,
        #[serde(default)]
        memory_episodic_retention: MemoryEpisodicRetention,
        #[serde(default = "default_true")]
        memory_dream_enabled: bool,
        #[serde(default)]
        memory_dream_require_l1_approval: bool,
        #[serde(default)]
        memory_dream_model: MemoryDreamModelConfig,
        #[serde(
            default,
            deserialize_with = "dream_authorized_providers::deserialize_file"
        )]
        memory_dream_authorized_providers: Vec<String>,
        #[serde(default = "default_true")]
        memory_semantic_enabled: bool,
        #[serde(
            default = "default_automatic_git_fetch_interval",
            deserialize_with = "automatic_git_fetch_interval::deserialize"
        )]
        automatic_git_fetch_interval: u32,
        #[serde(default = "default_true")]
        sidebar_auto_settle_on_merge: bool,
        #[serde(default)]
        sidebar_auto_settle_keep_pull_requests: bool,
        #[serde(default)]
        tailscale_proxy_routing: bool,
        #[serde(default)]
        cli_proxy_enabled: bool,
        #[serde(default)]
        cli_proxy_endpoint: Option<String>,
        #[serde(default, deserialize_with = "provider_order::deserialize_file")]
        provider_order: Vec<String>,
        #[serde(default, deserialize_with = "model_favorites::deserialize_file")]
        model_favorites: Vec<ModelFavorite>,
        #[serde(default)]
        remote_live_access: crate::RemoteLiveAccess,
        #[serde(default)]
        pull_request_watch_policy: PullRequestWatchPolicy,
        #[serde(default)]
        notifications: crate::HostNotificationSettings,
        #[serde(default)]
        proactive_bot: crate::ProactiveBotSettings,
        #[serde(
            default,
            deserialize_with = "crate::allowed_model_providers::deserialize"
        )]
        allowed_model_providers: Vec<String>,
        #[serde(default, deserialize_with = "crate::account_settings::defaults_file")]
        driver_default_accounts: BTreeMap<String, String>,
        #[serde(default, deserialize_with = "crate::account_settings::lists_file")]
        provider_account_order: BTreeMap<String, Vec<String>>,
        #[serde(default, deserialize_with = "crate::account_settings::lists_file")]
        paused_accounts: BTreeMap<String, Vec<String>>,
        #[serde(default = "default_true")]
        automatic_account_switching: bool,
        #[serde(default = "default_true")]
        exclude_api_keys_from_auto_switch: bool,
        #[serde(default)]
        codex_allow_extra_credits: bool,
        #[serde(default, deserialize_with = "crate::account_settings::policy_file")]
        running_session_switch_policy: Option<crate::RunningSessionSwitchPolicy>,
        #[serde(default, rename = "claudeOAuthUsageChecks")]
        claude_oauth_usage_checks: bool,
        #[serde(
            default,
            deserialize_with = "crate::public_webhook_base_url::deserialize_file"
        )]
        public_webhook_base_url: Option<String>,
    }
    let f = FileSettings::deserialize(d)?;
    Ok(HostSettings {
        goat_bot_alerts: f.goat_bot_alerts,
        new_worktrees_start_from_origin: f.new_worktrees_start_from_origin,
        text_generation_model_selection: f.text_generation_model_selection,
        pull_request_watch_policy: f.pull_request_watch_policy,
        pull_request_watch_policy_supported: false,
        source_control_writing_style: f.source_control_writing_style,
        github_account_choices: f.github_account_choices,
        source_control_custom_instructions: f.source_control_custom_instructions,
        follow_change_request_templates: f.follow_change_request_templates,
        thread_title_instructions: f.thread_title_instructions,
        disabled_global_skills: f.disabled_global_skills,
        agent_tool_listing: f.agent_tool_listing,
        enable_agent_theme_writes: f.enable_agent_theme_writes,
        mcp_lazy_start_servers: f.mcp_lazy_start_servers,
        mcp_eager_servers: f.mcp_eager_servers,
        disabled_built_in_skills: f.disabled_built_in_skills,
        mcp_servers: f.mcp_servers,
        storage_cleanup: f.storage_cleanup,
        worktree_cleanup: f.worktree_cleanup,
        snooze_presets: f.snooze_presets,
        snooze_limited_threads: f.snooze_limited_threads,
        auto_resume_limited_threads: f.auto_resume_limited_threads,
        keep_awake_while_agents_work: f.keep_awake_while_agents_work,
        keep_awake_display: f.keep_awake_display,
        artifact_storage_limit_gib: f.artifact_storage_limit_gib,
        project_server_idle_minutes: f.project_server_idle_minutes,
        project_server_max_per_project: f.project_server_max_per_project,
        project_server_max_global: f.project_server_max_global,
        project_server_memory_cap_mib: f.project_server_memory_cap_mib,
        hub_standby_replication: f.hub_standby_replication,
        hub_standby_machines: f.hub_standby_machines,
        lan_connections: f.lan_connections,
        direct_mode: f.direct_mode,
        automatic_runtime_updates: f.automatic_runtime_updates,
        automatic_server_updates: f.automatic_server_updates,
        automatic_update_window: f.automatic_update_window,
        computer_use_enabled: f.computer_use_enabled,
        enable_computer_screen_capture: f.enable_computer_screen_capture,
        cua_strict_input_guards: f.cua_strict_input_guards,
        final_confirm: f.final_confirm,
        vault_fence_enabled: f.vault_fence_enabled,
        enforce_workspace_transfer_in_full_access: f.enforce_workspace_transfer_in_full_access,
        prompt_suggestions: f.prompt_suggestions,
        default_execution_machine: f.default_execution_machine,
        enable_agent_browser_access: f.enable_agent_browser_access,
        blocked_browser_hosts: f.blocked_browser_hosts,
        browser_capture_redaction: f.browser_capture_redaction,
        show_agent_cursor: f.show_agent_cursor,
        cursor_name_label: f.cursor_name_label,
        cursor_window_border: f.cursor_window_border,
        memory_enabled: f.memory_enabled,
        memory_sync_enabled: f.memory_sync_enabled,
        memory_episodic_retention: f.memory_episodic_retention,
        memory_dream_enabled: f.memory_dream_enabled,
        memory_dream_require_l1_approval: f.memory_dream_require_l1_approval,
        memory_dream_model: f.memory_dream_model,
        memory_dream_authorized_providers: f.memory_dream_authorized_providers,
        memory_semantic_enabled: f.memory_semantic_enabled,
        automatic_git_fetch_interval: f.automatic_git_fetch_interval,
        sidebar_auto_settle_on_merge: f.sidebar_auto_settle_on_merge,
        sidebar_auto_settle_keep_pull_requests: f.sidebar_auto_settle_keep_pull_requests,
        tailscale_proxy_routing: f.tailscale_proxy_routing,
        cli_proxy_enabled: f.cli_proxy_enabled,
        cli_proxy_endpoint: f.cli_proxy_endpoint,
        provider_order: f.provider_order,
        model_favorites: f.model_favorites,
        remote_live_access: f.remote_live_access,
        notifications: f.notifications.loaded(),
        proactive_bot: f.proactive_bot.normalized(),
        allowed_model_providers: f.allowed_model_providers,
        driver_default_accounts: f.driver_default_accounts,
        provider_account_order: f.provider_account_order,
        paused_accounts: f.paused_accounts,
        automatic_account_switching: f.automatic_account_switching,
        exclude_api_keys_from_auto_switch: f.exclude_api_keys_from_auto_switch,
        codex_allow_extra_credits: f.codex_allow_extra_credits,
        running_session_switch_policy: f.running_session_switch_policy,
        claude_oauth_usage_checks: f.claude_oauth_usage_checks,
        public_webhook_base_url: f.public_webhook_base_url,
    })
}

pub(super) mod host_settings_file_version {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};
    pub fn serialize<S: Serializer>(v: &u32, s: S) -> Result<S::Ok, S::Error> {
        if *v != super::HOST_SETTINGS_FILE_VERSION {
            return Err(ser::Error::custom("unsupported settings.json version"));
        }
        s.serialize_u32(*v)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
        let v = u32::deserialize(d)?;
        if v != super::HOST_SETTINGS_FILE_VERSION {
            return Err(de::Error::custom(format!(
                "unsupported settings.json version {v}"
            )));
        }
        Ok(v)
    }
}
