//! Sending-host UI socket bridge for machine-scoped settings and provider frames
//! (`MESH_CAP_UI_REMOTE_SETTINGS`, `PeerRpcBody::UiSettings`, and `/mesh/panel_stream`).
//!
//! When the UI connection holds one or more active remote `subscribe_providers` streams for a
//! target machine, `refresh_providers` travels on those exact `/mesh/panel_stream` WebSocket(s)
//! so the peer's post-refresh `providers` flush and `command_result` arrive on a single FIFO
//! stream (never racing an older in-flight stream snapshot). When no remote `subscribe_providers`
//! stream is open for the target machine, `refresh_providers` falls back to `/mesh/rpc`.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    AgentSurfaceErrorCode, ClientFrame, CommandError, CommandValue, HostFrame, MachineRef,
    ServerProviderEntry,
};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

use goat2_host_peer::remote_settings::{
    is_provider_flow_frame, provider_flow_machine, settings_machine,
};

use crate::api::{Reason, command_error};
use crate::mcp::remote_dispatch::PeerDialer;
use crate::remote_links::{HelloCheck, read_hello, ws_config};
use crate::ws::peer::{
    MESH_CAP_UI_REMOTE_SETTINGS, PEER_CARDS_PATH, PEER_PANEL_STREAM_PATH, PeerIo,
};
use crate::ws::{Sub, Tx, WsHost, error, send};

#[cfg(test)]
mod create_bot_hub_tests;
pub(crate) mod hub_bot;
mod stream;
use self::stream::{StreamKind, forward_settings_stream};

/// Maximum concurrent remote settings/provider subscriptions allowed per UI WebSocket connection.
pub(crate) const MAX_REMOTE_SETTINGS_SUBS: usize = 16;

/// Maximum concurrent in-flight `refresh_providers` calls tracked on one remote providers stream.
const MAX_PENDING_STREAM_REFRESHES: usize = 16;

/// Upper bound waiting for a peer `/mesh/panel_stream` `refresh_providers` response.
const REMOTE_REFRESH_TIMEOUT: Duration = Duration::from_secs(60);

/// Maximum fixed-point barrier rounds before failing closed under pathological subscribe churn.
const MAX_REFRESH_BARRIER_ROUNDS: usize = 32;

static NEXT_REFRESH_REQ_ID: AtomicU64 = AtomicU64::new(1);

type RefreshOutcome = Result<CommandValue, Box<CommandError>>;
type PendingRefreshes = HashMap<String, (oneshot::Sender<RefreshOutcome>, u64)>;

struct StreamRefreshReq {
    req_id: String,
    frame: ClientFrame,
    reply: oneshot::Sender<RefreshOutcome>,
}

#[derive(Clone)]
struct ProviderSubEntry {
    generation: u64,
    node_id: String,
    refresh_tx: mpsc::UnboundedSender<StreamRefreshReq>,
}

type ActiveSubs = Arc<Mutex<HashMap<String, u64>>>;
type RemoteProvidersSubs = Arc<Mutex<HashMap<String, ProviderSubEntry>>>;

/// Per-UI-connection remote settings/provider subscription registry.
#[derive(Default)]
pub(crate) struct RemoteSettingsConn {
    next_generation: u64,
    active_subs: ActiveSubs,
    providers_subs: RemoteProvidersSubs,
    /// This connection's remote cleanup runs and feeds (wake-ups, runs waiting for their end).
    storage: Arc<super::remote_storage::RemoteStorageShared>,
}

impl RemoteSettingsConn {
    pub(crate) fn unsubscribe(&mut self, sub_id: &str) {
        self.active_subs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(sub_id);
        self.providers_subs
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(sub_id);
    }

    fn reserve_slot(&mut self, sub_id: &str) -> Option<u64> {
        let mut active = self.active_subs.lock().unwrap_or_else(|p| p.into_inner());
        if !active.contains_key(sub_id) && active.len() >= MAX_REMOTE_SETTINGS_SUBS {
            return None;
        }
        self.next_generation = self.next_generation.wrapping_add(1);
        let generation = self.next_generation;
        active.insert(sub_id.to_owned(), generation);
        Some(generation)
    }
}

/// Ensures a terminated or aborted stream task removes ONLY its own generation from the UI
/// connection's registries (never clobbering a replacement subscription with the same `sub_id`).
struct SubCleanupGuard {
    sub_id: String,
    generation: u64,
    active_subs: ActiveSubs,
    providers_subs: RemoteProvidersSubs,
}

impl Drop for SubCleanupGuard {
    fn drop(&mut self) {
        let mut active = self.active_subs.lock().unwrap_or_else(|p| p.into_inner());
        if active.get(&self.sub_id).copied() == Some(self.generation) {
            active.remove(&self.sub_id);
        }
        drop(active);
        let mut providers = self
            .providers_subs
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if providers.get(&self.sub_id).map(|e| e.generation) == Some(self.generation) {
            providers.remove(&self.sub_id);
        }
    }
}

fn machine_label(machine: &MachineRef) -> &str {
    let name = machine.name.trim();
    if name.is_empty() {
        &machine.node_id
    } else {
        name
    }
}

fn remote_unreachable_error(machine: &MachineRef) -> CommandError {
    CommandError {
        code: AgentSurfaceErrorCode::Unavailable,
        reason: "remote_unreachable".to_owned(),
        message: format!("{} is offline or unreachable", machine_label(machine)),
        retryable: true,
        details: None,
    }
}

fn remote_outdated_error(machine: &MachineRef) -> CommandError {
    CommandError {
        code: AgentSurfaceErrorCode::FailedPrecondition,
        reason: "remote_outdated".to_owned(),
        message: format!(
            "{} runs an older GOAT 2; update it to change its settings",
            machine_label(machine)
        ),
        retryable: false,
        details: None,
    }
}

fn invalid_settings_reply_error(machine: &MachineRef) -> CommandError {
    command_error(
        Reason::Internal,
        format!(
            "{} returned an invalid settings response",
            machine_label(machine)
        ),
    )
}

fn clear_reused_local_sub(conn: &mut RemoteSettingsConn, frame: &ClientFrame) {
    if let ClientFrame::SubscribeProviders { sub_id, .. }
    | ClientFrame::SubscribeSettings { sub_id, .. }
    | ClientFrame::SubscribeStorageCleanup { sub_id, .. } = frame
    {
        conn.unsubscribe(sub_id);
    }
}

/// Fast inline check so non-settings frames in `ws::connection` skip `handle_ui_frame` stack setup.
pub(in crate::ws) fn is_settings_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::Unsubscribe { .. }
            | ClientFrame::SubscribeSettings { .. }
            | ClientFrame::SubscribeProviders { .. }
            | ClientFrame::UpdateSettings { .. }
            | ClientFrame::SetProviderInstance { .. }
            | ClientFrame::DeleteProviderInstance { .. }
            | ClientFrame::RefreshProviders { .. }
            | ClientFrame::ProviderInstallStart { .. }
            | ClientFrame::ProviderInstallCancel { .. }
            | ClientFrame::ProviderAuthLogout { .. }
            | ClientFrame::SubscribeStorageCleanup { .. }
            | ClientFrame::RunStorageCleanup { .. }
            | ClientFrame::RescanGlobalSkills {
                thread_id: None,
                ..
            }
            | ClientFrame::RemoveGlobalSkill { .. }
            | ClientFrame::PatchMcpServer { .. }
            | ClientFrame::PatchProviderAccounts { .. }
            | ClientFrame::RemoveMcpServer { .. }
            | ClientFrame::UpsertMcpServer { .. }
            | ClientFrame::ForgeProviders {
                thread_id: None,
                ..
            }
            | ClientFrame::ForgeGithubApp { .. }
            | ClientFrame::ComputerUsePermissions { .. }
            | ClientFrame::ListComputerUseApps { .. }
            | ClientFrame::RevokeComputerUseApp { .. }
            | ClientFrame::ComputerUseInstallDriver { .. }
            | ClientFrame::DeviceSettings { .. }
            | ClientFrame::CloudAgent { .. }
            | ClientFrame::FleetRouting { .. }
            | ClientFrame::SubscribeMemory { .. }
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
            | ClientFrame::ListSecrets { .. }
            | ClientFrame::CreateSecret { .. }
            | ClientFrame::RotateSecret { .. }
            | ClientFrame::RevokeSecret { .. }
            | ClientFrame::SecretProviders { .. }
            | ClientFrame::ListBots { .. }
            | ClientFrame::CreateBot { .. }
            | ClientFrame::UpdateBot { .. }
            | ClientFrame::BotChatTab { .. }
            | ClientFrame::ArchiveBot { .. }
            | ClientFrame::RestoreBot { .. }
            | ClientFrame::DeleteBot { .. }
            | ClientFrame::ResetBotMemory { .. }
            | ClientFrame::SlackChannel { .. }
            | ClientFrame::BotChannel { .. }
            | ClientFrame::ListCodexThreads { .. }
            | ClientFrame::ImportCodexThreads { .. }
            | ClientFrame::ListScheduledTasks { .. }
            | ClientFrame::CreateScheduledTask { .. }
            | ClientFrame::UpdateScheduledTask { .. }
            | ClientFrame::DeleteScheduledTask { .. }
            | ClientFrame::RunScheduledTask { .. }
            | ClientFrame::ListWebhookDeliveries { .. }
            | ClientFrame::TestWebhookTask { .. }
            | ClientFrame::TestGateScript { .. }
            | ClientFrame::ReplayWebhookDelivery { .. }
            | ClientFrame::CodexHooks {
                request: goat2_contracts::CodexHooksRequest::List {
                    thread_id: None,
                    ..
                } | goat2_contracts::CodexHooksRequest::Update {
                    thread_id: None,
                    ..
                },
                ..
            }
    ) || is_provider_flow_frame(frame)
}

/// The answer to a frame that may not turn the Vault fence on or off from this connection. The fence protects the
/// person's secrets from agents, so only a sender that is certainly the person's may change it: the window of this
/// computer or a paired phone. A browser behind a proxy may be anyone who holds the token. A change for another machine
/// is refused before it is sent, because an older build there would ignore the field and answer ok.
pub(in crate::ws) fn vault_fence_refusal(
    frame: &ClientFrame,
    host: &dyn WsHost,
    own_device: bool,
) -> Option<HostFrame> {
    let ClientFrame::UpdateSettings {
        req_id,
        machine,
        vault_fence_enabled: Some(turns_on),
        ..
    } = frame
    else {
        return None;
    };
    let message = if crate::ws::remote_thread::is_remote(host, machine.as_ref()) {
        "the Vault fence can only be turned on or off in GOAT on that computer or on a phone paired with it"
    } else if !own_device {
        "the Vault fence can only be turned on or off in GOAT on this computer or on your own phone"
    } else if *turns_on && !goat2_host_projects::vault_fence::is_offered() {
        // Saved now, it would come on with an update that nobody connects with it.
        "this version of GOAT cannot put agents behind the Vault fence on this computer"
    } else {
        return None;
    };
    let error = command_error(Reason::NotAllowed, message);
    Some(HostFrame::command_err(req_id.clone(), error))
}

/// Whether a command from the person's own device carries the mark that says so. Only those do whose answer depends on it.
/// Others can run code that an agent wrote in the same task, such as the tool call of an app view, which must not have it.
pub(in crate::ws) fn needs_own_device(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::SetProviderInstance { .. }
            | ClientFrame::DeleteProviderInstance { .. }
            | ClientFrame::ProviderInstallStart { .. }
            | ClientFrame::UpdateProvider { .. }
            | ClientFrame::ImportFromDev { .. }
    )
}

/// Ready remote Fleet Hub owner for auto-forwarding an unaddressed local UI `CreateBot` (#6827).
fn remote_hub_for_create_bot(host: &dyn WsHost) -> Option<MachineRef> {
    let status = host.host_status()?;
    let owner = status.pool_owner?;
    let (owner, _) = crate::ws::phone::roster::remote_owner(host, &owner.node_id)?;
    let name = host
        .fleet()
        .and_then(Result::ok)
        .and_then(|snapshot| {
            snapshot
                .machines
                .into_iter()
                .find(|m| m.status.machine.node_id == owner.node_id)
                .map(|m| m.status.machine.name)
        })
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| owner.node_id.clone());
    Some(MachineRef {
        node_id: owner.node_id,
        name,
    })
}

/// Intercepts remote-addressed settings and provider frames on the UI socket.
/// Returns `None` if handled, or `Some(frame)` for local processing.
#[inline(never)]
#[allow(clippy::too_many_arguments)] // reason: UI frame dispatcher threads connection/subscription state and relay context without allocating a wrapper struct per frame
pub(in crate::ws) fn handle_ui_frame(
    frame: ClientFrame,
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    conn: &mut RemoteSettingsConn,
    subs: &mut HashMap<String, Sub>,
    conn_id: u64,
    local_ui: bool,
    oauth_relay: &Arc<crate::provider_oauth_relay::ProviderOAuthRelay>,
) -> Option<ClientFrame> {
    if let ClientFrame::Unsubscribe { ref sub_id } = frame {
        conn.unsubscribe(sub_id);
        return Some(frame);
    }
    if let ClientFrame::ResetBotMemory {
        machine: None,
        expected_pool_owner: Some(_),
        req_id,
        ..
    } = &frame
    {
        // A confirmation for the Hub cannot turn into a local reset by losing its target.
        send(
            &tx.unbounded(),
            HostFrame::command_err(req_id.clone(), hub_bot::denied()),
        );
        return None;
    }
    let Some(machine) = settings_machine(&frame)
        .or_else(|| provider_flow_machine(&frame))
        .cloned()
        .or_else(|| {
            (local_ui && matches!(frame, ClientFrame::CreateBot { machine: None, .. }))
                .then(|| remote_hub_for_create_bot(&**host))
                .flatten()
        })
    else {
        clear_reused_local_sub(conn, &frame);
        return Some(frame);
    };
    if let ClientFrame::BotChatTab { ref req_id, .. }
    | ClientFrame::ResetBotMemory { ref req_id, .. } = frame
    {
        let (host, tx, id) = (host.clone(), tx.clone(), req_id.clone());
        goat2_host_mesh::caller_authority::spawn(async move {
            let reply = hub_bot::relay(host, machine, frame).await;
            send(
                &tx,
                match reply {
                    Ok(value) => HostFrame::command_ok(id, value),
                    Err(err) => HostFrame::command_err(id, err),
                },
            );
        });
        return None;
    }
    if !crate::ws::remote_thread::is_remote(&**host, Some(&machine)) {
        clear_reused_local_sub(conn, &frame);
        return Some(frame);
    }

    match frame {
        ClientFrame::SubscribeSettings { sub_id, .. } => {
            let Some(generation) = conn.reserve_slot(&sub_id) else {
                error(
                    &tx.unbounded(),
                    Some(sub_id),
                    None,
                    "bad_frame",
                    "too many remote settings subscriptions on this connection",
                );
                return None;
            };
            conn.providers_subs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&sub_id);
            subs.remove(&sub_id);
            let guard = SubCleanupGuard {
                sub_id: sub_id.clone(),
                generation,
                active_subs: conn.active_subs.clone(),
                providers_subs: conn.providers_subs.clone(),
            };
            let sub_tx = tx.for_subscription();
            let live = sub_tx.live.clone();
            let host = host.clone();
            let id = sub_id.clone();
            let initial = ClientFrame::SubscribeSettings {
                sub_id: id.clone(),
                machine: None,
            };
            let handle = goat2_host_mesh::caller_authority::spawn(async move {
                let _guard = guard;
                forward_settings_stream(
                    host,
                    sub_tx,
                    machine,
                    id,
                    initial,
                    StreamKind::Settings,
                    None,
                    None,
                    local_ui,
                )
                .await;
            });
            subs.insert(sub_id, Sub::new(handle, None, live));
            None
        }
        ClientFrame::SubscribeProviders { sub_id, .. } => {
            let Some(generation) = conn.reserve_slot(&sub_id) else {
                error(
                    &tx.unbounded(),
                    Some(sub_id),
                    None,
                    "bad_frame",
                    "too many remote settings subscriptions on this connection",
                );
                return None;
            };
            subs.remove(&sub_id);
            let (refresh_tx, refresh_rx) = mpsc::unbounded_channel();
            conn.providers_subs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(
                    sub_id.clone(),
                    ProviderSubEntry {
                        generation,
                        node_id: machine.node_id.clone(),
                        refresh_tx,
                    },
                );
            let guard = SubCleanupGuard {
                sub_id: sub_id.clone(),
                generation,
                active_subs: conn.active_subs.clone(),
                providers_subs: conn.providers_subs.clone(),
            };
            let sub_tx = tx.for_subscription();
            let live = sub_tx.live.clone();
            let host = host.clone();
            let id = sub_id.clone();
            let relay = oauth_relay.clone();
            let initial = ClientFrame::SubscribeProviders {
                sub_id: id.clone(),
                machine: None,
            };
            let handle = goat2_host_mesh::caller_authority::spawn(async move {
                let _guard = guard;
                forward_settings_stream(
                    host,
                    sub_tx,
                    machine,
                    id,
                    initial,
                    StreamKind::Providers,
                    Some(refresh_rx),
                    Some(relay),
                    local_ui,
                )
                .await;
            });
            subs.insert(sub_id, Sub::new(handle, None, live));
            None
        }
        // Settings > Storage for another machine: its cleanup feed, read as filtered snapshots.
        ClientFrame::SubscribeStorageCleanup { sub_id, .. } => {
            let Some(generation) = conn.reserve_slot(&sub_id) else {
                error(
                    &tx.unbounded(),
                    Some(sub_id),
                    None,
                    "bad_frame",
                    "too many remote settings subscriptions on this connection",
                );
                return None;
            };
            conn.providers_subs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&sub_id);
            subs.remove(&sub_id);
            let guard = SubCleanupGuard {
                sub_id: sub_id.clone(),
                generation,
                active_subs: conn.active_subs.clone(),
                providers_subs: conn.providers_subs.clone(),
            };
            let sub_tx = tx.for_subscription();
            let live = sub_tx.live.clone();
            let host = host.clone();
            let id = sub_id.clone();
            let shared = conn.storage.clone();
            let handle = goat2_host_mesh::caller_authority::spawn(async move {
                let _guard = guard;
                super::remote_storage::forward_cleanup_feed(host, sub_tx, machine, id, shared)
                    .await;
            });
            subs.insert(sub_id, Sub::new(handle, None, live));
            None
        }
        // Settings > Memory for another machine: its memory status, read as filtered snapshots.
        ClientFrame::SubscribeMemory { sub_id, .. } => {
            let Some(generation) = conn.reserve_slot(&sub_id) else {
                error(
                    &tx.unbounded(),
                    Some(sub_id),
                    None,
                    "bad_frame",
                    "too many remote settings subscriptions on this connection",
                );
                return None;
            };
            conn.providers_subs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&sub_id);
            subs.remove(&sub_id);
            let guard = SubCleanupGuard {
                sub_id: sub_id.clone(),
                generation,
                active_subs: conn.active_subs.clone(),
                providers_subs: conn.providers_subs.clone(),
            };
            let sub_tx = tx.for_subscription();
            let live = sub_tx.live.clone();
            let host = host.clone();
            let id = sub_id.clone();
            let handle = goat2_host_mesh::caller_authority::spawn(async move {
                let _guard = guard;
                super::remote_storage::forward_memory_status(host, sub_tx, machine, id).await;
            });
            subs.insert(sub_id, Sub::new(handle, None, live));
            None
        }
        // Delete now on another machine: the run it starts is followed on that machine's feed.
        ClientFrame::RunStorageCleanup { ref req_id, .. } => {
            let req_id = req_id.clone();
            let (host, tx, shared) = (host.clone(), tx.clone(), conn.storage.clone());
            let boxed = Box::new(frame);
            goat2_host_mesh::caller_authority::spawn(async move {
                super::remote_storage::forward_run(host, tx, machine, req_id, boxed, shared).await;
            });
            None
        }
        other => {
            if let ClientFrame::BotChannel { ref req_id, .. } = other
                && !host.serves_bot_channels()
            {
                send(
                    &tx.unbounded(),
                    HostFrame::command_err(
                        req_id.clone(),
                        CommandError {
                            code: AgentSurfaceErrorCode::Unavailable,
                            reason: "bot_channels_disabled".to_owned(),
                            message: "Multi-platform bot channels are disabled on this host."
                                .to_owned(),
                            retryable: false,
                            details: None,
                        },
                    ),
                );
                return None;
            }
            let req_id = match &other {
                ClientFrame::UpdateSettings { req_id, .. }
                | ClientFrame::SetProviderInstance { req_id, .. }
                | ClientFrame::DeleteProviderInstance { req_id, .. }
                | ClientFrame::RefreshProviders { req_id, .. }
                // Provider steps (install, sign-in, sign-out, registry) run on the owning machine
                // (`PeerRpcBody::UiProviderFlow`); the providers feed shows their progress.
                | ClientFrame::ProviderInstallStart { req_id, .. }
                | ClientFrame::ProviderInstallCancel { req_id, .. }
                | ClientFrame::ProviderAuthStart { req_id, .. }
                | ClientFrame::ProviderAuthRespond { req_id, .. }
                | ClientFrame::ProviderAuthCancel { req_id, .. }
                | ClientFrame::ProviderAuthLogout { req_id, .. }
                | ClientFrame::ProviderAuthComplete { req_id, .. }
                | ClientFrame::UpdateProvider { req_id, .. }
                | ClientFrame::ProviderInstallRemove { req_id, .. }
                | ClientFrame::UninstallAcpRegistryManagedBinary { req_id, .. }
                | ClientFrame::AcceptAcpRegistryUrlAuth { req_id, .. }
                | ClientFrame::SearchAcpRegistry { req_id, .. }
                | ClientFrame::PrepareAcpRegistryAgent { req_id, .. }
                | ClientFrame::ListAcpRegistrySessions { req_id, .. }
                | ClientFrame::RescanGlobalSkills { req_id, .. }
                | ClientFrame::RemoveGlobalSkill { req_id, .. }
                | ClientFrame::PatchMcpServer { req_id, .. }
                // One account edit: its own peer message, sent only to a machine that takes it.
                | ClientFrame::PatchProviderAccounts { req_id, .. }
                | ClientFrame::UpsertMcpServer { req_id, .. }
                | ClientFrame::ForgeProviders { req_id, .. }
                | ClientFrame::ForgeGithubApp { req_id, .. }
                | ClientFrame::ComputerUsePermissions { req_id, .. }
                | ClientFrame::ListComputerUseApps { req_id, .. }
                | ClientFrame::RevokeComputerUseApp { req_id, .. }
                | ClientFrame::ComputerUseInstallDriver { req_id, .. }
                | ClientFrame::DeviceSettings { req_id, .. }
                | ClientFrame::CloudAgent { req_id, .. }
                | ClientFrame::FleetRouting { req_id, .. }
                | ClientFrame::MemoryListFiles { req_id, .. }
                | ClientFrame::MemoryReadFile { req_id, .. }
                | ClientFrame::MemoryWriteFile { req_id, .. }
                | ClientFrame::MemorySearch { req_id, .. }
                | ClientFrame::MemoryForget { req_id, .. }
                | ClientFrame::MemorySyncNow { req_id, .. }
                | ClientFrame::MemoryCompact { req_id, .. }
                | ClientFrame::MemoryRebuildIndex { req_id, .. }
                | ClientFrame::MemoryExternalSources { req_id, .. }
                | ClientFrame::MemoryExternalSourceAdd { req_id, .. }
                | ClientFrame::MemoryExternalSourceRefresh { req_id, .. }
                | ClientFrame::MemoryExternalSourceRemove { req_id, .. }
                | ClientFrame::MemoryDreamNow { req_id, .. }
                | ClientFrame::MemoryCancelDream { req_id, .. }
                | ClientFrame::MemoryDreamPending { req_id, .. }
                | ClientFrame::MemoryDreamResolve { req_id, .. }
                | ClientFrame::MemoryListHistoryRuns { req_id, .. }
                | ClientFrame::MemoryRevertRun { req_id, .. }
                | ClientFrame::MemoryRemoveFile { req_id, .. }
                | ClientFrame::MemorySemanticAction { req_id, .. }
                | ClientFrame::MemoryEffectivePrompt { req_id, .. }
                | ClientFrame::ListBots { req_id, .. }
                | ClientFrame::CreateBot { req_id, .. }
                | ClientFrame::UpdateBot { req_id, .. }
                | ClientFrame::ArchiveBot { req_id, .. }
                | ClientFrame::RestoreBot { req_id, .. }
                | ClientFrame::DeleteBot { req_id, .. }
                | ClientFrame::SlackChannel { req_id, .. }
                | ClientFrame::BotChannel { req_id, .. }
                | ClientFrame::ListSecrets { req_id, .. }
                | ClientFrame::CreateSecret { req_id, .. }
                | ClientFrame::RotateSecret { req_id, .. }
                | ClientFrame::RevokeSecret { req_id, .. }
                | ClientFrame::SecretProviders { req_id, .. }
                | ClientFrame::RemoveMcpServer { req_id, .. }
                | ClientFrame::ListCodexThreads { req_id, .. }
                | ClientFrame::ImportCodexThreads { req_id, .. }
                | ClientFrame::ListScheduledTasks { req_id, .. }
                | ClientFrame::CreateScheduledTask { req_id, .. }
                | ClientFrame::UpdateScheduledTask { req_id, .. }
                | ClientFrame::DeleteScheduledTask { req_id, .. }
                | ClientFrame::RunScheduledTask { req_id, .. }
                | ClientFrame::ListWebhookDeliveries { req_id, .. }
                | ClientFrame::TestWebhookTask { req_id, .. }
                | ClientFrame::TestGateScript { req_id, .. }
                | ClientFrame::ReplayWebhookDelivery { req_id, .. }
                | ClientFrame::CodexHooks { req_id, .. } => req_id.clone(),
                _ => return Some(other),
            };
            // Manual completion, cancel, or sign-out from ANY connection immediately tears down any
            // active home-side loopback listener for this remote flow so manual paste and auto
            // relay cannot race (P1-3).
            match &other {
                ClientFrame::ProviderAuthComplete {
                    instance_id,
                    flow_id,
                    ..
                }
                | ClientFrame::ProviderAuthCancel {
                    instance_id,
                    flow_id,
                    ..
                } => {
                    oauth_relay.cancel_flow(
                        &machine.node_id,
                        instance_id.as_str(),
                        Some(flow_id.as_str()),
                    );
                }
                ClientFrame::ProviderAuthLogout { instance_id, .. } => {
                    oauth_relay.cancel_flow(&machine.node_id, instance_id.as_str(), None);
                }
                _ => {}
            }
            let is_auth_start = matches!(other, ClientFrame::ProviderAuthStart { .. });
            let refresh_subs = matches!(other, ClientFrame::RefreshProviders { .. })
                .then(|| conn.providers_subs.clone());
            let (host, tx) = (host.clone(), tx.clone());
            let relay = oauth_relay.clone();
            let boxed = Box::new(other);
            goat2_host_mesh::caller_authority::spawn(async move {
                forward_unary(
                    host,
                    tx,
                    machine,
                    req_id,
                    boxed,
                    refresh_subs,
                    conn_id,
                    local_ui,
                    is_auth_start,
                    relay,
                )
                .await;
            });
            None
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProvidersRefreshReply {
    #[allow(dead_code)]
    providers: Vec<ServerProviderEntry>,
    #[serde(default)]
    #[allow(dead_code)]
    provider_handoff: bool,
    #[serde(default)]
    value: Option<CommandValue>,
}

fn clone_refresh_for_stream(frame: &ClientFrame, internal_req_id: String) -> Option<ClientFrame> {
    match frame {
        ClientFrame::RefreshProviders {
            client_request_id,
            instance_id,
            cwd,
            refresh_models,
            ..
        } => Some(ClientFrame::RefreshProviders {
            req_id: internal_req_id,
            client_request_id: client_request_id.clone(),
            instance_id: instance_id.clone(),
            cwd: cwd.clone(),
            refresh_models: *refresh_models,
            machine: None,
        }),
        _ => None,
    }
}

fn snapshot_provider_streams(
    subs: &RemoteProvidersSubs,
    node_id: &str,
) -> Vec<(String, u64, mpsc::UnboundedSender<StreamRefreshReq>)> {
    subs.lock()
        .unwrap_or_else(|p| p.into_inner())
        .iter()
        .filter(|(_, entry)| entry.node_id == node_id)
        .map(|(sub_id, entry)| (sub_id.clone(), entry.generation, entry.refresh_tx.clone()))
        .collect()
}

fn stream_still_registered(subs: &RemoteProvidersSubs, sub_id: &str, generation: u64) -> bool {
    subs.lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(sub_id)
        .map(|entry| entry.generation)
        == Some(generation)
}

async fn send_stream_refresh(
    sender: &mpsc::UnboundedSender<StreamRefreshReq>,
    frame: &ClientFrame,
    machine: &MachineRef,
) -> Option<RefreshOutcome> {
    let internal_id = format!(
        "remote-refresh:{}",
        NEXT_REFRESH_REQ_ID.fetch_add(1, Ordering::Relaxed)
    );
    let stream_frame = clone_refresh_for_stream(frame, internal_id.clone())?;
    let (reply_tx, reply_rx) = oneshot::channel();
    if sender
        .send(StreamRefreshReq {
            req_id: internal_id,
            frame: stream_frame,
            reply: reply_tx,
        })
        .is_err()
    {
        return None;
    }
    Some(
        match tokio::time::timeout(REMOTE_REFRESH_TIMEOUT, reply_rx).await {
            Ok(Ok(result)) => result,
            _ => Err(Box::new(remote_unreachable_error(machine))),
        },
    )
}

async fn forward_refresh(
    host: Arc<dyn WsHost>,
    tx: Tx,
    machine: MachineRef,
    req_id: String,
    frame: Box<ClientFrame>,
    subs: RemoteProvidersSubs,
) {
    let mut barrier_done: HashSet<(String, u64)> = HashSet::new();
    let initial_streams = snapshot_provider_streams(&subs, &machine.node_id);
    let mut primary_val: Option<CommandValue> = None;
    for (sub_id, generation, sender) in initial_streams {
        let Some(result) = send_stream_refresh(&sender, &frame, &machine).await else {
            continue;
        };
        match result {
            Ok(cmd_val) => {
                barrier_done.insert((sub_id, generation));
                primary_val = Some(cmd_val);
                break;
            }
            Err(err) => {
                send(&tx, HostFrame::command_err(req_id, *err));
                return;
            }
        }
    }

    let barrier_frame = clone_refresh_for_stream(&frame, String::new());
    let cmd_val = match primary_val {
        Some(cmd_val) => cmd_val,
        None => {
            // No live remote `subscribe_providers` stream at refresh start: execute over `/mesh/rpc`
            // and strictly validate the reply shape (never silently succeed on malformed replies).
            match Box::pin(host.remote_settings_rpc(&machine, *frame)).await {
                Ok((value, _)) => match serde_json::from_value::<ProvidersRefreshReply>(value) {
                    Ok(reply) => reply.value.unwrap_or_default(),
                    Err(_) => {
                        send(
                            &tx,
                            HostFrame::command_err(req_id, invalid_settings_reply_error(&machine)),
                        );
                        return;
                    }
                },
                Err(err) => {
                    send(&tx, HostFrame::command_err(req_id, err));
                    return;
                }
            }
        }
    };

    // Fixed-point barrier linearized under `subs` lock:
    // - Every `subscribe_providers` stream for `machine.node_id` registered before `command_ok` is
    //   queued into `tx` completes a post-refresh FIFO barrier (reusing the same deduped
    //   `clientRequestId`), so no stale snapshot from a concurrently opened stream can trail
    //   `command_ok`.
    // - Any `subscribe_providers` registered after the lock releases starts dialing the peer
    //   strictly after the peer already published the post-refresh list.
    for _ in 0..MAX_REFRESH_BARRIER_ROUNDS {
        let missing: Vec<(String, u64, mpsc::UnboundedSender<StreamRefreshReq>)> = {
            let guard = subs.lock().unwrap_or_else(|p| p.into_inner());
            let pending: Vec<_> = guard
                .iter()
                .filter(|(sub_id, entry)| {
                    entry.node_id == machine.node_id
                        && !barrier_done.contains(&((*sub_id).clone(), entry.generation))
                })
                .map(|(sub_id, entry)| (sub_id.clone(), entry.generation, entry.refresh_tx.clone()))
                .collect();
            if pending.is_empty() {
                send(&tx, HostFrame::command_ok(req_id, cmd_val));
                return;
            }
            pending
        };
        let Some(ref bf) = barrier_frame else {
            send(
                &tx,
                HostFrame::command_err(req_id, invalid_settings_reply_error(&machine)),
            );
            return;
        };
        for (sub_id, generation, sender) in missing {
            match send_stream_refresh(&sender, bf, &machine).await {
                Some(Ok(_)) => {
                    barrier_done.insert((sub_id, generation));
                }
                Some(Err(err)) if stream_still_registered(&subs, &sub_id, generation) => {
                    send(&tx, HostFrame::command_err(req_id, *err));
                    return;
                }
                _ => {}
            }
        }
    }

    send(
        &tx,
        HostFrame::command_err(
            req_id,
            CommandError {
                code: AgentSurfaceErrorCode::Unavailable,
                reason: "busy".to_owned(),
                message: "remote provider subscriptions changed continuously during refresh"
                    .to_owned(),
                retryable: true,
                details: None,
            },
        ),
    );
}

#[allow(clippy::too_many_arguments)] // reason: UI frame dispatcher threads connection/subscription state and relay context without allocating a wrapper struct per frame
async fn forward_unary(
    host: Arc<dyn WsHost>,
    tx: Tx,
    machine: MachineRef,
    req_id: String,
    frame: Box<ClientFrame>,
    refresh_subs: Option<RemoteProvidersSubs>,
    conn_id: u64,
    local_ui: bool,
    is_auth_start: bool,
    oauth_relay: Arc<crate::provider_oauth_relay::ProviderOAuthRelay>,
) {
    if let Some(subs) = refresh_subs {
        forward_refresh(host, tx, machine, req_id, frame, subs).await;
        return;
    }
    match Box::pin(host.remote_settings_rpc(&machine, *frame)).await {
        Ok((value, _)) => match serde_json::from_value::<CommandValue>(value) {
            Ok(mut cmd_val) => {
                if is_auth_start
                    && local_ui
                    && cmd_val.auth_flow_created == Some(true)
                    && let Some(ref auth) = cmd_val.auth_state
                    && let Some(ref flow_id) = auth.flow_id
                    && !flow_id.is_empty()
                {
                    oauth_relay.record_created_flow(
                        conn_id,
                        &machine,
                        auth.instance_id.as_str(),
                        flow_id,
                    );
                }
                if let Some(ref mut auth) = cmd_val.auth_state {
                    oauth_relay.sync_auth_state(Arc::clone(&host), &machine, auth, local_ui);
                }
                send(&tx, HostFrame::command_ok(req_id, cmd_val));
            }
            Err(_) => send(
                &tx,
                HostFrame::command_err(req_id, invalid_settings_reply_error(&machine)),
            ),
        },
        Err(err) => send(&tx, HostFrame::command_err(req_id, err)),
    }
}
