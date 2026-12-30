//! Closed deserializer and helpers for peer UI settings and provider frames
//! (`PeerRpcBody::UiSettings` and `/mesh/panel_stream` settings/providers feeds).

use goat2_contracts::{ClientFrame, MachineRef};
use serde_json::Value;

const ALLOWED_SETTINGS_TYPES: &[&str] = &[
    "subscribe_settings",
    "subscribe_providers",
    "update_settings",
    "set_provider_instance",
    "delete_provider_instance",
    "refresh_providers",
    // Provider setup on the target (MESH_CAP_UI_REMOTE_PROVIDER_SETUP): install, reinstall,
    // cancel and sign-out carry no secret; sign-in answers and API keys stay off Pen 2.
    "provider_install_start",
    "provider_install_cancel",
    "provider_auth_logout",
    // Settings > Storage on the target (MESH_CAP_UI_REMOTE_STORAGE): a cleanup run and the
    // filtered snapshot of its cleanup feed (latest report and the run states it keeps).
    "subscribe_storage_cleanup",
    "run_storage_cleanup",
    // Settings > Skills & MCP on the target (MESH_CAP_UI_REMOTE_SKILLS_MCP): its own global skills
    // (no thread, no cwd) and MCP servers on/off, dropped keys and removal. No MCP command,
    // argument, URL or secret text crosses (`upsert_mcp_server` stays off this list).
    "rescan_global_skills",
    "remove_global_skill",
    "patch_mcp_server",
    "remove_mcp_server",
    // Add or change an MCP server on the target (MESH_CAP_UI_REMOTE_MCP_EDIT): command, arguments,
    // URL and secret values the person typed, stored only in the target's secret store.
    "upsert_mcp_server",
    // Settings > Source Control on the target (MESH_CAP_UI_REMOTE_SOURCE_CONTROL): its git and
    // forge CLIs (no thread, no cwd) and its GitHub App device sign-in. The token stays there;
    // only the user code and verification URL GitHub shows a person come back.
    "forge_providers",
    "forge_github_app",
    // Settings > Computer use on the target (MESH_CAP_UI_REMOTE_COMPUTER_USE): a read of its
    // computer-use permissions, helper and readiness. Granting them stays at its own screen.
    "computer_use_permissions",
    // And a thread's always-allowed apps there (list, revoke): thread control on the target.
    "list_computer_use_apps",
    "revoke_computer_use_app",
    // And Install driver there: the target installs its own pinned, SHA-256 verified driver
    // (thread-control trust: it widens what agents can control there).
    "computer_use_install_driver",
    // Settings > Devices on the target (MESH_CAP_UI_REMOTE_DEVICES): one step of its device service.
    "device_settings",
    // Cloud agents on the target (MESH_CAP_CLOUD_AGENTS): its accounts, sessions, starts and controls, with thread-control trust.
    "cloud_agent",
    // Fleet > Routing on the target (MESH_CAP_UI_REMOTE_FLEET_ROUTING): its Remote MCP Connect, with
    // thread-control trust (a client token gives an MCP client its threads).
    "fleet_routing",
    // Settings > Memory on the target (MESH_CAP_UI_REMOTE_MEMORY): its memory store's status,
    // files, history, search, dreams and maintenance, with thread-control trust.
    "subscribe_memory",
    "memory_list_files",
    "memory_read_file",
    "memory_write_file",
    "memory_search",
    "memory_forget",
    "memory_sync_now",
    "memory_compact",
    "memory_rebuild_index",
    "memory_external_sources",
    "memory_external_source_add",
    "memory_external_source_refresh",
    "memory_external_source_remove",
    "memory_dream_now",
    "memory_cancel_dream",
    "memory_dream_pending",
    "memory_dream_resolve",
    "memory_list_history_runs",
    "memory_revert_run",
    "memory_remove_file",
    "memory_semantic_action",
    "memory_effective_prompt",
    // Settings > Bots & Channels on the target (MESH_CAP_UI_REMOTE_BOTS): its bots and its Slack
    // channel, with thread-control trust (its bots run agents there).
    "list_bots",
    "create_bot",
    "update_bot",
    "bot_chat_tab",
    "reset_bot_memory",
    "archive_bot",
    "restore_bot",
    "delete_bot",
    "slack_channel",
    "bot_channel",
    // Settings > Security & System > Secrets on the target (MESH_CAP_UI_REMOTE_SECRETS): its vault's
    // metadata, and create, rotate and revoke there (a typed value goes there once, write-only).
    "list_secrets",
    "create_secret",
    "rotate_secret",
    "revoke_secret",
    // The 1Password accounts there (MESH_CAP_UI_SECRET_PROVIDERS).
    "secret_providers",
    // Settings > Providers > Codex hooks on the target (MESH_CAP_UI_REMOTE_CODEX_HOOKS):
    // global/provider-level hooks only (cwd and threadId are refused by skills_mcp_refusal).
    "codex_hooks",
    // Import from Codex on the target (MESH_CAP_UI_REMOTE_CODEX_IMPORT), with ManageThreads there.
    "list_codex_threads",
    "import_codex_threads",
    // Routines on the target (MESH_CAP_UI_REMOTE_ROUTINES), with thread-control trust: a routine runs agents there.
    // rotate_scheduled_task_webhook_token and rotate_webhook_token stay off this list: their answer is the new
    // secret or URL token, and a credential never crosses Pen 2.
    "list_scheduled_tasks",
    "create_scheduled_task",
    "update_scheduled_task",
    "delete_scheduled_task",
    "run_scheduled_task",
    "test_gate_script",
    "list_webhook_deliveries",
    "test_webhook_task",
    "replay_webhook_delivery",
];

/// Closed deserializer for `PeerRpcBody::UiSettings`: accepts only the allowlisted settings and
/// provider frames and refuses any frame carrying `machine` (no two-hop forwarding).
pub fn deserialize_ui_settings<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Box<ClientFrame>, D::Error> {
    use serde::Deserialize;
    use serde::de::Error;
    let value = Value::deserialize(d)?;
    let object = value
        .as_object()
        .ok_or_else(|| D::Error::custom("expected UI settings frame"))?;
    let kind = object
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| D::Error::custom("missing UI settings frame type"))?;
    if !ALLOWED_SETTINGS_TYPES.contains(&kind) {
        return Err(D::Error::custom("unsupported UI settings frame"));
    }
    if object.contains_key("machine") {
        return Err(D::Error::custom(
            "peer settings frame must not carry machine",
        ));
    }
    // A refusal never quotes the frame: an MCP server's environment and headers carry secrets.
    let frame: ClientFrame =
        serde_json::from_value(value).map_err(|_| D::Error::custom("invalid UI settings frame"))?;
    if let Some(refusal) = skills_mcp_refusal(&frame) {
        return Err(D::Error::custom(refusal));
    }
    Ok(Box::new(frame))
}

/// Why a Skills & MCP frame may not run on another machine, if it may not: a rescan names only
/// the target's own global roots (a thread's skills ride the remote panel path; a folder of the
/// sender means nothing there).
pub fn skills_mcp_refusal(frame: &ClientFrame) -> Option<&'static str> {
    match frame {
        ClientFrame::RescanGlobalSkills { thread_id, cwd, .. }
            if thread_id.is_some() || cwd.is_some() =>
        {
            Some("a remote skills rescan names no thread or folder")
        }
        ClientFrame::ForgeProviders { thread_id, cwd, .. }
            if thread_id.is_some() || cwd.is_some() =>
        {
            Some("a remote Source Control check names no thread or folder")
        }
        ClientFrame::CodexHooks {
            request:
                goat2_contracts::CodexHooksRequest::List { thread_id, cwd, .. }
                | goat2_contracts::CodexHooksRequest::Update { thread_id, cwd, .. },
            ..
        } if thread_id.is_some() || cwd.is_some() => {
            Some("a remote Codex hooks settings request names no thread or folder")
        }
        _ => None,
    }
}

/// Why a settings frame may not cross to another machine because it carries a credential: a
/// sidecar slot's bearer token is entered on the machine that runs the slot and never crosses
/// Pen 2. Checked before relaying and again when a peer admits the frame.
pub fn credential_refusal(frame: &ClientFrame) -> Option<&'static str> {
    match frame {
        ClientFrame::BotChannel {
            request: goat2_contracts::BotChannelOp::UpsertSidecarSlot { slot },
            ..
        } if slot.bearer_token.is_some() => Some(
            "A sidecar bearer token never leaves its machine: enter it in Settings on the machine that runs the slot",
        ),
        _ => None,
    }
}

/// Returns the target `machine` of a settings or provider frame, if present. A skills rescan
/// with a `threadId` is a thread panel frame (`remoteSkills`), never a settings frame.
pub fn settings_machine(frame: &ClientFrame) -> Option<&MachineRef> {
    match frame {
        ClientFrame::SubscribeSettings { machine, .. }
        | ClientFrame::SubscribeProviders { machine, .. }
        | ClientFrame::UpdateSettings { machine, .. }
        | ClientFrame::SetProviderInstance { machine, .. }
        | ClientFrame::DeleteProviderInstance { machine, .. }
        | ClientFrame::RefreshProviders { machine, .. }
        | ClientFrame::ProviderInstallStart { machine, .. }
        | ClientFrame::ProviderInstallCancel { machine, .. }
        | ClientFrame::ProviderAuthLogout { machine, .. }
        | ClientFrame::SubscribeStorageCleanup { machine, .. }
        | ClientFrame::RunStorageCleanup { machine, .. }
        | ClientFrame::RescanGlobalSkills {
            machine,
            thread_id: None,
            ..
        }
        | ClientFrame::RemoveGlobalSkill { machine, .. }
        | ClientFrame::PatchMcpServer { machine, .. }
        | ClientFrame::PatchProviderAccounts { machine, .. }
        | ClientFrame::RemoveMcpServer { machine, .. }
        | ClientFrame::UpsertMcpServer { machine, .. }
        | ClientFrame::ForgeProviders {
            machine,
            thread_id: None,
            ..
        }
        | ClientFrame::ForgeGithubApp { machine, .. }
        | ClientFrame::ComputerUsePermissions { machine, .. }
        | ClientFrame::ListComputerUseApps { machine, .. }
        | ClientFrame::RevokeComputerUseApp { machine, .. }
        | ClientFrame::ComputerUseInstallDriver { machine, .. }
        | ClientFrame::DeviceSettings { machine, .. }
        | ClientFrame::CloudAgent { machine, .. }
        | ClientFrame::FleetRouting { machine, .. }
        | ClientFrame::SubscribeMemory { machine, .. }
        | ClientFrame::MemoryListFiles { machine, .. }
        | ClientFrame::MemoryReadFile { machine, .. }
        | ClientFrame::MemoryWriteFile { machine, .. }
        | ClientFrame::MemorySearch { machine, .. }
        | ClientFrame::MemoryForget { machine, .. }
        | ClientFrame::MemorySyncNow { machine, .. }
        | ClientFrame::MemoryCompact { machine, .. }
        | ClientFrame::MemoryRebuildIndex { machine, .. }
        | ClientFrame::MemoryExternalSources { machine, .. }
        | ClientFrame::MemoryExternalSourceAdd { machine, .. }
        | ClientFrame::MemoryExternalSourceRefresh { machine, .. }
        | ClientFrame::MemoryExternalSourceRemove { machine, .. }
        | ClientFrame::MemoryDreamNow { machine, .. }
        | ClientFrame::MemoryCancelDream { machine, .. }
        | ClientFrame::MemoryDreamPending { machine, .. }
        | ClientFrame::MemoryDreamResolve { machine, .. }
        | ClientFrame::MemoryListHistoryRuns { machine, .. }
        | ClientFrame::MemoryRevertRun { machine, .. }
        | ClientFrame::MemoryRemoveFile { machine, .. }
        | ClientFrame::MemorySemanticAction { machine, .. }
        | ClientFrame::MemoryEffectivePrompt { machine, .. }
        | ClientFrame::ListBots { machine, .. }
        | ClientFrame::CreateBot { machine, .. }
        | ClientFrame::UpdateBot { machine, .. }
        | ClientFrame::BotChatTab { machine, .. }
        | ClientFrame::ArchiveBot { machine, .. }
        | ClientFrame::RestoreBot { machine, .. }
        | ClientFrame::DeleteBot { machine, .. }
        | ClientFrame::ResetBotMemory { machine, .. }
        | ClientFrame::SlackChannel { machine, .. }
        | ClientFrame::BotChannel { machine, .. }
        | ClientFrame::ListSecrets { machine, .. }
        | ClientFrame::CreateSecret { machine, .. }
        | ClientFrame::RotateSecret { machine, .. }
        | ClientFrame::RevokeSecret { machine, .. }
        | ClientFrame::SecretProviders { machine, .. }
        | ClientFrame::ListCodexThreads { machine, .. }
        | ClientFrame::ImportCodexThreads { machine, .. }
        | ClientFrame::ListScheduledTasks { machine, .. }
        | ClientFrame::CreateScheduledTask { machine, .. }
        | ClientFrame::UpdateScheduledTask { machine, .. }
        | ClientFrame::DeleteScheduledTask { machine, .. }
        | ClientFrame::RunScheduledTask { machine, .. }
        | ClientFrame::ListWebhookDeliveries { machine, .. }
        | ClientFrame::TestWebhookTask { machine, .. }
        | ClientFrame::TestGateScript { machine, .. }
        | ClientFrame::ReplayWebhookDelivery { machine, .. }
        | ClientFrame::CodexHooks {
            machine,
            request:
                goat2_contracts::CodexHooksRequest::List {
                    thread_id: None, ..
                }
                | goat2_contracts::CodexHooksRequest::Update {
                    thread_id: None, ..
                },
            ..
        } => machine.as_ref(),
        _ => None,
    }
}

/// Clears `machine` on an allowlisted settings or provider frame before forwarding to the peer.
/// Returns `false` for non-settings frames.
pub fn clear_settings_machine(frame: &mut ClientFrame) -> bool {
    match frame {
        ClientFrame::SubscribeSettings { machine, .. }
        | ClientFrame::SubscribeProviders { machine, .. }
        | ClientFrame::UpdateSettings { machine, .. }
        | ClientFrame::SetProviderInstance { machine, .. }
        | ClientFrame::DeleteProviderInstance { machine, .. }
        | ClientFrame::RefreshProviders { machine, .. }
        | ClientFrame::ProviderInstallStart { machine, .. }
        | ClientFrame::ProviderInstallCancel { machine, .. }
        | ClientFrame::ProviderAuthLogout { machine, .. }
        | ClientFrame::SubscribeStorageCleanup { machine, .. }
        | ClientFrame::RunStorageCleanup { machine, .. }
        | ClientFrame::RescanGlobalSkills {
            machine,
            thread_id: None,
            ..
        }
        | ClientFrame::RemoveGlobalSkill { machine, .. }
        | ClientFrame::PatchMcpServer { machine, .. }
        | ClientFrame::PatchProviderAccounts { machine, .. }
        | ClientFrame::RemoveMcpServer { machine, .. }
        | ClientFrame::UpsertMcpServer { machine, .. }
        | ClientFrame::ForgeProviders {
            machine,
            thread_id: None,
            ..
        }
        | ClientFrame::ForgeGithubApp { machine, .. }
        | ClientFrame::ComputerUsePermissions { machine, .. }
        | ClientFrame::ListComputerUseApps { machine, .. }
        | ClientFrame::RevokeComputerUseApp { machine, .. }
        | ClientFrame::ComputerUseInstallDriver { machine, .. }
        | ClientFrame::DeviceSettings { machine, .. }
        | ClientFrame::CloudAgent { machine, .. }
        | ClientFrame::FleetRouting { machine, .. }
        | ClientFrame::SubscribeMemory { machine, .. }
        | ClientFrame::MemoryListFiles { machine, .. }
        | ClientFrame::MemoryReadFile { machine, .. }
        | ClientFrame::MemoryWriteFile { machine, .. }
        | ClientFrame::MemorySearch { machine, .. }
        | ClientFrame::MemoryForget { machine, .. }
        | ClientFrame::MemorySyncNow { machine, .. }
        | ClientFrame::MemoryCompact { machine, .. }
        | ClientFrame::MemoryRebuildIndex { machine, .. }
        | ClientFrame::MemoryExternalSources { machine, .. }
        | ClientFrame::MemoryExternalSourceAdd { machine, .. }
        | ClientFrame::MemoryExternalSourceRefresh { machine, .. }
        | ClientFrame::MemoryExternalSourceRemove { machine, .. }
        | ClientFrame::MemoryDreamNow { machine, .. }
        | ClientFrame::MemoryCancelDream { machine, .. }
        | ClientFrame::MemoryDreamPending { machine, .. }
        | ClientFrame::MemoryDreamResolve { machine, .. }
        | ClientFrame::MemoryListHistoryRuns { machine, .. }
        | ClientFrame::MemoryRevertRun { machine, .. }
        | ClientFrame::MemoryRemoveFile { machine, .. }
        | ClientFrame::MemorySemanticAction { machine, .. }
        | ClientFrame::MemoryEffectivePrompt { machine, .. }
        | ClientFrame::ListBots { machine, .. }
        | ClientFrame::CreateBot { machine, .. }
        | ClientFrame::UpdateBot { machine, .. }
        | ClientFrame::BotChatTab { machine, .. }
        | ClientFrame::ArchiveBot { machine, .. }
        | ClientFrame::RestoreBot { machine, .. }
        | ClientFrame::DeleteBot { machine, .. }
        | ClientFrame::ResetBotMemory { machine, .. }
        | ClientFrame::SlackChannel { machine, .. }
        | ClientFrame::BotChannel { machine, .. }
        | ClientFrame::ListSecrets { machine, .. }
        | ClientFrame::CreateSecret { machine, .. }
        | ClientFrame::RotateSecret { machine, .. }
        | ClientFrame::RevokeSecret { machine, .. }
        | ClientFrame::SecretProviders { machine, .. }
        | ClientFrame::ListCodexThreads { machine, .. }
        | ClientFrame::ImportCodexThreads { machine, .. }
        | ClientFrame::ListScheduledTasks { machine, .. }
        | ClientFrame::CreateScheduledTask { machine, .. }
        | ClientFrame::UpdateScheduledTask { machine, .. }
        | ClientFrame::DeleteScheduledTask { machine, .. }
        | ClientFrame::RunScheduledTask { machine, .. }
        | ClientFrame::ListWebhookDeliveries { machine, .. }
        | ClientFrame::TestWebhookTask { machine, .. }
        | ClientFrame::TestGateScript { machine, .. }
        | ClientFrame::ReplayWebhookDelivery { machine, .. }
        | ClientFrame::CodexHooks {
            machine,
            request:
                goat2_contracts::CodexHooksRequest::List {
                    thread_id: None, ..
                }
                | goat2_contracts::CodexHooksRequest::Update {
                    thread_id: None, ..
                },
            ..
        } => {
            *machine = None;
            true
        }
        _ => false,
    }
}

/// True for the provider setup frames (install, cancel, sign-out) that only a peer advertising
/// [crate::peer::MESH_CAP_UI_REMOTE_PROVIDER_SETUP] accepts: older peers decode the allowlist
/// closed and would refuse the whole request.
pub fn is_provider_setup_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::ProviderInstallStart { .. }
            | ClientFrame::ProviderInstallCancel { .. }
            | ClientFrame::ProviderAuthLogout { .. }
    )
}

/// True for the Settings > Storage frames that only a peer advertising
/// [crate::peer::MESH_CAP_UI_REMOTE_STORAGE] accepts (older peers refuse them in the closed
/// allowlist, so they are answered `remote_outdated` before anything is sent).
pub fn is_storage_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::SubscribeStorageCleanup { .. } | ClientFrame::RunStorageCleanup { .. }
    )
}

/// True for the Settings > Skills & MCP frames that only a peer advertising
/// [crate::peer::MESH_CAP_UI_REMOTE_SKILLS_MCP] accepts (older peers decode the allowlist closed).
pub fn is_skills_mcp_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::RescanGlobalSkills { .. }
            | ClientFrame::RemoveGlobalSkill { .. }
            | ClientFrame::PatchMcpServer { .. }
            | ClientFrame::RemoveMcpServer { .. }
    )
}

/// True for `upsert_mcp_server`, which only a peer advertising
/// [crate::peer::MESH_CAP_UI_REMOTE_MCP_EDIT] accepts (older peers decode the allowlist closed).
pub fn is_mcp_edit_frame(frame: &ClientFrame) -> bool {
    matches!(frame, ClientFrame::UpsertMcpServer { .. })
}

/// True for `codex_hooks`, which only a peer advertising
/// [crate::peer::MESH_CAP_UI_REMOTE_CODEX_HOOKS] accepts.
pub fn is_codex_hooks_frame(frame: &ClientFrame) -> bool {
    matches!(frame, ClientFrame::CodexHooks { .. })
}

/// True for the Codex import frames, which only a peer advertising
/// [crate::peer::MESH_CAP_UI_REMOTE_CODEX_IMPORT] accepts. They read the person's conversations there
/// and add threads, so the target asks for ManageThreads.
pub fn is_codex_import_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::ListCodexThreads { .. } | ClientFrame::ImportCodexThreads { .. }
    )
}

/// True for the Routines frames, which only a peer advertising
/// [crate::peer::MESH_CAP_UI_REMOTE_ROUTINES] accepts (older peers decode the allowlist closed).
pub fn is_routines_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::ListScheduledTasks { .. }
            | ClientFrame::CreateScheduledTask { .. }
            | ClientFrame::UpdateScheduledTask { .. }
            | ClientFrame::DeleteScheduledTask { .. }
            | ClientFrame::RunScheduledTask { .. }
            | ClientFrame::ListWebhookDeliveries { .. }
            | ClientFrame::TestWebhookTask { .. }
            | ClientFrame::TestGateScript { .. }
            | ClientFrame::ReplayWebhookDelivery { .. }
    )
}

/// Why a routine frame may not cross to another computer, if it may not: a trigger other than a time needs that
/// computer's own webhook secret, app connection, MCP server or threads, so it is set up there (as the
/// `schedule.create` and `schedule.update` MCP paths refuse with `host`). Checked before relaying and again when a
/// peer admits the frame.
pub fn routine_trigger_refusal(frame: &ClientFrame) -> Option<&'static str> {
    use goat2_contracts::ScheduledTaskSchedule::{FixedTime, Interval};
    let schedule = match frame {
        ClientFrame::CreateScheduledTask { schedule, .. } => Some(schedule),
        ClientFrame::UpdateScheduledTask { schedule, .. } => schedule.as_ref(),
        _ => None,
    };
    schedule
        .is_some_and(|s| !matches!(s, Interval { .. } | FixedTime { .. }))
        .then_some("A webhook or event routine is set up on the computer that receives its events")
}

/// A change of the owner's remote live access needs a peer advertising
/// [goat2_contracts::LIVE_ACCESS_CAPABILITY]: an older one ignores the field and would answer ok
/// without changing or enforcing anything.
pub fn is_live_access_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::UpdateSettings {
            remote_live_access: Some(_),
            ..
        }
    )
}

/// Watch-policy writes require an explicit peer capability; older peers ignore the field.
pub fn is_watch_policy_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::UpdateSettings {
            pull_request_watch_policy: Some(_),
            ..
        }
    )
}

/// True for the Settings > Source Control frames that only a peer advertising
/// [crate::peer::MESH_CAP_UI_REMOTE_SOURCE_CONTROL] accepts (older peers decode the allowlist closed).
pub fn is_source_control_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::ForgeProviders { .. } | ClientFrame::ForgeGithubApp { .. }
    )
}

/// True for the Settings > Computer use read that only a peer advertising
/// [crate::peer::MESH_CAP_UI_REMOTE_COMPUTER_USE] accepts (older peers decode the allowlist closed).
pub fn is_computer_use_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::ComputerUsePermissions { .. }
            | ClientFrame::ListComputerUseApps { .. }
            | ClientFrame::RevokeComputerUseApp { .. }
            | ClientFrame::ComputerUseInstallDriver { .. }
    )
}

/// True for the Settings > Devices frame that only a peer advertising
/// [crate::peer::MESH_CAP_UI_REMOTE_DEVICES] accepts (older peers decode the allowlist closed).
pub fn is_devices_frame(frame: &ClientFrame) -> bool {
    matches!(frame, ClientFrame::DeviceSettings { .. })
}

/// True for the Pen 2 phone relay steps (a device's picture or input) that only a peer advertising
/// [crate::peer::MESH_CAP_UI_REMOTE_PHONE_RELAY] accepts.
pub fn is_phone_relay_frame(frame: &ClientFrame) -> bool {
    matches!(frame, ClientFrame::DeviceSettings { request, .. } if request.is_phone_relay())
}

/// True for a cloud agent step, which only a peer advertising [crate::peer::MESH_CAP_CLOUD_AGENTS] accepts (older peers
/// decode the allowlist closed).
pub fn is_cloud_agent_frame(frame: &ClientFrame) -> bool {
    matches!(frame, ClientFrame::CloudAgent { .. })
}

/// True for the Fleet > Routing frame that only a peer advertising
/// [crate::peer::MESH_CAP_UI_REMOTE_FLEET_ROUTING] accepts (older peers decode the allowlist closed).
pub fn is_fleet_routing_frame(frame: &ClientFrame) -> bool {
    matches!(frame, ClientFrame::FleetRouting { .. })
}

/// True for the Settings > Bots & Channels frames that only a peer advertising
/// [crate::peer::MESH_CAP_UI_REMOTE_BOTS] accepts (older peers decode the allowlist closed).
pub fn is_bots_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::ListBots { .. }
            | ClientFrame::CreateBot { .. }
            | ClientFrame::UpdateBot { .. }
            | ClientFrame::BotChatTab { .. }
            | ClientFrame::ArchiveBot { .. }
            | ClientFrame::RestoreBot { .. }
            | ClientFrame::DeleteBot { .. }
            | ClientFrame::ResetBotMemory { .. }
            | ClientFrame::SlackChannel { .. }
            | ClientFrame::BotChannel { .. }
    )
}

/// True for the frames that act on one of the target's threads (a thread's always-allowed apps)
/// or change what agents may control there (device support, agent device access, a physical
/// device's control), every Settings > Memory frame (the person's notes and history there), and
/// every Settings > Bots & Channels frame (its bots run agents there and its Slack channel drives
/// them): the target asks the same trust as starting a thread there.
pub fn needs_thread_control(frame: &ClientFrame) -> bool {
    match frame {
        ClientFrame::ListComputerUseApps { .. } | ClientFrame::RevokeComputerUseApp { .. } => true,
        // Installing a driver there lets its agents control desktop apps: the same trust.
        ClientFrame::ComputerUseInstallDriver { .. } => true,
        // A device's picture shows what is on its screen and its input drives it: the same trust
        // as starting a thread there, like a setup change.
        ClientFrame::DeviceSettings { request, .. } => {
            request.changes_setup() || request.is_phone_relay()
        }
        ClientFrame::FleetRouting { .. } => true,
        ClientFrame::SecretProviders { .. } => true,
        // A start runs an agent on an account there, and every answer names its accounts and repositories.
        ClientFrame::CloudAgent { .. } => true,
        _ => {
            is_memory_frame(frame)
                || is_bots_frame(frame)
                || is_secrets_frame(frame)
                || is_routines_frame(frame)
        }
    }
}

/// True for the Settings > Security & System > Secrets frames that only a peer advertising
/// [crate::peer::MESH_CAP_UI_REMOTE_SECRETS] accepts (older peers decode the allowlist closed). The
/// target's secrets reach its agents' runs: thread-control trust there.
pub fn is_secrets_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::ListSecrets { .. }
            | ClientFrame::CreateSecret { .. }
            | ClientFrame::RotateSecret { .. }
            | ClientFrame::RevokeSecret { .. }
    )
}

/// True for a paired phone's Hub bot model change relayed by a secondary (request id
/// [crate::peer::PHONE_BOT_MODEL_REQUEST_PREFIX]): only a peer advertising
/// [crate::peer::MESH_CAP_UI_PHONE_BOT_MODEL] verifies it, an older one would apply it as a plain write.
pub fn is_phone_bot_model_frame(frame: &ClientFrame) -> bool {
    matches!(frame, ClientFrame::UpdateBot { req_id, .. }
        if req_id.starts_with(crate::peer::PHONE_BOT_MODEL_REQUEST_PREFIX))
}

/// Extra capability required on top of remote bots for owner-checked or revocable writes.
pub fn hub_bot_capability(frame: &ClientFrame) -> Option<&'static str> {
    use crate::peer::*;
    match frame {
        ClientFrame::BotChatTab { .. } => Some(MESH_CAP_UI_BOT_CHAT_TABS),
        ClientFrame::ResetBotMemory { .. } => Some(MESH_CAP_UI_BOT_MEMORY_RESET),
        ClientFrame::BotChannel { .. } if is_mutating_settings_frame(frame) => {
            Some(MESH_CAP_UI_BOT_CHANNEL_WRITES)
        }
        _ if is_phone_bot_model_frame(frame) => Some(MESH_CAP_UI_PHONE_BOT_MODEL),
        _ => None,
    }
}

/// True for the Settings > Memory frames that only a peer advertising
/// [crate::peer::MESH_CAP_UI_REMOTE_MEMORY] accepts (older peers decode the allowlist closed).
/// The target's memory is the person's own notes and history: thread-control trust there.
pub fn is_memory_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::SubscribeMemory { .. }
            | ClientFrame::MemoryListFiles { .. }
            | ClientFrame::MemoryReadFile { .. }
            | ClientFrame::MemoryWriteFile { .. }
            | ClientFrame::MemorySearch { .. }
            | ClientFrame::MemoryForget { .. }
            | ClientFrame::MemorySyncNow { .. }
            | ClientFrame::MemoryCompact { .. }
            | ClientFrame::MemoryRebuildIndex { .. }
            | ClientFrame::MemoryExternalSources { .. }
            | ClientFrame::MemoryExternalSourceAdd { .. }
            | ClientFrame::MemoryExternalSourceRefresh { .. }
            | ClientFrame::MemoryExternalSourceRemove { .. }
            | ClientFrame::MemoryDreamNow { .. }
            | ClientFrame::MemoryCancelDream { .. }
            | ClientFrame::MemoryDreamPending { .. }
            | ClientFrame::MemoryDreamResolve { .. }
            | ClientFrame::MemoryListHistoryRuns { .. }
            | ClientFrame::MemoryRevertRun { .. }
            | ClientFrame::MemoryRemoveFile { .. }
            | ClientFrame::MemorySemanticAction { .. }
            | ClientFrame::MemoryEffectivePrompt { .. }
    )
}

/// True for settings or provider frames that mutate persisted state on the owning host
/// (transport drop mid-flight must report `unknown_outcome`, and the receiving peer must finish
/// its dedupe record even if the stream closes).
pub fn is_mutating_settings_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::UpdateSettings { .. }
            | ClientFrame::SetProviderInstance { .. }
            | ClientFrame::DeleteProviderInstance { .. }
            | ClientFrame::ProviderInstallStart { .. }
            | ClientFrame::ProviderInstallCancel { .. }
            | ClientFrame::ProviderAuthLogout { .. }
            | ClientFrame::RunStorageCleanup { .. }
            | ClientFrame::RemoveGlobalSkill { .. }
            | ClientFrame::PatchMcpServer { .. }
            | ClientFrame::RemoveMcpServer { .. }
            | ClientFrame::UpsertMcpServer { .. }
            | ClientFrame::RevokeComputerUseApp { .. }
            | ClientFrame::ComputerUseInstallDriver { .. }
            | ClientFrame::MemoryWriteFile { .. }
            | ClientFrame::MemoryForget { .. }
            | ClientFrame::MemorySyncNow { .. }
            | ClientFrame::MemoryCompact { .. }
            | ClientFrame::MemoryRebuildIndex { .. }
            | ClientFrame::MemoryExternalSourceAdd { .. }
            | ClientFrame::MemoryExternalSourceRefresh { .. }
            | ClientFrame::MemoryExternalSourceRemove { .. }
            | ClientFrame::MemoryDreamNow { .. }
            | ClientFrame::MemoryCancelDream { .. }
            | ClientFrame::MemoryDreamResolve { .. }
            | ClientFrame::MemoryRevertRun { .. }
            | ClientFrame::MemoryRemoveFile { .. }
            | ClientFrame::MemorySemanticAction { .. }
            | ClientFrame::CreateSecret { .. }
            | ClientFrame::RotateSecret { .. }
            | ClientFrame::RevokeSecret { .. }
            | ClientFrame::CreateBot { .. }
            | ClientFrame::UpdateBot { .. }
            | ClientFrame::BotChatTab { .. }
            | ClientFrame::ArchiveBot { .. }
            | ClientFrame::RestoreBot { .. }
            | ClientFrame::DeleteBot { .. }
            | ClientFrame::ResetBotMemory { .. }
    ) || (is_routines_frame(frame)
        && !matches!(
            frame,
            ClientFrame::ListScheduledTasks { .. } | ClientFrame::ListWebhookDeliveries { .. }
        ))
        || matches!(
            frame,
            ClientFrame::SlackChannel { request, .. }
                if !matches!(
                    request,
                    goat2_contracts::SlackChannelOp::GetSettings
                        | goat2_contracts::SlackChannelOp::ListChannels { .. }
                )
        )
        || matches!(
            frame,
            ClientFrame::BotChannel { request, .. }
                if !matches!(
                    request,
                    goat2_contracts::BotChannelOp::ListConnections { .. }
                        | goat2_contracts::BotChannelOp::GetConnection { .. }
                        | goat2_contracts::BotChannelOp::ListScopes { .. }
                        | goat2_contracts::BotChannelOp::ListSidecarSlots
                )
        )
        || matches!(
            frame,
            ClientFrame::DeviceSettings { request, .. } if request.changes_setup()
        )
        || matches!(
            frame,
            ClientFrame::CloudAgent { request, .. } if request.is_write()
        )
        || matches!(
            frame,
            ClientFrame::CodexHooks {
                request: goat2_contracts::CodexHooksRequest::Update { .. },
                ..
            }
        )
        || matches!(frame, ClientFrame::ImportCodexThreads { .. })
        || matches!(
            frame,
            ClientFrame::FleetRouting { request, .. } if request.changes_setup()
        )
        || matches!(
            frame,
            ClientFrame::SecretProviders { request, .. }
                if matches!(
                    request,
                    goat2_contracts::SecretProvidersRequest::Set { .. }
                        | goat2_contracts::SecretProvidersRequest::Remove { .. }
                )
        )
        || matches!(
            frame,
            ClientFrame::ForgeGithubApp { action, .. }
                if *action != goat2_contracts::ForgeGithubAppAction::Status
        )
}

/// Provider steps a person on another machine runs on this one
/// ([crate::peer::MESH_CAP_UI_REMOTE_PROVIDER_FLOWS], `PeerRpcBody::UiProviderFlow`): sign-in
/// (start, answer, cancel) and the ACP registry. Install, cancel and sign-out ride `UiSettings`
/// ([crate::peer::MESH_CAP_UI_REMOTE_PROVIDER_SETUP]). The owning machine runs each with its own CLI,
/// credential store and install folder.
const ALLOWED_PROVIDER_FLOW_TYPES: &[&str] = &[
    "provider_auth_start",
    "provider_auth_respond",
    "provider_auth_cancel",
    "accept_acp_registry_url_auth",
    "search_acp_registry",
    "prepare_acp_registry_agent",
    "list_acp_registry_sessions",
    // CLI update and removal, a pasted sign-in address and a registry binary uninstall run on the
    // owning machine too (they change it, as an install does).
    "update_provider",
    "provider_install_remove",
    "provider_auth_complete",
    "uninstall_acp_registry_managed_binary",
];

/// Closed deserializer for `PeerRpcBody::UiProviderFlow`: accepts only the provider step frames
/// and refuses any frame carrying `machine` (no two-hop forwarding). A refusal never quotes the
/// frame: `provider_auth_respond` carries what the person typed (an API key, terminal input).
pub fn deserialize_ui_provider_flow<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Box<ClientFrame>, D::Error> {
    use serde::Deserialize;
    use serde::de::Error;
    let value = Value::deserialize(d)?;
    let object = value
        .as_object()
        .ok_or_else(|| D::Error::custom("expected provider step frame"))?;
    let kind = object
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| D::Error::custom("missing provider step frame type"))?;
    if !ALLOWED_PROVIDER_FLOW_TYPES.contains(&kind) {
        return Err(D::Error::custom("unsupported provider step frame"));
    }
    if object.contains_key("machine") {
        return Err(D::Error::custom(
            "peer provider step frame must not carry machine",
        ));
    }
    let frame: ClientFrame = serde_json::from_value(value)
        .map_err(|_| D::Error::custom("invalid provider step frame"))?;
    if !is_provider_flow_frame(&frame) {
        return Err(D::Error::custom("unsupported provider step frame"));
    }
    Ok(Box::new(frame))
}

/// True for the provider step frames [deserialize_ui_provider_flow] accepts.
pub fn is_provider_flow_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::ProviderAuthStart { .. }
            | ClientFrame::ProviderAuthRespond { .. }
            | ClientFrame::ProviderAuthCancel { .. }
            | ClientFrame::ProviderAuthComplete { .. }
            | ClientFrame::UpdateProvider { .. }
            | ClientFrame::ProviderInstallRemove { .. }
            | ClientFrame::UninstallAcpRegistryManagedBinary { .. }
            | ClientFrame::AcceptAcpRegistryUrlAuth { .. }
            | ClientFrame::SearchAcpRegistry { .. }
            | ClientFrame::PrepareAcpRegistryAgent { .. }
            | ClientFrame::ListAcpRegistrySessions { .. }
    )
}

/// The target `machine` of a provider step frame, if present.
pub fn provider_flow_machine(frame: &ClientFrame) -> Option<&MachineRef> {
    match frame {
        ClientFrame::ProviderAuthStart { machine, .. }
        | ClientFrame::ProviderAuthRespond { machine, .. }
        | ClientFrame::ProviderAuthCancel { machine, .. }
        | ClientFrame::ProviderAuthComplete { machine, .. }
        | ClientFrame::UpdateProvider { machine, .. }
        | ClientFrame::ProviderInstallRemove { machine, .. }
        | ClientFrame::UninstallAcpRegistryManagedBinary { machine, .. }
        | ClientFrame::AcceptAcpRegistryUrlAuth { machine, .. }
        | ClientFrame::SearchAcpRegistry { machine, .. }
        | ClientFrame::PrepareAcpRegistryAgent { machine, .. }
        | ClientFrame::ListAcpRegistrySessions { machine, .. } => machine.as_ref(),
        _ => None,
    }
}

/// Clears `machine` on a provider step frame before it is sent to the owning peer. Returns
/// `false` for any other frame.
pub fn clear_provider_flow_machine(frame: &mut ClientFrame) -> bool {
    match frame {
        ClientFrame::ProviderAuthStart { machine, .. }
        | ClientFrame::ProviderAuthRespond { machine, .. }
        | ClientFrame::ProviderAuthCancel { machine, .. }
        | ClientFrame::ProviderAuthComplete { machine, .. }
        | ClientFrame::UpdateProvider { machine, .. }
        | ClientFrame::ProviderInstallRemove { machine, .. }
        | ClientFrame::UninstallAcpRegistryManagedBinary { machine, .. }
        | ClientFrame::AcceptAcpRegistryUrlAuth { machine, .. }
        | ClientFrame::SearchAcpRegistry { machine, .. }
        | ClientFrame::PrepareAcpRegistryAgent { machine, .. }
        | ClientFrame::ListAcpRegistrySessions { machine, .. } => {
            *machine = None;
            true
        }
        _ => false,
    }
}

/// The `clientRequestId` of a provider step frame, for the owner to scope it to the sending
/// machine.
pub fn provider_flow_request_id_mut(frame: &mut ClientFrame) -> Option<&mut String> {
    match frame {
        ClientFrame::ProviderAuthStart {
            client_request_id, ..
        }
        | ClientFrame::ProviderAuthRespond {
            client_request_id, ..
        }
        | ClientFrame::ProviderAuthCancel {
            client_request_id, ..
        }
        | ClientFrame::ProviderAuthComplete {
            client_request_id, ..
        }
        | ClientFrame::UpdateProvider {
            client_request_id, ..
        }
        | ClientFrame::ProviderInstallRemove {
            client_request_id, ..
        }
        | ClientFrame::UninstallAcpRegistryManagedBinary {
            client_request_id, ..
        }
        | ClientFrame::AcceptAcpRegistryUrlAuth {
            client_request_id, ..
        }
        | ClientFrame::SearchAcpRegistry {
            client_request_id, ..
        }
        | ClientFrame::PrepareAcpRegistryAgent {
            client_request_id, ..
        }
        | ClientFrame::ListAcpRegistrySessions {
            client_request_id, ..
        } => Some(client_request_id),
        _ => None,
    }
}

/// True for provider steps that change the owning machine (a sign-in, a prepared registry agent):
/// a transport drop mid-flight reports `unknown_outcome`, and the owning peer finishes the step
/// even if the stream closes. A registry search and a session listing only read.
pub fn is_mutating_provider_flow_frame(frame: &ClientFrame) -> bool {
    is_provider_flow_frame(frame)
        && !matches!(
            frame,
            ClientFrame::SearchAcpRegistry { .. } | ClientFrame::ListAcpRegistrySessions { .. }
        )
}

#[cfg(test)]
#[path = "remote_settings_tests.rs"]
mod tests;
