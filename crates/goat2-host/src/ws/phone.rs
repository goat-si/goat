//! The phone router (R-D phones slice 4; Wave B-1): what a paired phone reaches over a Pen 2
//! `ServiceFrom::Client` delivery on service `goat2`.
//!
//! A dedicated axum Router served exclusively by [serve_phones] over an internal
//! `axum::serve::Listener` — never mounted on a TCP listener and never reading UI bearer tokens.
//! The Pen Noise session proof plus [Phones::lists] is the sole authority.
//!
//! On every WebSocket open, this module sends `HostFrame::PhoneHello` as the very first frame
//! before reading or sending any other frame, tracks `connected` and `last_seen_at` via a RAII
//! guard, terminates the connection immediately on phone revocation or Pen session end, and
//! enforces an exhaustive allow/deny policy over every [ClientFrame] variant.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::ws::{Message, WebSocket};
use axum::extract::{ConnectInfo, State, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::SinkExt;
use goat2_contracts::{
    AgentSurfaceErrorCode, ClientFrame, CommandError, HostFrame, MeshHello, limits,
};
use goat2_mesh::pen::{LiveStream, ServiceClient};
use tokio::sync::{mpsc, watch};

use crate::api::WsHost;
use crate::phones::{PhoneConnectionGuard, Phones};
use crate::ws::peer::{PeerIo, peer_io};
use crate::ws::{InboxWires, Tx, WsOptions, connection, error, phone_app, send};

/// The WebSocket path paired mobile clients open on the Pen `goat2` service
/// (`apps/mobile/src/connection/penSocket.ts:79`).
pub const PHONE_WS_PATH: &str = "/ws";

/// The phone wire protocol range this host speaks (`phone_hello.hello.protocolVersion`,
/// `minProtocolVersion`), matching `ws/peer.rs` (`MESH_PROTOCOL` / `MESH_MIN_PROTOCOL`).
pub const PHONE_PROTOCOL: u32 = crate::ws::peer::MESH_PROTOCOL;
pub const PHONE_MIN_PROTOCOL: u32 = crate::ws::peer::MESH_MIN_PROTOCOL;

/// This host's [MeshHello] carried inside [HostFrame::PhoneHello].
pub fn phone_mesh_hello() -> MeshHello {
    MeshHello {
        protocol_version: PHONE_PROTOCOL,
        min_protocol_version: PHONE_MIN_PROTOCOL,
        capabilities: Vec::new(),
        host_version: crate::server::version(),
    }
}

/// Controls the lifetime of all phone WebSocket streams admitted by one Pen service session.
/// Calling [PhoneGate::close_all] immediately closes every active phone stream (matching
/// `PeerAccess::close_all` for peer streams when a session ends).
#[derive(Clone)]
pub struct PhoneGate {
    closed: watch::Sender<bool>,
}

impl PhoneGate {
    pub fn new() -> Self {
        Self {
            closed: watch::channel(false).0,
        }
    }

    pub fn close_all(&self) {
        self.closed.send_replace(true);
    }

    pub fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    pub fn subscribe(&self) -> watch::Receiver<bool> {
        self.closed.subscribe()
    }
}

impl Default for PhoneGate {
    fn default() -> Self {
        Self::new()
    }
}

/// Verifies a Pen `ServiceFrom::Client` delivery against this host's current phone list.
/// Returns `None` (dropping and closing the stream) if the phone is not listed (for example,
/// revoked locally while the Pen node has not yet accepted the updated client list).
pub fn accept_phone_delivery(
    phones: &Phones,
    client: ServiceClient,
    rest: Vec<u8>,
    stream: LiveStream,
) -> Option<(PeerIo, ServiceClient)> {
    if !phones.lists(&client.id, &client.noise_pub) {
        tracing::info!(
            phone = %client.id,
            "phone stream refused: not a listed phone"
        );
        return None;
    }
    tracing::info!(phone = %client.id, "phone stream accepted");
    Some((peer_io(rest, stream), client))
}

#[derive(Debug, Clone)]
struct PhoneAddr(Arc<ServiceClient>);

struct PhoneListener {
    rx: mpsc::Receiver<(PeerIo, ServiceClient)>,
}

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, PhoneListener>>
    for PhoneAddr
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, PhoneListener>) -> Self {
        stream.remote_addr().clone()
    }
}

impl axum::serve::Listener for PhoneListener {
    type Io = PeerIo;
    type Addr = PhoneAddr;

    async fn accept(&mut self) -> (PeerIo, PhoneAddr) {
        match self.rx.recv().await {
            Some((io, client)) => (io, PhoneAddr(Arc::new(client))),
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<PhoneAddr> {
        Ok(PhoneAddr(Arc::new(ServiceClient {
            id: String::new(),
            noise_pub: String::new(),
        })))
    }
}

#[derive(Clone)]
struct PhoneApp {
    host: Arc<dyn WsHost>,
    phones: Arc<Phones>,
    gate: PhoneGate,
    options: WsOptions,
    inbox_wires: Arc<InboxWires>,
}

/// The phone WebSocket router (only ever served by [serve_phones]).
pub fn phone_router(
    host: Arc<dyn WsHost>,
    phones: Arc<Phones>,
    gate: PhoneGate,
    options: WsOptions,
) -> Router {
    Router::new()
        .route(PHONE_WS_PATH, axum::routing::get(upgrade))
        .with_state(PhoneApp {
            host,
            phones,
            gate,
            options,
            inbox_wires: Arc::default(),
        })
}

/// Serves paired phone streams (Pen `ServiceFrom::Client` deliveries) with [phone_router] until
/// dropped.
pub async fn serve_phones(streams: mpsc::Receiver<(PeerIo, ServiceClient)>, router: Router) {
    let listener = PhoneListener { rx: streams };
    let _ = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<PhoneAddr>(),
    )
    .await;
}

/// Live state held by [super::connection] for an authenticated phone stream.
pub(super) struct PhoneSession {
    client: Arc<ServiceClient>,
    phones: Arc<Phones>,
    membership: watch::Receiver<u64>,
    gate: watch::Receiver<bool>,
    _guard: PhoneConnectionGuard,
}

impl PhoneSession {
    /// Synchronous membership and gate check so a frame racing with revocation or Pen session end
    /// can never execute (even if the socket arm wins a `tokio::select!` poll).
    pub(super) fn is_still_active(&self) -> bool {
        !*self.gate.borrow() && self.phones.lists(&self.client.id, &self.client.noise_pub)
    }

    /// Resolves immediately when the Pen service session ends or this phone is removed/replaced
    /// in [Phones]. Cancel-safe for use inside `tokio::select!`.
    pub(super) async fn wait_closed(&mut self) {
        loop {
            if *self.gate.borrow() {
                tracing::info!(phone = %self.client.id, "pen service session ended: closing phone stream");
                return;
            }
            tokio::select! {
                res = self.gate.changed() => {
                    if res.is_err() || *self.gate.borrow() {
                        tracing::info!(phone = %self.client.id, "pen service session ended: closing phone stream");
                        return;
                    }
                }
                res = self.membership.changed() => {
                    if res.is_err() || !self.phones.lists(&self.client.id, &self.client.noise_pub) {
                        tracing::info!(phone = %self.client.id, "phone revoked: closing phone stream");
                        return;
                    }
                }
            }
        }
    }
}

async fn upgrade(
    State(app): State<PhoneApp>,
    ConnectInfo(PhoneAddr(client)): ConnectInfo<PhoneAddr>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if let Err(rejection) = crate::phone_pairing::validate_origin(&headers) {
        tracing::warn!(
            phone = %client.id,
            reason = rejection.reason(),
            "phone WebSocket upgrade rejected due to untrusted origin"
        );
        return rejection.into_response();
    }
    if app.gate.is_closed() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if headers.contains_key(axum::http::header::ORIGIN) {
        tracing::warn!(
            phone = %client.id,
            "phone stream refused: browser Origin header is not allowed"
        );
        return StatusCode::FORBIDDEN.into_response();
    }
    if !app.phones.lists(&client.id, &client.noise_pub) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some((environment_id, label)) = crate::phone_pairing::phone_machine(app.host.as_ref())
    else {
        tracing::warn!(
            phone = %client.id,
            "phone stream refused: this host's machine identity is not known yet"
        );
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    ws.max_message_size(limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| phone_connection(socket, app, client, environment_id, label))
}

async fn phone_connection(
    mut socket: WebSocket,
    app: PhoneApp,
    client: Arc<ServiceClient>,
    environment_id: String,
    label: String,
) {
    // Subscribe BEFORE checking membership or session state so a revocation or session close
    // racing with the WebSocket upgrade cannot be missed.
    let gate = app.gate.subscribe();
    let membership = app.phones.watch_membership();
    if *gate.borrow() {
        let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
        return;
    }
    let Some(guard) = app.phones.connect(&client.id, &client.noise_pub) else {
        let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
        return;
    };
    let mut session = PhoneSession {
        client: client.clone(),
        phones: app.phones.clone(),
        membership,
        gate,
        _guard: guard,
    };
    let hello = HostFrame::PhoneHello {
        hello: phone_mesh_hello(),
        environment_id,
        label,
        phone_id: client.id.clone(),
    };
    let Ok(hello_text) = serde_json::to_string(&hello) else {
        tracing::error!(phone = %client.id, "phone_hello failed to serialize; closing stream");
        let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
        return;
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(limits::MESH_HELLO_WAIT_SECS);
    let sent = tokio::select! {
        res = tokio::time::timeout_at(deadline, socket.send(Message::Text(hello_text.into()))) => {
            matches!(res, Ok(Ok(())))
        }
        () = session.wait_closed() => false,
    };
    if !sent {
        let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
        return;
    }
    connection(
        socket,
        phone_app(app.host, app.options, app.inbox_wires),
        Some(session),
    )
    .await;
}

/// Exhaustive allow/deny policy for every [ClientFrame] variant on a phone WebSocket connection.
///
/// Intentionally has NO wildcard arm so any newly added [ClientFrame] requires an explicit
/// security decision before it can compile.
pub fn phone_frame_allowed(frame: &ClientFrame) -> bool {
    match frame {
        // Allowed: mobile workspace, thread, chat, inbox, diff, terminal, search, project, bot, PR,
        // fleet summary/interest, memory read/write/search/forget, and usage ledger
        ClientFrame::SubscribeCards { .. }
        | ClientFrame::SubscribeThread { .. }
        | ClientFrame::Unsubscribe { .. }
        | ClientFrame::ReadPage { .. }
        | ClientFrame::ResyncItem { .. }
        | ClientFrame::SubscribeProjects { .. }
        | ClientFrame::SubscribeInbox { .. }
        | ClientFrame::SubscribeAttention { .. }
        | ClientFrame::SubscribeProviders { .. }
        | ClientFrame::RefreshProviders { .. }
        | ClientFrame::SubscribeHostStatus { .. }
        | ClientFrame::SubscribeFleet { .. }
        | ClientFrame::SubscribeFleetSummary { .. }
        | ClientFrame::OpenMachine { .. }
        | ClientFrame::SetMachineInterest { .. }
        | ClientFrame::SubscribeSettings { .. }
        | ClientFrame::SubscribeMemory { .. }
        | ClientFrame::MemoryListFiles { .. }
        | ClientFrame::MemoryReadFile { .. }
        | ClientFrame::MemoryWriteFile { .. }
        | ClientFrame::MemorySearch { .. }
        | ClientFrame::MemoryForget { .. }
        | ClientFrame::MemoryRemoveFile { .. }
        | ClientFrame::MemoryListHistoryRuns { .. }
        | ClientFrame::MemoryEffectivePrompt { .. }
        | ClientFrame::SubscribeUsage { .. }
        | ClientFrame::QueryUsage { .. }
        | ClientFrame::Pong { .. }
        | ClientFrame::SendInput { .. }
        | ClientFrame::StartThread { .. }
        | ClientFrame::StopThread { .. }
        | ClientFrame::StopAgents { .. }
        | ClientFrame::ResumeQueue { .. }
        | ClientFrame::ResolveRequest { .. }
        | ClientFrame::RetryThread { .. }
        | ClientFrame::ForkThread { .. }
        | ClientFrame::MergeBack { .. }
        | ClientFrame::ArchiveThread { .. }
        | ClientFrame::RenameThread { .. }
        | ClientFrame::RegenerateThreadTitle { .. }
        | ClientFrame::ChangeThread { .. }
        | ClientFrame::ChangeThreadWorkspace { .. }
        | ClientFrame::HandoffWorktree { .. }
        | ClientFrame::HandoffTakeOver { .. }
        | ClientFrame::SettleThread { .. }
        | ClientFrame::UnsettleThread { .. }
        | ClientFrame::SnoozeThread { .. }
        | ClientFrame::UnsnoozeThread { .. }
        | ClientFrame::SetAutoSettle { .. }
        | ClientFrame::PinThread { .. }
        | ClientFrame::UnpinThread { .. }
        | ClientFrame::ReorderPinnedThread { .. }
        | ClientFrame::DeleteThread { .. }
        | ClientFrame::EditQueued { .. }
        | ClientFrame::CancelQueued { .. }
        | ClientFrame::ReorderQueued { .. }
        | ClientFrame::PromoteToSteer { .. }
        | ClientFrame::MarkRead { .. }
        | ClientFrame::GetTurnItem { .. }
        | ClientFrame::CreateBot { .. }
        | ClientFrame::UpdateBot { .. }
        | ClientFrame::ArchiveBot { .. }
        | ClientFrame::RestoreBot { .. }
        | ClientFrame::ListBotNotes { .. }
        | ClientFrame::WriteBotNotes { .. }
        | ClientFrame::VcsDiff { .. }
        | ClientFrame::VcsPatch { .. }
        | ClientFrame::ListRefs { .. }
        | ClientFrame::GitStatus { .. }
        | ClientFrame::GitRunAction { .. }
        | ClientFrame::ForgeProviders { .. }
        | ClientFrame::PullRequestGet { .. }
        | ClientFrame::ThreadPullRequest { .. }
        | ClientFrame::SubscribePullRequest { .. }
        | ClientFrame::SearchThreads { .. }
        | ClientFrame::TerminalOpen { .. }
        | ClientFrame::TerminalOpenTui { .. }
        | ClientFrame::TerminalList { .. }
        | ClientFrame::TerminalClose { .. }
        | ClientFrame::TerminalClear { .. }
        | ClientFrame::TerminalRestart { .. }
        | ClientFrame::SubscribeTerminal { .. }
        | ClientFrame::TerminalInput { .. }
        | ClientFrame::TerminalResize { .. }
        | ClientFrame::WorkspaceListEntries { .. }
        | ClientFrame::BrowseDirectory { .. }
        | ClientFrame::WorkspaceReadFile { .. }
        | ClientFrame::WorkspaceGitStatus { .. }
        | ClientFrame::WorkspaceSearchEntries { .. }
        | ClientFrame::WorkspaceSearchContents { .. }
        | ClientFrame::SubscribeWorkspace { .. }
        | ClientFrame::CreateProject { .. }
        | ClientFrame::UpdateProject { .. }
        | ClientFrame::DeleteProject { .. }
        | ClientFrame::ListWorktrees { .. }
        | ClientFrame::RemoveWorktree { .. }
        | ClientFrame::GetThreadWorkspaceStatus { .. }
        | ClientFrame::RestoreThreadWorkspace { .. }
        | ClientFrame::McpAppRequest { .. }
        // Allowed: emergency computer-use stop from a paired phone (resume stays desktop-only)
        | ClientFrame::StopComputerUse { .. } => true,

        // Denied: desktop screen relay
        ClientFrame::DesktopScreenAttach { .. }
        | ClientFrame::ScreenTabReply { .. }
        | ClientFrame::PermissionGuideReply { .. }
        | ClientFrame::ScreenTabEvent { .. }
        // Denied: phone pairing & management (local UI only)
        | ClientFrame::SubscribePhones { .. }
        | ClientFrame::CreatePhoneInvite { .. }
        | ClientFrame::AnswerPhonePairing { .. }
        | ClientFrame::CancelPhoneInvite { .. }
        | ClientFrame::RemovePhones { .. }
        // Denied: direct workspace file mutation & asset/upload URL minting
        | ClientFrame::WorkspaceWriteFile { .. }
        | ClientFrame::WorkspaceAssetUrl { .. }
        | ClientFrame::CreateAssetUrl { .. }
        | ClientFrame::CreateAttachmentUploadUrl { .. }
        // Denied: host-local settings, MCP, global skills, secrets
        | ClientFrame::UpdateSettings { .. }
        | ClientFrame::UpsertMcpServer { .. }
        | ClientFrame::RemoveMcpServer { .. }
        | ClientFrame::RescanGlobalSkills { .. }
        | ClientFrame::RemoveGlobalSkill { .. }
        | ClientFrame::AnswerSecretRequest { .. }
        | ClientFrame::ListSecrets { .. }
        | ClientFrame::CreateSecret { .. }
        | ClientFrame::RotateSecret { .. }
        | ClientFrame::RevokeSecret { .. }
        // Denied: provider install, auth, and instance management
        | ClientFrame::ProviderInstallStart { .. }
        | ClientFrame::ProviderInstallCancel { .. }
        | ClientFrame::ProviderAuthStart { .. }
        | ClientFrame::ProviderAuthRespond { .. }
        | ClientFrame::ProviderAuthCancel { .. }
        | ClientFrame::ProviderAuthLogout { .. }
        | ClientFrame::AcceptAcpRegistryUrlAuth { .. }
        | ClientFrame::SearchAcpRegistry { .. }
        | ClientFrame::PrepareAcpRegistryAgent { .. }
        | ClientFrame::SetProviderInstance { .. }
        | ClientFrame::DeleteProviderInstance { .. }
        // Denied: host-local folder open, storage cleanup, machine trust/admin, computer use
        | ClientFrame::OpenProjectFolder { .. }
        | ClientFrame::RunStorageCleanup { .. }
        | ClientFrame::RespondWorktreeCleanupPreview { .. }
        | ClientFrame::SubscribeStorageCleanup { .. }
        | ClientFrame::ForgetMachine { .. }
        | ClientFrame::TrustMachine { .. }
        | ClientFrame::ComputerUsePermissions { .. }
        | ClientFrame::ListComputerUseApps { .. }
        | ClientFrame::ListDesktopApps { .. }
        | ClientFrame::RevokeComputerUseApp { .. }
        // Resuming computer use stays strictly desktop-only (StopComputerUse is allowed above).
        | ClientFrame::ResumeComputerUse { .. }
        // Denied: host-local memory subsystem maintenance
        | ClientFrame::MemorySyncNow { .. }
        | ClientFrame::MemoryCompact { .. }
        | ClientFrame::MemoryRebuildIndex { .. }
        | ClientFrame::MemoryDreamNow { .. }
        | ClientFrame::MemoryCancelDream { .. }
        | ClientFrame::MemoryApprovePendingL1 { .. }
        | ClientFrame::MemoryRejectPendingL1 { .. }
        | ClientFrame::MemoryRevertRun { .. }
        | ClientFrame::MemorySemanticAction { .. }
        // Denied: git branch create/checkout/delete (no phone consumer yet; allow explicitly once
        // the mobile app ships a branch picker)
        | ClientFrame::GitCreateBranch { .. }
        | ClientFrame::GitCheckoutBranch { .. }
        | ClientFrame::GitDeleteBranch { .. }
        // Denied: checkpoint file revert/undo (no phone consumer yet; rewrites workspace files)
        | ClientFrame::RevertCheckpoint { .. }
        // Denied: host-local scheduled task management (no phone consumer yet)
        | ClientFrame::ListScheduledTasks { .. }
        | ClientFrame::CreateScheduledTask { .. }
        | ClientFrame::UpdateScheduledTask { .. }
        | ClientFrame::DeleteScheduledTask { .. }
        | ClientFrame::RunScheduledTask { .. }
        // Denied: permanent bot deletion (destructive removal of bot profile, notes, routines,
        // and session thread is local-UI-only; mobile uses reversible archive_bot / restore_bot)
        | ClientFrame::DeleteBot { .. } => false,
    }
}

/// Denies a raw pre-decode frame (such as `desktop_screen_attach`) on a phone connection.
pub(super) fn deny_raw_frame(tx: &Tx, value: &serde_json::Value) {
    let req_id = value
        .get("reqId")
        .and_then(serde_json::Value::as_str)
        .filter(|r| !r.is_empty() && r.encode_utf16().count() <= 256)
        .map(str::to_owned);
    let sub_id = value
        .get("subId")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty() && s.encode_utf16().count() <= 256)
        .map(str::to_owned);
    error(
        tx,
        sub_id,
        req_id,
        "not_authorized",
        "this frame is not allowed on a phone connection",
    );
}

/// Denies a decoded [ClientFrame] that is not authorized on a phone connection.
pub(super) fn deny_frame(
    tx: &Tx,
    frame: &ClientFrame,
    req_id: Option<String>,
    sub_id: Option<String>,
) {
    if crate::api::is_command(frame)
        && let Some(req_id) = req_id
    {
        send(
            tx,
            HostFrame::command_err(
                req_id,
                CommandError {
                    code: AgentSurfaceErrorCode::PermissionDenied,
                    reason: "not_authorized".into(),
                    message: "this command is not allowed on a phone connection".into(),
                    retryable: false,
                    details: None,
                },
            ),
        );
        return;
    }
    error(
        tx,
        sub_id,
        req_id,
        "not_authorized",
        "this frame is not allowed on a phone connection",
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn phone_hello_serializes_with_exact_wire_rules() {
        let frame = HostFrame::PhoneHello {
            hello: phone_mesh_hello(),
            environment_id: "mac-studio-1".into(),
            label: "Mac Studio".into(),
            phone_id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        };
        let value = serde_json::to_value(&frame).expect("PhoneHello must serialize");
        assert_eq!(value["type"], "phone_hello");
        assert_eq!(value["environmentId"], "mac-studio-1");
        assert_eq!(value["label"], "Mac Studio");
        assert_eq!(value["phoneId"], "aaaaaaaaaaaaaaaaaaaaaaaaaa");
        assert_eq!(value["hello"]["protocolVersion"], PHONE_PROTOCOL);
        assert_eq!(value["hello"]["minProtocolVersion"], PHONE_MIN_PROTOCOL);
        assert_eq!(value["hello"]["capabilities"], json!([]));
        assert_eq!(value["hello"]["hostVersion"], crate::server::version());

        let decoded: HostFrame =
            serde_json::from_value(value).expect("PhoneHello must round-trip cleanly");
        assert_eq!(decoded, frame);
    }

    #[test]
    fn phone_frame_policy_allows_mobile_and_denies_local_admin_frames() {
        let allowed_samples = [
            json!({"type": "subscribe_cards", "subId": "c1"}),
            json!({"type": "subscribe_thread", "subId": "t1", "threadId": "th-1"}),
            json!({"type": "unsubscribe", "subId": "c1"}),
            json!({"type": "pong", "at": "2026-12-01T00:00:00Z"}),
            json!({"type": "subscribe_projects", "subId": "p1"}),
            json!({"type": "subscribe_inbox", "subId": "i1"}),
            json!({"type": "subscribe_host_status", "subId": "h1"}),
            json!({"type": "subscribe_fleet", "subId": "f1"}),
            json!({"type": "subscribe_fleet_summary", "subId": "fs1"}),
            json!({
                "type": "open_machine",
                "reqId": "r-om",
                "clientRequestId": "c-om",
                "machine": {"nodeId": "node-1", "name": "Mac Studio"}
            }),
            json!({
                "type": "set_machine_interest",
                "reqId": "r-smi",
                "clientRequestId": "c-smi",
                "machine": {"nodeId": "node-1", "name": "Mac Studio"},
                "level": "visible"
            }),
            json!({"type": "subscribe_settings", "subId": "s1"}),
            json!({"type": "subscribe_memory", "subId": "m1"}),
            json!({"type": "memory_list_files", "reqId": "r-ml", "clientRequestId": "c-ml"}),
            json!({
                "type": "memory_read_file",
                "reqId": "r-mr",
                "clientRequestId": "c-mr",
                "path": "USER.md"
            }),
            json!({
                "type": "memory_write_file",
                "reqId": "r-mw",
                "clientRequestId": "c-mw",
                "path": "USER.md",
                "content": "hello"
            }),
            json!({
                "type": "memory_search",
                "reqId": "r-ms",
                "clientRequestId": "c-ms",
                "query": "hello"
            }),
            json!({
                "type": "memory_forget",
                "reqId": "r-mf",
                "clientRequestId": "c-mf",
                "sentence": "hello"
            }),
            json!({
                "type": "memory_list_history_runs",
                "reqId": "r-mlhr",
                "clientRequestId": "c-mlhr",
                "limit": 10
            }),
            json!({
                "type": "memory_effective_prompt",
                "reqId": "r-mep",
                "clientRequestId": "c-mep"
            }),
            json!({"type": "subscribe_usage", "subId": "u1"}),
            json!({"type": "query_usage", "reqId": "r-qu", "refresh": true}),
            json!({"type": "archive_bot", "reqId": "r9", "clientRequestId": "c9", "botId": "bot-1"}),
            json!({"type": "restore_bot", "reqId": "r10", "clientRequestId": "c10", "botId": "bot-1"}),
            json!({"type": "stop_computer_use", "reqId": "cua-stop-1", "clientRequestId": "cid-stop-1", "reason": "phone_emergency_stop"}),
        ];
        for sample in allowed_samples {
            let frame: ClientFrame = serde_json::from_value(sample.clone())
                .unwrap_or_else(|e| panic!("failed to decode allowed sample {sample}: {e}"));
            assert!(phone_frame_allowed(&frame), "expected allowed for {sample}");
        }

        let denied_samples = [
            json!({"type": "subscribe_phones", "subId": "ph1"}),
            json!({"type": "create_phone_invite", "reqId": "r1", "clientRequestId": "c1"}),
            json!({
                "type": "answer_phone_pairing",
                "reqId": "r2",
                "clientRequestId": "c2",
                "pairingId": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
                "accept": true
            }),
            json!({
                "type": "cancel_phone_invite",
                "reqId": "r3",
                "clientRequestId": "c3",
                "inviteId": "0Fh_z1uKAGoODu_-"
            }),
            json!({
                "type": "remove_phones",
                "reqId": "r4",
                "clientRequestId": "c4",
                "phoneIds": ["aaaaaaaaaaaaaaaaaaaaaaaaaa"]
            }),
            json!({"type": "subscribe_storage_cleanup", "subId": "sc1"}),
            json!({"type": "memory_sync_now", "reqId": "r-msync", "clientRequestId": "c-msync"}),
            json!({"type": "memory_compact", "reqId": "r-mc", "clientRequestId": "c-mc"}),
            json!({"type": "memory_rebuild_index", "reqId": "r-mri", "clientRequestId": "c-mri"}),
            json!({"type": "memory_dream_now", "reqId": "r-mdn", "clientRequestId": "c-mdn", "dryRun": true}),
            json!({"type": "memory_cancel_dream", "reqId": "r-mcd", "clientRequestId": "c-mcd"}),
            json!({"type": "memory_approve_pending_l1", "reqId": "r-mapl", "clientRequestId": "c-mapl"}),
            json!({"type": "memory_reject_pending_l1", "reqId": "r-mrpl", "clientRequestId": "c-mrpl"}),
            json!({"type": "memory_revert_run", "reqId": "r-mrr", "clientRequestId": "c-mrr", "runId": "run-1"}),
            json!({"type": "memory_semantic_action", "reqId": "r-msa", "clientRequestId": "c-msa", "action": "rebuild"}),
            json!({
                "type": "forget_machine",
                "reqId": "r-fm",
                "clientRequestId": "c-fm",
                "nodeId": "node-1"
            }),
            json!({
                "type": "trust_machine",
                "reqId": "r-tm",
                "clientRequestId": "c-tm",
                "penNodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa",
                "deviceId": "node-1"
            }),
            json!({"type": "delete_provider_instance", "reqId": "r5", "clientRequestId": "c5", "instanceId": "codex"}),
            json!({"type": "computer_use_permissions", "reqId": "r6", "clientRequestId": "c6"}),
            json!({"type": "list_desktop_apps", "reqId": "r7", "clientRequestId": "c7"}),
            json!({"type": "resume_computer_use", "reqId": "r9", "clientRequestId": "c9"}),
            json!({"type": "git_create_branch", "reqId": "r10", "clientRequestId": "c10", "cwd": "/tmp", "branch": "feat/x"}),
            json!({"type": "git_checkout_branch", "reqId": "r11", "clientRequestId": "c11", "cwd": "/tmp", "branch": "main"}),
            json!({"type": "git_delete_branch", "reqId": "r12", "clientRequestId": "c12", "cwd": "/tmp", "branch": "feat/x"}),
            json!({"type": "revert_checkpoint", "reqId": "r13", "clientRequestId": "c13", "threadId": "th-1", "restoreFiles": true}),
            json!({"type": "delete_bot", "reqId": "r11", "clientRequestId": "c11", "botId": "bot-1"}),
            json!({"type": "list_secrets", "reqId": "sec-1", "clientRequestId": "cid-sec-1"}),
            json!({
                "type": "create_secret",
                "reqId": "sec-2",
                "clientRequestId": "cid-sec-2",
                "name": "API_KEY",
                "scope": "global",
                "value": "canary-super-secret-value-9f8e7d6c"
            }),
            json!({
                "type": "rotate_secret",
                "reqId": "sec-3",
                "clientRequestId": "cid-sec-3",
                "id": "sec_0123456789abcdef0123456789abcdef",
                "value": "canary-super-secret-value-9f8e7d6c"
            }),
            json!({
                "type": "revoke_secret",
                "reqId": "sec-4",
                "clientRequestId": "cid-sec-4",
                "id": "sec_0123456789abcdef0123456789abcdef"
            }),
        ];
        for sample in denied_samples {
            let frame: ClientFrame = serde_json::from_value(sample.clone())
                .unwrap_or_else(|e| panic!("failed to decode denied sample {sample}: {e}"));
            assert!(!phone_frame_allowed(&frame), "expected denied for {sample}");
        }
    }

    #[tokio::test]
    async fn phone_gate_close_all_wakes_subscribers() {
        let gate = PhoneGate::new();
        assert!(!gate.is_closed());
        let mut rx = gate.subscribe();
        gate.close_all();
        assert!(gate.is_closed());
        rx.changed().await.unwrap();
        assert!(*rx.borrow());
    }

    #[tokio::test]
    async fn phone_ws_streams_cua_state_allows_stop_denies_resume_and_rejects_untrusted_origin() {
        use futures_util::StreamExt as _;
        use tokio_tungstenite::tungstenite::{self, Message as WsMsg};

        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().to_path_buf();
        let phone_id = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let phone_key = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";

        std::fs::create_dir_all(data_dir.join("mesh")).unwrap();
        std::fs::write(
            data_dir.join("mesh/phones.json"),
            serde_json::to_vec(&json!({
                "phones": [{
                    "id": phone_id,
                    "noisePub": phone_key,
                    "name": "Test Phone",
                    "platform": "ios",
                    "pairedAt": "2026-12-01T00:00:00Z"
                }]
            }))
            .unwrap(),
        )
        .unwrap();

        let mut opts =
            crate::core::HostOptions::new(data_dir.clone(), 1, "ui-token".into(), "/tmp".into());
        opts.memory_sample = Duration::from_secs(3600);
        let (store, _) = crate::store::LaneAStore::open_unsynced(&data_dir).unwrap();
        let fake = crate::engine::fake::FakeEngine::new(crate::engine::fake::FakeScript::default());
        let stall = crate::stall::StallRecorder::open(&data_dir).unwrap();
        let host = Arc::new(
            crate::core::Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap(),
        );
        let machine: goat2_contracts::MachineRef = serde_json::from_value(json!({
            "nodeId": "host-env-1",
            "name": "Host Machine"
        }))
        .unwrap();
        host.set_machine(machine);

        let phones = Arc::new(Phones::load(&data_dir));
        let gate = PhoneGate::new();
        let (stream_tx, stream_rx) = mpsc::channel(8);
        let server = tokio::spawn(serve_phones(
            stream_rx,
            phone_router(host.clone(), phones, gate.clone(), WsOptions::default()),
        ));

        // 1. Untrusted Origin header on /ws upgrade is rejected with HTTP 403.
        let (client_io, server_io) = tokio::io::duplex(1 << 16);
        stream_tx
            .send((
                peer_io(Vec::new(), server_io),
                ServiceClient {
                    id: phone_id.into(),
                    noise_pub: phone_key.into(),
                },
            ))
            .await
            .unwrap();
        let bad_req = tungstenite::http::Request::builder()
            .uri(format!("ws://pen{PHONE_WS_PATH}"))
            .header("Host", "pen")
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
            .header("Origin", "https://evil.example")
            .body(())
            .unwrap();
        let err = tokio_tungstenite::client_async(bad_req, client_io)
            .await
            .expect_err("untrusted origin must be rejected on phone WS upgrade");
        match err {
            tungstenite::Error::Http(resp) => assert_eq!(resp.status(), StatusCode::FORBIDDEN),
            other => panic!("expected HTTP 403 rejection, got {other:?}"),
        }

        // 2. Native mobile client (no Origin) upgrades, gets PhoneHello first, then ComputerUseState.
        let (client_io, server_io) = tokio::io::duplex(1 << 16);
        stream_tx
            .send((
                peer_io(Vec::new(), server_io),
                ServiceClient {
                    id: phone_id.into(),
                    noise_pub: phone_key.into(),
                },
            ))
            .await
            .unwrap();
        let (mut ws, _) =
            tokio_tungstenite::client_async(format!("ws://pen{PHONE_WS_PATH}"), client_io)
                .await
                .expect("native phone connects");

        async fn read_json(
            ws: &mut tokio_tungstenite::WebSocketStream<tokio::io::DuplexStream>,
        ) -> serde_json::Value {
            loop {
                let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
                    .await
                    .expect("frame timeout")
                    .expect("stream open")
                    .expect("valid ws frame");
                if let WsMsg::Text(text) = msg {
                    return serde_json::from_str::<serde_json::Value>(&text).unwrap();
                }
            }
        }

        let first = read_json(&mut ws).await;
        assert_eq!(
            first["type"], "phone_hello",
            "first frame must be phone_hello"
        );

        let initial_cua = read_json(&mut ws).await;
        assert_eq!(
            initial_cua["type"], "computer_use_state",
            "phone socket must receive initial computer_use_state frame"
        );
        assert_eq!(initial_cua["emergencyStopped"], false);

        // 3. StopComputerUse is allowed from phone socket and streams updated state.
        ws.send(WsMsg::Text(
            json!({
                "type": "stop_computer_use",
                "reqId": "req-stop-1",
                "clientRequestId": "cid-stop-1",
                "reason": "mobile_emergency_stop"
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();

        let mut saw_stop_ok = false;
        let mut saw_stopped_state = false;
        while !(saw_stop_ok && saw_stopped_state) {
            let frame = read_json(&mut ws).await;
            if frame["type"] == "command_result" && frame["reqId"] == "req-stop-1" {
                assert_eq!(frame["ok"], true, "{frame}");
                assert_eq!(frame["value"]["computerUseState"]["emergencyStopped"], true);
                saw_stop_ok = true;
            } else if frame["type"] == "computer_use_state" && frame["emergencyStopped"] == true {
                saw_stopped_state = true;
            }
        }

        // 4. ResumeComputerUse is strictly rejected on phone socket (desktop-only).
        ws.send(WsMsg::Text(
            json!({
                "type": "resume_computer_use",
                "reqId": "req-resume-1",
                "clientRequestId": "cid-resume-1"
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let resume_reply = loop {
            let frame = read_json(&mut ws).await;
            if frame["type"] == "command_result" && frame["reqId"] == "req-resume-1" {
                break frame;
            }
        };
        assert_eq!(resume_reply["ok"], false, "{resume_reply}");
        assert_eq!(resume_reply["error"]["code"], "permission_denied");
        assert_eq!(resume_reply["error"]["reason"], "not_authorized");
        assert!(
            host.inner.computer_use_state.borrow().emergency_stopped,
            "rejected phone resume must not un-stop computer use"
        );

        // 5. Secrets management commands are rejected on phone socket and never leak canary values.
        let canary = "canary-super-secret-value-9f8e7d6c";
        ws.send(WsMsg::Text(
            json!({
                "type": "create_secret",
                "reqId": "req-sec-1",
                "clientRequestId": "cid-sec-1",
                "name": "MOBILE_BLOCKED",
                "scope": "global",
                "value": canary
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let secret_reply = loop {
            let frame = read_json(&mut ws).await;
            if frame["type"] == "command_result" && frame["reqId"] == "req-sec-1" {
                break frame;
            }
        };
        assert_eq!(secret_reply["ok"], false, "{secret_reply}");
        assert_eq!(secret_reply["error"]["code"], "permission_denied");
        assert_eq!(secret_reply["error"]["reason"], "not_authorized");
        assert!(!secret_reply.to_string().contains(canary));

        gate.close_all();
        server.abort();
    }
}
