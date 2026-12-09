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
            | ClientFrame::DeviceSettings { .. }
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
            | ClientFrame::ListBots { .. }
            | ClientFrame::CreateBot { .. }
            | ClientFrame::UpdateBot { .. }
            | ClientFrame::ArchiveBot { .. }
            | ClientFrame::RestoreBot { .. }
            | ClientFrame::DeleteBot { .. }
            | ClientFrame::SlackChannel { .. }
    ) || is_provider_flow_frame(frame)
}

/// Intercepts remote-addressed settings and provider frames on the UI socket.
/// Returns `None` if handled, or `Some(frame)` for local processing.
#[inline(never)]
pub(in crate::ws) fn handle_ui_frame(
    frame: ClientFrame,
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    conn: &mut RemoteSettingsConn,
    subs: &mut HashMap<String, Sub>,
) -> Option<ClientFrame> {
    if let ClientFrame::Unsubscribe { ref sub_id } = frame {
        conn.unsubscribe(sub_id);
        return Some(frame);
    }
    let Some(machine) = settings_machine(&frame)
        .or_else(|| provider_flow_machine(&frame))
        .cloned()
    else {
        clear_reused_local_sub(conn, &frame);
        return Some(frame);
    };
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
                | ClientFrame::UpsertMcpServer { req_id, .. }
                | ClientFrame::ForgeProviders { req_id, .. }
                | ClientFrame::ForgeGithubApp { req_id, .. }
                | ClientFrame::ComputerUsePermissions { req_id, .. }
                | ClientFrame::ListComputerUseApps { req_id, .. }
                | ClientFrame::RevokeComputerUseApp { req_id, .. }
                | ClientFrame::DeviceSettings { req_id, .. }
                | ClientFrame::FleetRouting { req_id, .. }
                | ClientFrame::MemoryListFiles { req_id, .. }
                | ClientFrame::MemoryReadFile { req_id, .. }
                | ClientFrame::MemoryWriteFile { req_id, .. }
                | ClientFrame::MemorySearch { req_id, .. }
                | ClientFrame::MemoryForget { req_id, .. }
                | ClientFrame::MemorySyncNow { req_id, .. }
                | ClientFrame::MemoryCompact { req_id, .. }
                | ClientFrame::MemoryRebuildIndex { req_id, .. }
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
                | ClientFrame::ListSecrets { req_id, .. }
                | ClientFrame::CreateSecret { req_id, .. }
                | ClientFrame::RotateSecret { req_id, .. }
                | ClientFrame::RevokeSecret { req_id, .. }
                | ClientFrame::RemoveMcpServer { req_id, .. } => req_id.clone(),
                _ => return Some(other),
            };
            let refresh_subs = matches!(other, ClientFrame::RefreshProviders { .. })
                .then(|| conn.providers_subs.clone());
            let (host, tx) = (host.clone(), tx.clone());
            let boxed = Box::new(other);
            goat2_host_mesh::caller_authority::spawn(async move {
                forward_unary(host, tx, machine, req_id, boxed, refresh_subs).await;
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

async fn forward_unary(
    host: Arc<dyn WsHost>,
    tx: Tx,
    machine: MachineRef,
    req_id: String,
    frame: Box<ClientFrame>,
    refresh_subs: Option<RemoteProvidersSubs>,
) {
    if let Some(subs) = refresh_subs {
        forward_refresh(host, tx, machine, req_id, frame, subs).await;
        return;
    }
    match Box::pin(host.remote_settings_rpc(&machine, *frame)).await {
        Ok((value, _)) => match serde_json::from_value::<CommandValue>(value) {
            Ok(cmd_val) => send(&tx, HostFrame::command_ok(req_id, cmd_val)),
            Err(_) => send(
                &tx,
                HostFrame::command_err(req_id, invalid_settings_reply_error(&machine)),
            ),
        },
        Err(err) => send(&tx, HostFrame::command_err(req_id, err)),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StreamKind {
    Settings,
    Providers,
}

async fn open_stream(
    dialer: &dyn PeerDialer,
    machine: &MachineRef,
    path: &str,
) -> Result<(WebSocketStream<PeerIo>, crate::remote_links::PeerHello), ()> {
    let opened = dialer
        .open_rpc_stream(&machine.node_id)
        .await
        .map_err(|_| ())?;
    if opened.expect_device.as_deref() != Some(machine.node_id.as_str()) {
        return Err(());
    }
    let (mut socket, _) = tokio_tungstenite::client_async_with_config(
        format!("ws://goat2{path}"),
        opened.stream,
        Some(ws_config()),
    )
    .await
    .map_err(|_| ())?;
    let hello = read_hello(
        &mut socket,
        &HelloCheck {
            expect_device: opened.expect_device,
        },
    )
    .await
    .map_err(|_| ())?;
    Ok((socket, hello))
}

async fn write_message(socket: &mut WebSocketStream<PeerIo>, msg: Message) -> bool {
    matches!(
        tokio::time::timeout(Duration::from_secs(10), socket.send(msg)).await,
        Ok(Ok(()))
    )
}

async fn write_text(socket: &mut WebSocketStream<PeerIo>, text: String) -> bool {
    // A phone's stream reads its authority again before every write to the other machine (GOAT 1 #3148, review r2
    // P2): a phone removed after the dial writes nothing more, and the stream ends.
    if !goat2_host_mesh::caller_authority::still_allowed() {
        return false;
    }
    write_message(socket, Message::Text(text.into())).await
}

fn fail_queued_refreshes(
    pending: &mut PendingRefreshes,
    refresh_rx: &mut Option<mpsc::UnboundedReceiver<StreamRefreshReq>>,
    err: &CommandError,
) {
    for (_, (reply, _)) in pending.drain() {
        let _ = reply.send(Err(Box::new(err.clone())));
    }
    if let Some(rx) = refresh_rx.as_mut() {
        rx.close();
        while let Ok(req) = rx.try_recv() {
            let _ = req.reply.send(Err(Box::new(err.clone())));
        }
    }
}

fn parse_stream_command_result(value: &Value, machine: &MachineRef) -> RefreshOutcome {
    let Some(ok) = value.get("ok").and_then(Value::as_bool) else {
        return Err(Box::new(invalid_settings_reply_error(machine)));
    };
    if ok {
        match value.get("value") {
            None | Some(Value::Null) => Ok(CommandValue::default()),
            Some(v) => serde_json::from_value::<CommandValue>(v.clone())
                .map_err(|_| Box::new(invalid_settings_reply_error(machine))),
        }
    } else {
        match value.get("error") {
            Some(v) => serde_json::from_value::<CommandError>(v.clone())
                .map_err(|_| Box::new(invalid_settings_reply_error(machine)))
                .and_then(|err| Err(Box::new(err))),
            None => Err(Box::new(invalid_settings_reply_error(machine))),
        }
    }
}

async fn forward_settings_stream(
    host: Arc<dyn WsHost>,
    tx: Tx,
    machine: MachineRef,
    sub_id: String,
    initial: ClientFrame,
    kind: StreamKind,
    mut refresh_rx: Option<mpsc::UnboundedReceiver<StreamRefreshReq>>,
) {
    let mut pending_refreshes: PendingRefreshes = HashMap::new();
    let mut providers_frames_forwarded: u64 = 0;
    let fail = |code: &str, message: String| {
        error(&tx.unbounded(), Some(sub_id.clone()), None, code, message);
    };
    let offline = || format!("{} is offline or unreachable", machine_label(&machine));
    let Some(dialer) = host.peer_dialer() else {
        fail("remote_unreachable", offline());
        fail_queued_refreshes(
            &mut pending_refreshes,
            &mut refresh_rx,
            &remote_unreachable_error(&machine),
        );
        return;
    };
    let setup = async {
        let (cards, hello) = open_stream(&*dialer, &machine, PEER_CARDS_PATH)
            .await
            .map_err(|_| false)?;
        drop(cards);
        if !hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == MESH_CAP_UI_REMOTE_SETTINGS)
        {
            return Err(true);
        }
        open_stream(&*dialer, &machine, PEER_PANEL_STREAM_PATH)
            .await
            .map_err(|_| false)
    };
    let (mut socket, hello) = match tokio::time::timeout(Duration::from_secs(10), setup).await {
        Ok(Ok(result))
            if result
                .1
                .hello
                .capabilities
                .iter()
                .any(|c| c == MESH_CAP_UI_REMOTE_SETTINGS) =>
        {
            result
        }
        Ok(Err(true)) => {
            let err = remote_outdated_error(&machine);
            fail("remote_outdated", err.message.clone());
            fail_queued_refreshes(&mut pending_refreshes, &mut refresh_rx, &err);
            return;
        }
        _ => {
            let err = remote_unreachable_error(&machine);
            fail("remote_unreachable", err.message.clone());
            fail_queued_refreshes(&mut pending_refreshes, &mut refresh_rx, &err);
            return;
        }
    };
    let actual_machine = hello.machine;
    let Ok(actual_machine_value) = serde_json::to_value(&actual_machine) else {
        let err = remote_unreachable_error(&machine);
        fail("remote_unreachable", err.message.clone());
        fail_queued_refreshes(&mut pending_refreshes, &mut refresh_rx, &err);
        return;
    };
    let Ok(encoded) = serde_json::to_string(&initial) else {
        let err = remote_unreachable_error(&machine);
        fail("remote_unreachable", err.message.clone());
        fail_queued_refreshes(&mut pending_refreshes, &mut refresh_rx, &err);
        return;
    };
    if !write_text(&mut socket, encoded).await {
        let err = remote_unreachable_error(&machine);
        fail("remote_unreachable", err.message.clone());
        fail_queued_refreshes(&mut pending_refreshes, &mut refresh_rx, &err);
        return;
    }

    let mut terminal_err = remote_unreachable_error(&machine);
    let deadline = tokio::time::sleep(Duration::from_secs(75));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => {
                fail("remote_unreachable", offline());
                break;
            }
            req = async {
                match &mut refresh_rx {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            }, if refresh_rx.is_some() => {
                let Some(req) = req else {
                    refresh_rx = None;
                    continue;
                };
                if pending_refreshes.len() >= MAX_PENDING_STREAM_REFRESHES {
                    let _ = req.reply.send(Err(Box::new(CommandError {
                        code: AgentSurfaceErrorCode::Unavailable,
                        reason: "busy".to_owned(),
                        message: "too many concurrent provider refreshes on this stream".to_owned(),
                        retryable: true,
                        details: None,
                    })));
                    continue;
                }
                let Ok(encoded) = serde_json::to_string(&req.frame) else {
                    let _ = req.reply.send(Err(Box::new(command_error(
                        Reason::Internal,
                        "failed to serialize remote refresh request",
                    ))));
                    continue;
                };
                if !write_text(&mut socket, encoded).await {
                    let _ = req.reply.send(Err(Box::new(remote_unreachable_error(&machine))));
                    fail("remote_unreachable", offline());
                    break;
                }
                pending_refreshes.insert(req.req_id, (req.reply, providers_frames_forwarded));
            }
            incoming = socket.next() => {
                let text = match incoming {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Ping(payload))) => {
                        if !write_message(&mut socket, Message::Pong(payload)).await {
                            fail("remote_unreachable", offline());
                            break;
                        }
                        deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(75));
                        continue;
                    }
                    Some(Ok(Message::Pong(_))) => {
                        deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(75));
                        continue;
                    }
                    _ => {
                        fail("remote_unreachable", offline());
                        break;
                    }
                };
                let Ok(mut value) = serde_json::from_str::<Value>(&text) else {
                    fail("remote_unreachable", offline());
                    break;
                };
                let frame_type = value.get("type").and_then(Value::as_str).unwrap_or("");
                if frame_type == "ping" {
                    let at = value.get("at").and_then(Value::as_str).unwrap_or("");
                    if !write_text(&mut socket, serde_json::json!({"type":"pong", "at":at}).to_string()).await {
                        fail("remote_unreachable", offline());
                        break;
                    }
                    deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(75));
                    continue;
                }
                if kind == StreamKind::Providers && frame_type == "command_result" {
                    let Some(reply_req_id) = value.get("reqId").and_then(Value::as_str) else {
                        terminal_err = invalid_settings_reply_error(&machine);
                        fail("remote_unreachable", offline());
                        break;
                    };
                    let Some((reply_tx, sent_seq)) = pending_refreshes.remove(reply_req_id) else {
                        terminal_err = invalid_settings_reply_error(&machine);
                        fail("remote_unreachable", offline());
                        break;
                    };
                    let parsed = match parse_stream_command_result(&value, &machine) {
                        Ok(cmd_val) if providers_frames_forwarded > sent_seq => Ok(cmd_val),
                        Ok(_) => Err(Box::new(invalid_settings_reply_error(&machine))),
                        Err(err) => Err(err),
                    };
                    let _ = reply_tx.send(parsed);
                    deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(75));
                    continue;
                }
                let allowed = match kind {
                    StreamKind::Settings => matches!(frame_type, "settings" | "error"),
                    StreamKind::Providers => matches!(frame_type, "providers" | "error"),
                };
                if !allowed {
                    fail("remote_unreachable", offline());
                    break;
                }
                let frame_sub = value.get("subId").and_then(Value::as_str);
                if frame_type != "error" && frame_sub != Some(sub_id.as_str()) {
                    fail("remote_unreachable", offline());
                    break;
                }
                if frame_type == "error" && frame_sub.is_some() && frame_sub != Some(sub_id.as_str()) {
                    continue;
                }
                let terminal_error = frame_type == "error" && frame_sub == Some(sub_id.as_str());
                if terminal_error && value.get("code").and_then(Value::as_str) == Some("not_allowed") {
                    terminal_err = command_error(
                        Reason::NotAllowed,
                        value
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("Peer is not permitted to manage settings on this machine"),
                    );
                }
                let is_providers = frame_type == "providers";
                if matches!(frame_type, "settings" | "providers")
                    && let Some(obj) = value.as_object_mut()
                {
                    obj.insert("machine".to_owned(), actual_machine_value.clone());
                }
                deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(75));
                tx.wait_drained().await;
                send(&tx.unbounded(), value);
                tx.burst_done();
                if is_providers {
                    providers_frames_forwarded = providers_frames_forwarded.wrapping_add(1);
                }
                if terminal_error {
                    break;
                }
            }
        }
    }
    fail_queued_refreshes(&mut pending_refreshes, &mut refresh_rx, &terminal_err);
    let _ = tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
}
