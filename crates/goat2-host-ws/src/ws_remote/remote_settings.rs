//! Host-side execution of authenticated peer `PeerRpcBody::UiSettings` frames
//! (`MESH_CAP_UI_REMOTE_SETTINGS`, `PeerCapability::ManageSettings`).
//!
//! Unary settings/provider reads (`subscribe_settings`, `subscribe_providers`), refreshes
//! (`refresh_providers`), and mutations (`update_settings`, `set_provider_instance`,
//! `delete_provider_instance`) travel over `/mesh/rpc` (`PeerRpcBody::UiSettings`).
//! Live subscriptions travel over `/mesh/panel_stream`. Never bounces two hops; never logs
//! or echoes provider `environment` or secret config values.

mod filter;
mod guards;
mod peer_ops;

use goat2_contracts::{ClientFrame, CommandError};
use goat2_host_core::core::Host;
use serde_json::{Value, json};

use crate::api::{Reason, WsHost, command_error};
pub(crate) use goat2_host_peer::remote_settings::{clear_settings_machine, settings_machine};

pub(super) use filter::PeerSecretFilter;
pub(super) use guards::{RUN_TEXT, filtered, filtered_cleanup_answer, storage_cleanup_snapshot};
pub(super) use peer_ops::run_filtered_codex_hooks;
pub(crate) use peer_ops::{
    boxed_command, execute_peer_patch_provider_accounts, execute_peer_patch_provider_instance,
    execute_peer_provider_flow_frame,
};

use guards::{
    refuse_hidden_bot_overwrite, refuse_hidden_memory_overwrite, refuse_hidden_routine_overwrite,
    restore_peer_hidden_mcp_values,
};
#[cfg(all(test, unix))]
use peer_ops::PEER_KEY_SALT_FILE;
use peer_ops::{filtered_value, peer_device_relay, run_filtered, scope_peer_request_id};
#[cfg(test)]
use {
    goat2_contracts::{HostSettings, McpServerConfig, ProviderCodeMode, ProviderInstanceId},
    peer_ops::{peer_key_salt, peer_scoped_provider_request_id, remote_sign_in_method},
};

/// Extracts the mutable `client_request_id` for peer settings frames whose write keys are scoped
/// per sending machine so another machine (or this host's own window) never replays or collides
/// with them.
fn peer_scoped_settings_request_id_mut(frame: &mut ClientFrame) -> Option<&mut String> {
    match frame {
        ClientFrame::UpsertMcpServer {
            client_request_id, ..
        }
        | ClientFrame::PatchMcpServer {
            client_request_id, ..
        }
        | ClientFrame::RemoveMcpServer {
            client_request_id, ..
        }
        | ClientFrame::RemoveGlobalSkill {
            client_request_id, ..
        }
        | ClientFrame::ForgeGithubApp {
            client_request_id, ..
        }
        | ClientFrame::ListComputerUseApps {
            client_request_id, ..
        }
        | ClientFrame::RevokeComputerUseApp {
            client_request_id, ..
        }
        | ClientFrame::ComputerUseInstallDriver {
            client_request_id, ..
        }
        | ClientFrame::DeviceSettings {
            client_request_id, ..
        }
        | ClientFrame::CloudAgent {
            client_request_id, ..
        }
        | ClientFrame::MemoryListFiles {
            client_request_id, ..
        }
        | ClientFrame::MemoryReadFile {
            client_request_id, ..
        }
        | ClientFrame::MemoryWriteFile {
            client_request_id, ..
        }
        | ClientFrame::MemorySearch {
            client_request_id, ..
        }
        | ClientFrame::MemoryForget {
            client_request_id, ..
        }
        | ClientFrame::MemorySyncNow {
            client_request_id, ..
        }
        | ClientFrame::MemoryCompact {
            client_request_id, ..
        }
        | ClientFrame::MemoryRebuildIndex {
            client_request_id, ..
        }
        | ClientFrame::MemoryExternalSources {
            client_request_id, ..
        }
        | ClientFrame::MemoryExternalSourceAdd {
            client_request_id, ..
        }
        | ClientFrame::MemoryExternalSourceRefresh {
            client_request_id, ..
        }
        | ClientFrame::MemoryExternalSourceRemove {
            client_request_id, ..
        }
        | ClientFrame::MemoryDreamNow {
            client_request_id, ..
        }
        | ClientFrame::MemoryCancelDream {
            client_request_id, ..
        }
        | ClientFrame::MemoryDreamPending {
            client_request_id, ..
        }
        | ClientFrame::MemoryDreamResolve {
            client_request_id, ..
        }
        | ClientFrame::MemoryListHistoryRuns {
            client_request_id, ..
        }
        | ClientFrame::MemoryRevertRun {
            client_request_id, ..
        }
        | ClientFrame::MemoryRemoveFile {
            client_request_id, ..
        }
        | ClientFrame::MemorySemanticAction {
            client_request_id, ..
        }
        | ClientFrame::MemoryEffectivePrompt {
            client_request_id, ..
        }
        | ClientFrame::ListBots {
            client_request_id, ..
        }
        | ClientFrame::CreateBot {
            client_request_id, ..
        }
        | ClientFrame::BotChatTab {
            client_request_id, ..
        }
        | ClientFrame::UpdateBot {
            client_request_id, ..
        }
        | ClientFrame::ArchiveBot {
            client_request_id, ..
        }
        | ClientFrame::RestoreBot {
            client_request_id, ..
        }
        | ClientFrame::DeleteBot {
            client_request_id, ..
        }
        | ClientFrame::ResetBotMemory {
            client_request_id, ..
        }
        | ClientFrame::SlackChannel {
            client_request_id, ..
        }
        | ClientFrame::BotChannel {
            client_request_id, ..
        }
        | ClientFrame::ListSecrets {
            client_request_id, ..
        }
        | ClientFrame::CreateSecret {
            client_request_id, ..
        }
        | ClientFrame::RotateSecret {
            client_request_id, ..
        }
        | ClientFrame::SetProviderInstance {
            client_request_id, ..
        }
        | ClientFrame::DeleteProviderInstance {
            client_request_id, ..
        }
        | ClientFrame::ProviderInstallStart {
            client_request_id, ..
        }
        | ClientFrame::ProviderInstallCancel {
            client_request_id, ..
        }
        | ClientFrame::ProviderAuthLogout {
            client_request_id, ..
        }
        | ClientFrame::CodexHooks {
            client_request_id, ..
        }
        | ClientFrame::ListCodexThreads {
            client_request_id, ..
        }
        | ClientFrame::ImportCodexThreads {
            client_request_id, ..
        }
        | ClientFrame::ListScheduledTasks {
            client_request_id, ..
        }
        | ClientFrame::CreateScheduledTask {
            client_request_id, ..
        }
        | ClientFrame::UpdateScheduledTask {
            client_request_id, ..
        }
        | ClientFrame::DeleteScheduledTask {
            client_request_id, ..
        }
        | ClientFrame::RunScheduledTask {
            client_request_id, ..
        }
        | ClientFrame::ListWebhookDeliveries {
            client_request_id, ..
        }
        | ClientFrame::TestWebhookTask {
            client_request_id, ..
        }
        | ClientFrame::TestGateScript {
            client_request_id, ..
        }
        | ClientFrame::ReplayWebhookDelivery {
            client_request_id, ..
        }
        | ClientFrame::SecretProviders {
            client_request_id, ..
        }
        | ClientFrame::RevokeSecret {
            client_request_id, ..
        } => Some(client_request_id),
        _ => None,
    }
}

/// Executes one authenticated peer `UiSettings` frame locally on this host.
/// `peer_node_id` is the Pen-proved sender; it scopes the request keys of the MCP and skills writes.
pub(crate) async fn execute_peer_settings_frame(
    host: &Host,
    mut frame: Box<ClientFrame>,
    peer_node_id: &str,
) -> Result<Value, CommandError> {
    if settings_machine(&frame).is_some() {
        return Err(command_error(
            Reason::InvalidRequest,
            "peer settings frame must not carry machine",
        ));
    }
    if !clear_settings_machine(&mut frame) {
        return Err(command_error(
            Reason::InvalidRequest,
            "unsupported remote settings frame",
        ));
    }
    // MCP server and global skill writes keep their request key per sending machine (as provider
    // steps do): another machine, or this machine's own window, never replays or collides with them.
    if let Some(client_request_id) = peer_scoped_settings_request_id_mut(&mut frame) {
        scope_peer_request_id(host, peer_node_id, client_request_id).map_err(|e| *e)?;
    }

    let filter = PeerSecretFilter::new(host);
    if let ClientFrame::UpsertMcpServer { name, server, .. } = &mut *frame {
        let stored = host
            .settings_store()
            .get()
            .mcp_servers
            .get(name.as_str())
            .cloned();
        restore_peer_hidden_mcp_values(&filter, stored.as_ref(), server)
            .map_err(|message| command_error(Reason::InvalidRequest, message))?;
    }
    // On the heap: each settings field would otherwise grow every future that awaits this one.
    let result: Result<Value, CommandError> = Box::pin(async {
        match *frame {
            ClientFrame::SubscribeSettings { .. } => {
                let mut settings = host.settings_store().get();
                filter.sanitize_settings(&mut settings);
                Ok(json!({
                    "settings": settings,
                    "externalMcpInjectionEnabled": true,
                }))
            }
            ClientFrame::SubscribeProviders { .. } => {
                // Answers inside the caller's 30 s peer RPC bound (#5517); the first list is out in 10 s.
                let Some(mut providers) = host
                    .providers_ready(crate::providers::REFRESH_ANSWER_WITHIN * 2)
                    .await
                else {
                    return Err(goat2_contracts::CommandError {
                        code: goat2_contracts::AgentSurfaceErrorCode::Unavailable,
                        reason: "providers_unavailable".into(),
                        message: goat2_host_ports::mcp::remote_dispatch::format_providers_loading_message(
                            "Provider checks are still running; call again in a minute.",
                            &host.provider_registry().pending_instances(),
                        ),
                        retryable: true,
                        details: None,
                    });
                };
                filter.sanitize_providers(&mut providers);
                Ok(json!({
                    "providers": providers,
                    "providerHandoff": WsHost::provider_handoff(host),
                    "addableDrivers": filter.addable_drivers(),
                }))
            }
            ClientFrame::RefreshProviders { .. } => {
                let value = boxed_command(host, *frame).await?;
                let mut providers = host.provider_registry().current().unwrap_or_default();
                filter.sanitize_providers(&mut providers);
                let mut value_json = serde_json::to_value(value)
                    .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
                crate::control::redact_host_value(host, &mut value_json);
                Ok(json!({
                    "providers": providers,
                    "providerHandoff": WsHost::provider_handoff(host),
                    "addableDrivers": filter.addable_drivers(),
                    "value": value_json,
                }))
            }
            // A linked machine proves which machine it is, and nothing about who sends from there. An agent that runs
            // without a fence on it could turn this machine's fence off, so the person does it here or on a phone.
            ClientFrame::UpdateSettings {
                vault_fence_enabled: Some(_),
                ..
            } => Err(command_error(
                Reason::NotAllowed,
                "the Vault fence can only be turned on or off in GOAT on that computer or on a phone paired with it",
            )),
            // The same for the check that keeps Google Workspace data from AI accounts in full access.
            ClientFrame::UpdateSettings {
                enforce_workspace_transfer_in_full_access: Some(_),
                ..
            } => Err(command_error(
                Reason::NotAllowed,
                "whether full access checks Google Workspace data can only be changed in GOAT on that computer",
            )),
            ClientFrame::UpdateSettings { .. }
            | ClientFrame::SetProviderInstance { .. }
            | ClientFrame::DeleteProviderInstance { .. } => {
                let value = boxed_command(host, *frame).await?;
                let mut value_json = serde_json::to_value(value)
                    .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
                crate::control::redact_host_value(host, &mut value_json);
                Ok(value_json)
            }
            // Provider setup runs on this machine as the person's own command (same request-id
            // dedupe as a local one); its progress reaches them through the providers feed
            // (`install`, `authFlow`), which is sanitized like every provider snapshot.
            ClientFrame::ProviderInstallStart { .. }
            | ClientFrame::ProviderInstallCancel { .. }
            | ClientFrame::ProviderAuthLogout { .. } => run_filtered(host, &filter, *frame).await,
            // A cleanup run on this machine, as the person's own command: the same request-key
            // dedupe and one-run-at-a-time join as a local Delete now. Its run and report cross
            // only with their protocol fields unchanged by the filter.
            ClientFrame::RunStorageCleanup { .. } => {
                Box::pin(super::remote_storage::peer_run_storage_cleanup(host, &filter, *frame))
                    .await
            }
            ClientFrame::SubscribeStorageCleanup { .. } => match storage_cleanup_snapshot(host, &filter) {
                Some(Some(snapshot)) => Ok(snapshot),
                Some(None) => Err(command_error(
                    Reason::Internal,
                    "this machine's cleanup feed could not be sent without changing it; check Settings > Storage on this machine",
                )),
                None => Err(command_error(
                    Reason::NotAvailable,
                    "storage cleanup is not available on this host yet",
                )),
            },
            // Settings > Skills & MCP (MESH_CAP_UI_REMOTE_SKILLS_MCP) as the person's own commands on
            // this machine: its own global skills only (no thread or folder of the sender).
            ClientFrame::RescanGlobalSkills {
                req_id,
                client_request_id,
                include_built_in,
                ..
            } => {
                let own = ClientFrame::RescanGlobalSkills {
                    req_id,
                    client_request_id,
                    thread_id: None,
                    machine: None,
                    cwd: None,
                    include_built_in,
                };
                run_filtered(host, &filter, own).await
            }
            // Settings > Providers > Codex hooks (MESH_CAP_UI_REMOTE_CODEX_HOOKS): this machine's
            // global/provider-level hooks only (cwd and threadId are unconditionally stripped).
            ClientFrame::CodexHooks { request, .. } => {
                let own_request = match request {
                    goat2_contracts::CodexHooksRequest::List {
                        instance_id,
                        force_refresh,
                        ..
                    } => goat2_contracts::CodexHooksRequest::List {
                        instance_id,
                        cwd: None,
                        thread_id: None,
                        force_refresh,
                    },
                    goat2_contracts::CodexHooksRequest::Update {
                        instance_id,
                        updates,
                        ..
                    } => goat2_contracts::CodexHooksRequest::Update {
                        instance_id,
                        cwd: None,
                        thread_id: None,
                        updates,
                    },
                };
                run_filtered_codex_hooks(host, own_request).await
            }
            // Import from Codex (MESH_CAP_UI_REMOTE_CODEX_IMPORT): this machine reads its own Codex home.
            own @ (ClientFrame::ListCodexThreads { .. }
            | ClientFrame::ImportCodexThreads { .. }) => run_filtered(host, &filter, own).await,
            // Routines (MESH_CAP_UI_REMOTE_ROUTINES): this computer's scheduled tasks as the person's own commands.
            own if goat2_host_peer::remote_settings::is_routines_frame(&own) => {
                if let Some(refusal) = goat2_host_peer::remote_settings::routine_trigger_refusal(&own)
                {
                    return Err(command_error(Reason::InvalidRequest, refusal));
                }
                refuse_hidden_routine_overwrite(host, &filter, &own).map_err(|e| *e)?;
                let mut value = boxed_command(host, own).await?;
                goat2_host_ports::scheduled_tasks::edit::strip_webhook_addresses(&mut value);
                filtered_value(&filter, &value).map_err(|e| *e)
            }
            // On/off, dropped keys and removal of an MCP server: no command, argument, URL or secret
            // text in either direction (the answer is empty; the settings feed shows the result,
            // sanitized). Deduped by request key like any command here.
            own @ (ClientFrame::RemoveGlobalSkill { .. }
            | ClientFrame::PatchMcpServer { .. }
            | ClientFrame::RemoveMcpServer { .. }) => run_filtered(host, &filter, own).await,
            // Settings > Source Control (MESH_CAP_UI_REMOTE_SOURCE_CONTROL): this machine's own git and
            // forge CLIs (no thread or folder of the sender), and its GitHub App device sign-in. The
            // token stays here; the answer carries only states, accounts and the user code and
            // verification URL GitHub shows a person, every string through the filter.
            ClientFrame::ForgeProviders {
                req_id,
                client_request_id,
                ..
            } => {
                let own = ClientFrame::ForgeProviders {
                    req_id,
                    client_request_id,
                    cwd: None,
                    thread_id: None,
                    machine: None,
                };
                run_filtered(host, &filter, own).await
            }
            own @ ClientFrame::ForgeGithubApp { .. } => run_filtered(host, &filter, own).await,
            // Settings > Computer use (MESH_CAP_UI_REMOTE_COMPUTER_USE): this machine's own permissions,
            // helper and readiness, every string through the filter. Granting them stays at its screen.
            own @ (ClientFrame::ComputerUsePermissions { .. }
            | ClientFrame::ListComputerUseApps { .. }
            | ClientFrame::RevokeComputerUseApp { .. }
            // Install driver there: the target installs its own pinned, verified driver.
            | ClientFrame::ComputerUseInstallDriver { .. }) => run_filtered(host, &filter, own).await,
            // Cloud agents (MESH_CAP_CLOUD_AGENTS): this machine's accounts and sessions.
            own @ ClientFrame::CloudAgent { .. } => run_filtered(host, &filter, own).await,
            // Settings > Devices and the phone relay: every string passes the filter except a phone
            // picture, which is pixels the device service decoded and re-encoded as a bare JPEG
            // (`phone_relay::reencode_frame`), not text.
            own @ ClientFrame::DeviceSettings { .. } => {
                // Remote live access (devices): a picture needs view, an input control. The ticket
                // rides the command's task so the device service checks it again right before it acts.
                let need = match &own {
                    ClientFrame::DeviceSettings { request, .. } => match request {
                        goat2_contracts::DeviceSettingsRequest::PhoneFrame { .. } => {
                            Some(goat2_contracts::LiveAccessMode::View)
                        }
                        goat2_contracts::DeviceSettingsRequest::PhoneInput { .. } => {
                            Some(goat2_contracts::LiveAccessMode::Control)
                        }
                        _ => None,
                    },
                    _ => None,
                };
                let Some(need) = need else {
                    return run_filtered(host, &filter, own).await;
                };
                let ticket = host
                    .settings_store()
                    .live_access()
                    .admit(goat2_contracts::LiveAccessSurface::Devices, need)
                    .map_err(goat2_host_core::core::commands::live_access_error)?;
                goat2_host_kit::live_access::REMOTE_LIVE_TICKET
                    .scope(ticket, peer_device_relay(host, &filter, own))
                    .await
            }
            // Fleet > Routing's Remote MCP Connect (MESH_CAP_UI_REMOTE_FLEET_ROUTING): every string of the
            // answer passes the filter except a new client token, which goes to the person once.
            ClientFrame::FleetRouting { request, .. } => {
                let mut value = goat2_host_ports::control::fleet_routing::apply_fleet_routing(
                    host,
                    host.settings_store(),
                    request,
                )
                .await?;
                let token = value.get_mut("token").map(Value::take);
                filter.redact_host_and_value(&mut value);
                if let (Some(token), Some(fields)) = (token, value.as_object_mut()) {
                    fields.insert("token".into(), token);
                }
                Ok(json!({ "fleetRouting": value }))
            }
            // Settings > Memory (MESH_CAP_UI_REMOTE_MEMORY): this machine's memory status as one
            // filtered snapshot (the asking host reads it again), and its memory commands.
            ClientFrame::SubscribeMemory { .. } => {
                let status = host.secrets_state().memory().watch_status().borrow().clone();
                let mut value = serde_json::to_value(status)
                    .map_err(|e| command_error(Reason::Internal, e.to_string()))?;
                filter.redact_host_and_value(&mut value);
                Ok(json!({ "status": value }))
            }
            own @ ClientFrame::MemoryWriteFile { .. } => {
                refuse_hidden_memory_overwrite(host, &filter, &own).await?;
                run_filtered(host, &filter, own).await
            }
            own @ (ClientFrame::MemoryListFiles { .. }
            | ClientFrame::MemoryReadFile { .. }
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
            | ClientFrame::MemoryEffectivePrompt { .. }) => run_filtered(host, &filter, own).await,
            // Settings > Security & System > Secrets (MESH_CAP_UI_REMOTE_SECRETS): this machine's vault as
            // the person's own commands. A value typed at home is stored here only; every reply is metadata
            // (never the value), and every string of it passes the filter.
            own @ (ClientFrame::ListSecrets { .. }
            | ClientFrame::CreateSecret { .. }
            | ClientFrame::RotateSecret { .. }
            | ClientFrame::RevokeSecret { .. }
            | ClientFrame::SecretProviders { .. }) => run_filtered(host, &filter, own).await,
            // Settings > Bots & Channels (MESH_CAP_UI_REMOTE_BOTS): this machine's bots and its Slack
            // channel as the person's own commands. Slack tokens typed at home are stored here only
            // (write-only: the settings reply carries no token); every string of a reply is filtered.
            own @ (ClientFrame::BotChatTab { .. } | ClientFrame::ResetBotMemory { .. }) => {
                crate::ws::remote_settings::hub_bot::serve(host, peer_node_id, own, |frame| {
                    run_filtered(host, &filter, frame)
                })
                .await
            }
            own @ ClientFrame::UpdateBot { .. } => {
                use crate::ws::phone::roster;
                let relayed = match &own {
                    ClientFrame::UpdateBot { req_id, .. } => req_id
                        .strip_prefix(goat2_host_peer::peer::PHONE_BOT_MODEL_REQUEST_PREFIX)
                        .map(str::to_owned),
                    _ => None,
                };
                if let Some(proof) = relayed {
                    roster::serve_model(host, peer_node_id, &proof, own, |frame| {
                        run_filtered(host, &filter, frame)
                    })
                    .await
                } else if let Some(error) = roster::stray_expected_owner(&own) {
                    Err(error)
                } else {
                    refuse_hidden_bot_overwrite(host, &filter, &own).map_err(|e| *e)?;
                    run_filtered(host, &filter, own).await
                }
            }
            own @ ClientFrame::ListBots { .. } => {
                use crate::ws::phone::roster;
                if let ClientFrame::ListBots { req_id, .. } = &own
                    && let Some(proof) = req_id.strip_prefix(roster::REQUEST_PREFIX).map(str::to_owned)
                {
                    roster::serve(host, peer_node_id, &proof, run_filtered(host, &filter, own)).await
                } else {
                    run_filtered(host, &filter, own).await
                }
            }
            own @ (ClientFrame::CreateBot { .. }
            | ClientFrame::ArchiveBot { .. }
            | ClientFrame::RestoreBot { .. }
            | ClientFrame::DeleteBot { .. }
            | ClientFrame::SlackChannel { .. }) => run_filtered(host, &filter, own).await,
            own @ ClientFrame::BotChannel { .. } => {
                if !host.bot_channels_enabled() {
                    return Err(goat2_host_core::core::commands::bot_channels_disabled_error());
                }
                // A relayed sidecar bearer token is refused even if the sender did not check.
                if let Some(refusal) = goat2_host_peer::remote_settings::credential_refusal(&own) {
                    return Err(command_error(Reason::InvalidRequest, refusal));
                }
                run_filtered(host, &filter, own).await
            }
            // Add or change an MCP server (MESH_CAP_UI_REMOTE_MCP_EDIT): the person's command,
            // arguments, URL and secret values go into this machine's own store; the answer shows the
            // saved server as another machine sees it (secrets only as set or not set, strings redacted).
            own @ ClientFrame::UpsertMcpServer { .. } => {
                let mut value = boxed_command(host, own).await?;
                value.mcp_server = value
                    .mcp_server
                    .take()
                    .map(|cfg| Box::new(filter.sanitize_mcp_config(*cfg)));
                filtered_value(&filter, &value).map_err(|e| *e)
            }
            _ => Err(command_error(
                Reason::InvalidRequest,
                "unsupported remote settings frame",
            )),
        }
    })
    .await;
    result.map_err(|err| filter.redact_error(err))
}

#[cfg(test)]
#[path = "remote_settings_tests.rs"]
mod tests;

#[cfg(test)]
mod skill_redaction_tests {
    use super::*;
    use goat2_contracts::ServerProviderSkill;

    /// What a folder, plugin or manifest is called can hold a secret of this host as well as its text.
    #[tokio::test]
    async fn a_skill_reaches_another_machine_without_a_secret_in_its_harness_or_plugin_names() {
        const LONG: &str = "skillOwnerSecret-998877665544";
        const SHORT: &str = "q9z2";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let opts = goat2_host_core::core::HostOptions::new(
            path.clone(),
            1,
            "ui-token".into(),
            path.to_string_lossy().into_owned(),
        );
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let store = std::sync::Arc::new(store);
        let host = Host::open_with_factories(opts, store, Default::default(), stall).unwrap();
        let filter = PeerSecretFilter {
            host: &host,
            long_secrets: vec![LONG.into()],
            short_secrets: vec![SHORT.into()],
        };
        let skill = |harness: &str, others: [&str; 2], plugin: &str, aliases: [&str; 2]| {
            serde_json::from_value::<ServerProviderSkill>(json!({
                "name": "lint", "path": "/skills/lint", "enabled": true, "source": "agents",
                "harnessId": harness, "alsoIn": ["codex"], "alsoInHarnesses": others,
                "pluginName": plugin, "aliases": aliases,
            }))
            .unwrap()
        };
        let tainted = format!("tools-{LONG}");
        let clean = skill("grok", ["pi", "codex"], "tools", ["tools:lint", "lint2"]);
        let mut skills = vec![
            clean.clone(),
            skill(
                LONG,
                ["pi", SHORT],
                &tainted,
                [&format!("{tainted}:lint"), "lint2"],
            ),
            skill(SHORT, [LONG, SHORT], SHORT, [LONG, SHORT]),
        ];
        filter.sanitize_skills(&mut skills);
        let sent = serde_json::to_string(&skills).unwrap();
        assert!(!sent.contains(LONG) && !sent.contains(SHORT), "{sent}");
        assert_eq!(skills[0], clean, "nothing else changes");
        // An identifier with a hole in it names nothing, so it is left out.
        assert_eq!(skills[1].harness_id, None);
        assert_eq!(skills[1].also_in_harnesses, Some(vec!["pi".to_owned()]));
        assert_eq!(skills[1].aliases, Some(vec!["lint2".to_owned()]));
        assert_eq!(skills[2].also_in_harnesses, None);
        assert_eq!(skills[2].aliases, None);
        host.shutdown().await;
    }
}
