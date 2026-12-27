//! `ClientFrame` variants, part 2 of 10 continued: host settings and client presence. Each part appends its variants
//! and passes them on; the last part calls `client_frame_enum!` in `subscribe.rs`, which declares the enum.

macro_rules! client_frame_host_settings {
    ($($variants:tt)*) => {
        client_frame_secret_intake! {
            $($variants)*
            /// Change host settings; absent fields stay as they are. Answered by `command_result`.
            UpdateSettings {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                goat_bot_alerts: Option<crate::attention::GoatBotAlertsKnown>,
                /// Absent leaves cleanup settings unchanged.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "cleanup_patch_present"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::storage_cleanup::StorageCleanupSettingsPatch")]
                storage_cleanup: Option<crate::storage_cleanup::StorageCleanupSettingsPatch>,
                /// Null clears the override; absent leaves it unchanged.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "cleanup_patch_nullable"
                )]
                #[ts(optional)]
                #[schemars(with = "Option<crate::storage_cleanup::WorktreeCleanupPatch>")]
                worktree_cleanup: Option<Option<crate::storage_cleanup::WorktreeCleanupPatch>>,
                /// Replaces [crate::HostSettings::snooze_presets] (C5-32; at most
                /// [crate::limits::MAX_SNOOZE_PRESETS], known days only; `[]` empties the menu as in v1).
                /// Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::snooze::list::deserialize_input"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<crate::SnoozePresetInput>", length(max = 8))]
                snooze_presets: Option<Vec<crate::SnoozePresetInput>>,
                /// Sets [crate::HostSettings::snooze_limited_threads]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                snooze_limited_threads: Option<bool>,
                /// Sets [crate::HostSettings::auto_resume_limited_threads]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                auto_resume_limited_threads: Option<bool>,
                /// Sets [crate::HostSettings::keep_awake_while_agents_work] (C5-35). Absent leaves it; null is
                /// invalid. A person's setting: this frame is the only way to change it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                keep_awake_while_agents_work: Option<bool>,
                /// Sets [crate::HostSettings::keep_awake_display]. Absent leaves it; null is invalid.
                /// A person's setting: this frame is the only way to change it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                keep_awake_display: Option<bool>,
                /// Sets [crate::HostSettings::artifact_storage_limit_gib] (1 to 1024). Absent leaves it.
                /// A person's setting: this frame is the only way to change it.
                #[serde(
                    rename = "artifactStorageLimitGiB",
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::settings::present_artifact_storage_limit_gib"
                )]
                #[ts(optional)]
                #[schemars(with = "u32", range(min = 1, max = 1024))]
                artifact_storage_limit_gib: Option<u32>,
                /// Sets [crate::HostSettings::project_server_idle_minutes] (1 to 1440). Absent leaves it.
                /// A person's setting: this frame is the only way to change it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::settings::project_server_limits::present_idle_minutes"
                )]
                #[ts(optional)]
                #[schemars(with = "u32", range(min = 1, max = 1440))]
                project_server_idle_minutes: Option<u32>,
                /// Sets [crate::HostSettings::project_server_max_per_project] (1 to 6). Absent leaves it.
                /// A person's setting: this frame is the only way to change it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::settings::project_server_limits::present_max_per_project"
                )]
                #[ts(optional)]
                #[schemars(with = "u32", range(min = 1, max = 6))]
                project_server_max_per_project: Option<u32>,
                /// Sets [crate::HostSettings::project_server_max_global] (1 to 16). Absent leaves it.
                /// A person's setting: this frame is the only way to change it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::settings::project_server_limits::present_max_global"
                )]
                #[ts(optional)]
                #[schemars(with = "u32", range(min = 1, max = 16))]
                project_server_max_global: Option<u32>,
                /// Sets [crate::HostSettings::project_server_memory_cap_mib] (256 to 6144). Absent leaves it.
                /// A person's setting: this frame is the only way to change it.
                #[serde(
                    rename = "projectServerMemoryCapMiB",
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::settings::project_server_limits::present_memory_cap_mib"
                )]
                #[ts(optional)]
                #[schemars(with = "u32", range(min = 256, max = 6144))]
                project_server_memory_cap_mib: Option<u32>,
                /// Sets [crate::HostSettings::hub_standby_replication]. Absent leaves it; null is invalid.
                /// A person's setting: this frame is the only way to change it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                hub_standby_replication: Option<bool>,
                /// Replaces [crate::HostSettings::hub_standby_machines]; an empty list lets GOAT choose.
                /// Absent leaves it; null is invalid. A person's setting.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::settings::hub_standby_machines::deserialize_present"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<String>", length(max = 64), inner(length(min = 1, max = 256)))]
                hub_standby_machines: Option<Vec<String>>,
                /// Sets [crate::HostSettings::lan_connections] (docs/design/pen-lan-off.md). Absent leaves it; null is
                /// invalid. A person's setting: this frame is the only way to change it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                lan_connections: Option<bool>,
                /// Sets [crate::HostSettings::direct_mode] (and `lanConnections` with it: true only for lan). Absent leaves
                /// it; null is invalid. Wins over `lanConnections` in the same frame. A person's setting: this frame is the
                /// only way to change it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::DirectMode")]
                direct_mode: Option<crate::DirectMode>,
                /// Sets [crate::HostSettings::pen_impl] (Labs: the Pen implementation; Phase 4a-1). Absent leaves it;
                /// null is invalid. A person's setting: this frame from the local UI is the only way to change it, and
                /// it takes effect at the host's next start.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::PenImplChoice")]
                pen_impl: Option<crate::PenImplChoice>,
                /// Sets [crate::HostSettings::public_webhook_base_url]. Absent leaves it, an empty string clears it, null
                /// and an address that is not canonical are invalid. A person's setting: this frame is the only way to
                /// change it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::public_webhook_base_url::deserialize_present"
                )]
                #[ts(optional)]
                #[schemars(with = "String", length(max = 2048))]
                public_webhook_base_url: Option<String>,
                /// Sets [crate::HostSettings::automatic_runtime_updates]. Absent leaves it; null is invalid.
                /// A person's setting: this frame is the only way to change it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                automatic_runtime_updates: Option<bool>,
                /// Sets [crate::HostSettings::automatic_server_updates]. Absent leaves it; null is invalid.
                /// A person's setting: this frame is the only way to change it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                automatic_server_updates: Option<bool>,
                /// Sets [crate::HostSettings::automatic_update_window]. Absent leaves it; null waits for idle again.
                /// A person's setting: this frame is the only way to change it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nullable"
                )]
                #[ts(optional)]
                #[schemars(with = "Option<crate::AutomaticUpdateWindow>")]
                automatic_update_window: Option<Option<crate::AutomaticUpdateWindow>>,
                /// Sets [crate::HostSettings::computer_use_enabled]. Absent leaves it; null is invalid.
                /// A person's setting: when false, computer use fails closed on the host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                computer_use_enabled: Option<bool>,
                /// Sets [crate::HostSettings::enable_computer_screen_capture]. Absent leaves it; null
                /// is invalid. A person's setting: when false, computer use never captures pixels.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                enable_computer_screen_capture: Option<bool>,
                /// Sets [crate::HostSettings::cua_strict_input_guards]. Absent leaves it; null is invalid.
                /// A person's setting (`DF-411`): controls whether strict input guards restrict agents.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                cua_strict_input_guards: Option<bool>,
                /// Sets [crate::HostSettings::final_confirm]. Absent leaves it; null is invalid.
                /// A person's setting: controls whether normal threads ask before external actions.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                final_confirm: Option<bool>,
                /// Sets [crate::HostSettings::vault_fence_enabled]. Absent leaves it; null is invalid.
                /// A person's setting. Linked machines, web sessions and browsers that the host cannot
                /// place are refused.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                vault_fence_enabled: Option<bool>,
                /// Sets [crate::HostSettings::prompt_suggestions]. Absent leaves it; null is invalid.
                /// A person's setting: whether the composer offers a predicted next prompt.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                prompt_suggestions: Option<bool>,
                /// Sets [crate::HostSettings::default_execution_machine]: `"last"`, `"hub"` or a
                /// machine node id. Absent leaves it; null or any other value refuses the update.
                /// A person's setting (#6216).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::execution_machine::setting::deserialize_present"
                )]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 256))]
                default_execution_machine: Option<String>,
                /// Sets [crate::HostSettings::enable_agent_browser_access]. Absent leaves it; null is
                /// invalid. A person's setting: when false, agents cannot use browser tabs.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                enable_agent_browser_access: Option<bool>,
                /// Replaces [crate::HostSettings::blocked_browser_hosts] (whole list). Absent leaves it; null or an
                /// entry that is not a host name refuses the update. A person's setting.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::blocked_browser_hosts::deserialize_present"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<String>")]
                blocked_browser_hosts: Option<Vec<String>>,
                /// Sets [crate::HostSettings::browser_capture_redaction]. Absent leaves it; null and unknown values
                /// refuse the update. A person's setting.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::browser_capture_redaction::BrowserCaptureRedaction")]
                browser_capture_redaction:
                    Option<crate::browser_capture_redaction::BrowserCaptureRedaction>,
                /// Sets [crate::HostSettings::show_agent_cursor]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                show_agent_cursor: Option<bool>,
                /// Sets [crate::HostSettings::cursor_name_label]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::settings::CursorNameLabel")]
                cursor_name_label: Option<crate::settings::CursorNameLabel>,
                /// Sets [crate::HostSettings::cursor_window_border]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                cursor_window_border: Option<bool>,
                /// Sets [crate::HostSettings::memory_enabled]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                memory_enabled: Option<bool>,
                /// Sets [crate::HostSettings::memory_sync_enabled]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                memory_sync_enabled: Option<bool>,
                /// Sets [crate::HostSettings::memory_episodic_retention]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::memory::MemoryEpisodicRetention")]
                memory_episodic_retention: Option<crate::memory::MemoryEpisodicRetention>,
                /// Sets [crate::HostSettings::memory_dream_enabled]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                memory_dream_enabled: Option<bool>,
                /// Sets [crate::HostSettings::memory_dream_require_l1_approval]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                memory_dream_require_l1_approval: Option<bool>,
                /// Sets [crate::HostSettings::memory_dream_model]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional, as = "Option<crate::memory::MemoryDreamModelConfig>")]
                #[schemars(with = "crate::memory::MemoryDreamModelConfig")]
                memory_dream_model: Option<Box<crate::memory::MemoryDreamModelConfig>>,
                /// Sets [crate::HostSettings::memory_dream_authorized_providers]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::settings::dream_authorized_providers::deserialize_present_boxed"
                )]
                #[ts(as = "Option<Vec<String>>", optional)]
                #[schemars(with = "Vec<String>")]
                memory_dream_authorized_providers: Option<Box<Vec<String>>>,
                /// Sets [crate::HostSettings::memory_semantic_enabled]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                memory_semantic_enabled: Option<bool>,
                /// Sets [crate::HostSettings::automatic_git_fetch_interval] (milliseconds; 0 = off).
                /// Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::settings::automatic_git_fetch_interval::deserialize_present"
                )]
                #[ts(optional)]
                #[schemars(with = "u32", range(max = 86_400_000))]
                automatic_git_fetch_interval: Option<u32>,
                /// Sets [crate::HostSettings::sidebar_auto_settle_on_merge]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                sidebar_auto_settle_on_merge: Option<bool>,
                /// Sets [crate::HostSettings::sidebar_auto_settle_keep_pull_requests]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                sidebar_auto_settle_keep_pull_requests: Option<bool>,
                /// Sets [crate::HostSettings::new_worktrees_start_from_origin]. Absent leaves it as it is;
                /// null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                new_worktrees_start_from_origin: Option<bool>,
                /// Sets [crate::HostSettings::text_generation_model_selection]. Absent leaves it; null is
                /// invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::ModelSelection")]
                text_generation_model_selection: Option<crate::ModelSelection>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::SourceControlWritingStyle")]
                source_control_writing_style: Option<crate::SourceControlWritingStyle>,
                /// Replaces the host-to-login GitHub account choices; an empty map clears them.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "std::collections::BTreeMap<String, String>")]
                github_account_choices: Option<std::collections::BTreeMap<String, String>>,
                /// Atomically set or clear one host's GitHub account choice.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "std::collections::BTreeMap<String, Option<String>>")]
                github_account_choice_patch: Option<std::collections::BTreeMap<String, Option<String>>>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::settings::source_control_instructions::deserialize_present"
                )]
                #[ts(optional)]
                #[schemars(with = "String")]
                source_control_custom_instructions: Option<String>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                follow_change_request_templates: Option<bool>,
                /// Sets [crate::HostSettings::thread_title_instructions] (trimmed, bounded the same way; ""
                /// clears it). Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::settings::title_instructions::deserialize_present"
                )]
                #[ts(optional)]
                #[schemars(with = "String", length(max = 4096))]
                thread_title_instructions: Option<String>,
                /// Sets [crate::HostSettings::disabled_global_skills]. Absent leaves it as it is; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<String>")]
                disabled_global_skills: Option<Vec<String>>,
                /// Sets [crate::HostSettings::agent_tool_listing]. Absent leaves it as it is; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::skills_mcp::AgentToolListing")]
                agent_tool_listing: Option<crate::skills_mcp::AgentToolListing>,
                /// Sets [crate::HostSettings::enable_agent_theme_writes]. Absent leaves it as it is; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                enable_agent_theme_writes: Option<bool>,
                /// Sets [crate::HostSettings::mcp_lazy_start_servers]. Absent leaves it as it is; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<String>")]
                mcp_lazy_start_servers: Option<Vec<String>>,
                /// Sets [crate::HostSettings::mcp_eager_servers]. Absent leaves it as it is; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<String>")]
                mcp_eager_servers: Option<Vec<String>>,
                /// Sets [crate::HostSettings::disabled_built_in_skills]. Absent leaves it as it is; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<String>")]
                disabled_built_in_skills: Option<Vec<String>>,
                /// Sets [crate::HostSettings::provider_order] (goat-si/goat#4257): at most
                /// [crate::MAX_PROVIDER_ORDER] provider instance ids, each listed once; `[]` returns to the
                /// built-in order. Absent leaves it; null is invalid. A person's setting: this frame is the
                /// only way to change it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::settings::provider_order::deserialize_present"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<String>", length(max = 128))]
                provider_order: Option<Vec<String>>,
                /// Stars and unstars models in [crate::HostSettings::model_favorites] (goat-si/goat#6330;
                /// v1 `setModelFavorites`), applied in order: at most [crate::MAX_MODEL_FAVORITES] changes,
                /// each naming a valid provider instance id and model id. Absent leaves the list; null is
                /// invalid. A person's setting; a paired phone may send it alone with `settings:write`.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::settings::model_favorites::deserialize_present"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<crate::ModelFavoriteChange>", length(max = 256))]
                set_model_favorites: Option<Vec<crate::ModelFavoriteChange>>,
                /// Changes [crate::HostSettings::remote_live_access] for the surfaces it names; absent
                /// leaves it, null and an empty object are invalid. A person's setting: never built by
                /// the agent surface.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::RemoteLiveAccessPatch")]
                remote_live_access: Option<crate::RemoteLiveAccessPatch>,
                /// Replace the pull request watch policy; absent leaves it unchanged.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::PullRequestWatchPolicy")]
                pull_request_watch_policy: Option<crate::PullRequestWatchPolicy>,
                /// Sets [crate::HostSettings::notifications]. Absent leaves it unchanged; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::HostNotificationSettings")]
                notifications: Option<crate::HostNotificationSettings>,
                /// Sets [crate::HostSettings::proactive_bot]. Absent leaves it unchanged; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::ProactiveBotSettings")]
                proactive_bot: Option<Box<crate::ProactiveBotSettings>>,
                /// Replaces [crate::HostSettings::allowed_model_providers] (whole list; empty clears).
                /// Absent leaves it unchanged; null or invalid entries are refused.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::allowed_model_providers::deserialize_present_boxed"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<String>", length(max = 128))]
                allowed_model_providers: Option<Box<Vec<String>>>,
                /// Replaces [crate::HostSettings::driver_default_accounts]; an empty map clears it. Absent leaves it; null is invalid. A person's setting, as are the account settings below.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::account_settings::defaults_present"
                )]
                #[ts(optional)]
                #[schemars(with = "std::collections::BTreeMap<String, String>")]
                driver_default_accounts: Option<Box<std::collections::BTreeMap<String, String>>>,
                /// Replaces [crate::HostSettings::provider_account_order]; an empty map clears it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::account_settings::lists_present"
                )]
                #[ts(optional)]
                #[schemars(with = "std::collections::BTreeMap<String, Vec<String>>")]
                provider_account_order: Option<Box<std::collections::BTreeMap<String, Vec<String>>>>,
                /// Replaces [crate::HostSettings::paused_accounts]; an empty map clears it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::account_settings::lists_present"
                )]
                #[ts(optional)]
                #[schemars(with = "std::collections::BTreeMap<String, Vec<String>>")]
                paused_accounts: Option<Box<std::collections::BTreeMap<String, Vec<String>>>>,
                /// Sets [crate::HostSettings::automatic_account_switching]; false turns it off, absent leaves it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                automatic_account_switching: Option<bool>,
                /// Sets [crate::HostSettings::exclude_api_keys_from_auto_switch].
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                exclude_api_keys_from_auto_switch: Option<bool>,
                /// Sets [crate::HostSettings::codex_allow_extra_credits].
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                codex_allow_extra_credits: Option<bool>,
                /// Sets [crate::HostSettings::running_session_switch_policy].
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::RunningSessionSwitchPolicy")]
                running_session_switch_policy: Option<crate::RunningSessionSwitchPolicy>,
                /// Sets [crate::HostSettings::claude_oauth_usage_checks].
                #[serde(
                    default,
                    rename = "claudeOAuthUsageChecks",
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                claude_oauth_usage_checks: Option<bool>,
                /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Change one entry of a driver's account settings: its default account, one account's pause, its account
            /// order or one account's name. The machine that owns the accounts applies it to its present settings, so
            /// edits of different accounts sent at the same time all stay (update_settings replaces whole maps).
            /// Answered with providerAccounts. Only sent when host_status.multiAccountSettings is true.
            PatchProviderAccounts {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// The driver kind every account of the edit must belong to, for example codex.
                driver: String,
                edit: crate::ProviderAccountEdit,
                /// Target another Pen-linked machine. One that is too old answers remote_outdated.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Redeem one earned reset of a provider account's plan limits (usage.resetCredits). It spends the
            /// reset and cannot be undone, so it is sent only after the person confirmed. For this host's own
            /// accounts only. Answered with resetCreditOutcome; the refreshed limits follow on the providers feed.
            ProviderConsumeResetCredit {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                /// Also names the attempt for the provider. While the host has no answer to an attempt, the next one on
                /// the same account repeats it, whatever its id, so a lost answer never spends a second reset.
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                /// usage.accountKey of the reading the person confirmed on. The host redeems nothing when the instance
                /// is on another account by now.
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                account_key: String,
                /// The reset to redeem (usage.resetCredits.nextCreditId). Absent: the provider picks the next one.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "String")]
                credit_id: Option<String>,
            },
            /// Fire-and-forget client surface presence heartbeat used by the host presence registry
            /// and held-event escalation policy. Paired phone sockets are forced to `Mobile` on the host.
            SetClientPresence {
                /// Monotonic sequence number per connection (`seq < last` dropped, `seq == last` refreshes TTL).
                #[ts(type = "number")]
                seq: u64,
                /// Surface kind reported by the client (host overrides to `Mobile` on phone sockets).
                device_kind: crate::ClientSurfaceKind,
                /// Whether the window/app currently holds focus.
                focused: bool,
                /// Whether the window/app is currently visible (not minimized/backgrounded).
                visible: bool,
                /// Current top-level UI mode (for example `"threads"`, `"inbox"`, `"bots"`, `"settings"`).
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                mode: Option<String>,
                /// Thread ids currently displayed on screen on this connection (capped on the host).
                #[serde(default, skip_serializing_if = "Vec::is_empty")]
                #[ts(as = "Option<Vec<String>>", optional)]
                active_thread_ids: Vec<String>,
                /// Currently selected inbox request id on this connection, if any.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                selected_inbox_request_id: Option<String>,
                /// Whether voice capture is active on this connection.
                #[serde(default)]
                voice_active: bool,
                /// Whether OS banners are deliverable on this connection (permission granted and enabled).
                #[serde(default)]
                banners_deliverable: bool,
            },
            /// A paired phone asks for the key this host seals its pushes with (capability push_seal/1), confirms it,
            /// or turns sealing off. Answered by the push_seal_key host frame. The host seals nothing for a key until
            /// the phone names it here in knownKid; a request without one means the phone has lost its key.
            PushSealKey {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                /// The account of the push relay registration (phone_hello.push.accountId).
                #[schemars(length(min = 1, max = 128))]
                account_id: String,
                /// The device id this phone registered at the push relay.
                #[schemars(length(min = 1, max = 128))]
                device_id: String,
                /// The key id the phone holds together with its replay ledger.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(length(min = 1, max = 64))]
                known_kid: Option<String>,
                /// The phone cannot open sealed pushes any more: forget its key and ring it as before.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(optional, as = "Option<bool>")]
                disable: bool,
            },
            /// Create or update an external MCP server (W4-3). Secret `env`/`headers` values are write-only,
            /// persisted in `FileSecretStore` only, digested in the command dedupe cache, and never stored in
            /// `settings.json` or echoed on `HostFrame::Settings`. This host only: its command, arguments,
        }
    };
}
